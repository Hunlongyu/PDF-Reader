//! Reconstruct NSH's signed TAR, then use the same ZIP validation and
//! installation path as a complete download. Never unpack into the live app.
use super::*;
use nsh_updater::{Delta, delta, sha256};
use std::io::{Cursor, Seek};
const LIMIT: u64 = 160 * 1024 * 1024;
type Sink<'a> = dyn FnMut(&[u8]) -> Result<(), ()> + 'a;
type Fetch<'a> = dyn FnMut(&str, u64, &mut Sink<'_>) -> Result<(), ()> + 'a;

struct Bounded<'a, W>(&'a Transfer, W, u64);
impl<W: Write> Write for Bounded<'_, W> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        if !self.0.active() || b.len() as u64 > self.2 {
            return Err(io::Error::other("patch interrupted or too large"));
        }
        let n = self.1.write(b)?;
        self.2 -= n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.1.flush()
    }
}
impl Installation {
    pub(super) fn download_with(
        self,
        asset: &Available,
        job: &Transfer,
        mut fetch: impl FnMut(&str, u64, &mut Sink<'_>) -> Result<(), ()>,
    ) -> Result<Pending, Status> {
        if !job.active() {
            return Err(Status::Idle);
        }
        if let Some(d) = &asset.delta
            && d.from == VERSION
            && d.size > 0
            && d.size < asset.size.unwrap_or(0)
            && d.size < ARCHIVE_LIMIT
            && d.url.starts_with("https://")
            && let Ok((path, file)) = self.rebuild(d, job, &mut fetch)
            && job.active()
            && let Ok(staged) = self.stage(file, &path, &asset.version)
        {
            if !job.active() {
                return Err(Status::Idle);
            }
            return Ok(Pending {
                current: self,
                staged,
            });
        }
        job.patch_size.store(0, Ordering::Relaxed);
        job.received(0).map_err(|_| Status::Idle)?;
        self.download_from(asset, job, |sink| fetch(&asset.url, ARCHIVE_LIMIT, sink))
    }

    // Build only from files owned by this edition. Extra PDFs, OCR models,
    // preferences and Inno Setup files must never enter the reference.
    fn reference(&self, job: &Transfer) -> io::Result<(Vec<u8>, String)> {
        // A clean installed directory has already passed the inventory check.
        // NSH 0.12 skips Inno Setup's uninstaller when computing its reference.
        // Keep filtering portable copies and local profiles by the manifest.
        if self.swap == Swap::Directory
            && matches!(
                self.package.installed_swap(&self.root, false),
                Ok(Swap::Directory)
            )
        {
            let mut base = Vec::new();
            let hash = self
                .nsh
                .delta_base(Bounded(job, &mut base, LIMIT))
                .map_err(|_| io::Error::other("invalid installed base"))?;
            return Ok((base, hash));
        }
        let dir = tempfile::tempdir()?;
        let mut budget = LIMIT;
        for name in &self.package.files {
            let mut source = self.root.clone();
            for part in name.split('/') {
                source.push(part);
                if fs::symlink_metadata(&source)?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0
                    != 0
                {
                    return Err(io::Error::other("link in patch reference"));
                }
            }
            let dest = dir.path().join(name);
            fs::create_dir_all(dest.parent().unwrap())?;
            let mut output = Bounded(job, File::create(dest)?, budget);
            io::copy(&mut File::open(source)?, &mut output)?;
            budget = output.2;
        }
        let mut base = Vec::new();
        let hash = delta::base(dir.path(), Bounded(job, &mut base, LIMIT))
            .map_err(|_| io::Error::other("invalid base"))?;
        Ok((base, hash))
    }

    fn rebuild(
        &self,
        d: &Delta,
        job: &Transfer,
        fetch: &mut Fetch<'_>,
    ) -> Result<(PathBuf, File), ()> {
        let (base, hash) = self.reference(job).map_err(|_| ())?;
        if hash != d.base || !job.active() {
            return Err(());
        }
        job.patch_size.store(d.size, Ordering::Relaxed);
        let mut patch = Vec::new();
        fetch(&d.url, d.size, &mut |b| {
            if (patch.len() + b.len()) as u64 > d.size {
                return Err(());
            }
            patch.extend_from_slice(b);
            job.received(patch.len() as u64)
        })?;
        if patch.len() as u64 != d.size || sha256(&patch) != d.sha256 || !job.active() {
            return Err(());
        }
        let mut tar = tempfile::tempfile().map_err(|_| ())?;
        delta::apply(
            &base,
            Cursor::new(patch),
            Bounded(job, &mut tar, LIMIT),
            &d.result,
        )
        .map_err(|_| ())?;
        drop(base);
        tar.rewind().map_err(|_| ())?;
        let (path, mut file) = Self::temporary().map_err(|_| ())?;
        repack(tar, &mut file, job).map_err(|_| ())?;
        Ok((path, file))
    }
}

fn repack(tar: File, file: &mut File, job: &Transfer) -> io::Result<()> {
    let mut zip = zip::ZipWriter::new(file);
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let mut archive = tar::Archive::new(tar);
    let mut out = Bounded(job, &mut zip, LIMIT);
    for (index, item) in archive.entries()?.enumerate() {
        let mut entry = item?;
        if index >= 2048 || !job.active() {
            return Err(io::Error::other("invalid patch"));
        }
        if entry.header().entry_type().is_dir() {
            continue;
        }
        if !entry.header().entry_type().is_file() {
            return Err(io::Error::other("not a regular file"));
        }
        let name = std::str::from_utf8(&entry.path_bytes())
            .map_err(io::Error::other)?
            .to_owned();
        out.1.start_file(name, options)?;
        io::copy(&mut entry, &mut out)?;
    }
    zip.finish()?;
    Ok(())
}
