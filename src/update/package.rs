//! NSH replaces every entry except Inno Setup's uninstaller. When the
//! directory holds reader data or personal files, exchange only package files.
use super::{APP_ID, Available, Config, Status, Transfer, VERSION, http, matches_channel};
mod patch;
mod portable;
#[cfg(test)]
mod tests;
use nsh_updater::{
    Download,
    install::{Installation as NshInstallation, Staged},
};
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_DELETE_ON_CLOSE, FILE_SHARE_READ,
};

const ARCHIVE_LIMIT: u64 = 128 * 1024 * 1024;
const ARCHIVE_ROOT: &str = if cfg!(feature = "pro") {
    "PDF-Reader-Pro"
} else {
    "PDF-Reader"
};
const APP: &str = "nsh/app.json";
const FEED: &str = "nsh/assets/nsh-updater.json";
const LITE_EXE: &str = "pdf-reader.exe";
const PRO_EXE: &str = "pdf-reader-pro.exe";
const EXE: &str = if cfg!(feature = "pro") {
    PRO_EXE
} else {
    LITE_EXE
};
const OTHER_EXE: &str = if cfg!(feature = "pro") {
    LITE_EXE
} else {
    PRO_EXE
};
const LOCAL_DATA: &str = if cfg!(feature = "pro") {
    "Data/Pro"
} else {
    "Data/Lite"
};
const DLL: &str = "pdfium.dll";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Swap {
    Directory,
    Files,
}

#[derive(Deserialize, PartialEq)]
struct Package {
    id: String,
    version: String,
    files: BTreeSet<String>,
}

impl Package {
    fn parse(bytes: &[u8], version: &str) -> Option<Self> {
        let app: Self = serde_json::from_slice(bytes).ok()?;
        if app.id != APP_ID
            || app.version != version
            || ![EXE, DLL, APP, FEED]
                .iter()
                .all(|&name| app.files.contains(name))
            || !app.files.iter().all(|name| {
                matches!(name.as_str(), EXE | DLL | APP | FEED)
                    || (name.starts_with("licenses/")
                        && name.split('/').all(|part| {
                            !part.is_empty()
                                && !part.starts_with('.')
                                && !part.ends_with('.')
                                && part
                                    .bytes()
                                    .all(|c| c.is_ascii_alphanumeric() || b"_.+-".contains(&c))
                        })
                        && matches!(name.rsplit('.').next(), Some("txt" | "md" | "ijg")))
            })
        {
            return None;
        }
        Some(app)
    }

    // An installed copy can keep its data locally, even after switching back
    // to AppData. Never include the retained profile in an NSH directory swap.
    fn installed_swap(&self, root: &Path, remove_old: bool) -> Result<Swap, Status> {
        fn visit(
            dir: &Path,
            prefix: &str,
            files: &BTreeSet<String>,
            remove_old: bool,
        ) -> io::Result<bool> {
            let meta = fs::symlink_metadata(dir)?;
            if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
                return Ok(false);
            }
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                let Ok(name) = entry.file_name().into_string() else {
                    return Ok(false);
                };
                let path = format!("{prefix}{name}");
                let meta = entry.metadata()?;
                if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
                    return Ok(false);
                }
                if meta.is_dir() {
                    let sub = format!("{path}/");
                    if !files.iter().any(|file| file.starts_with(&sub))
                        || !visit(&entry.path(), &sub, files, remove_old)?
                    {
                        return Ok(false);
                    }
                } else if !files.contains(&path) && !uninstaller(&path) {
                    // Only remove the specific old binaries NSH left locked.
                    // Its general cleanup would also remove unrelated filenames.
                    if remove_old && old_binary(&path) {
                        fs::remove_file(entry.path())?;
                    } else {
                        return Ok(false);
                    }
                }
            }
            Ok(true)
        }
        let mut allowed = self.files.clone();
        let swap = if root.join(LOCAL_DATA).is_dir() {
            for name in [
                "storage.json",
                "storage.json.tmp",
                "storage.json.corrupt",
                "portable.flag",
            ] {
                allowed.insert(format!("{LOCAL_DATA}/{name}"));
            }
            // These are retained user downloads. Allow only exact model paths
            // in the installed inventory, never in the ZIP or the swap list.
            #[cfg(feature = "pro")]
            for tier in crate::ocr::Tier::ALL {
                for name in ["det.onnx", "rec.onnx", "dict.txt"] {
                    allowed.insert(format!("{LOCAL_DATA}/ocr/ppocr-v6/{}/{name}", tier.key()));
                }
            }
            Swap::Files
        } else {
            Swap::Directory
        };
        visit(root, "", &allowed, remove_old)
            .unwrap_or(false)
            .then_some(swap)
            .ok_or(Status::Manual)
    }
}

fn old_binary(name: &str) -> bool {
    name.strip_prefix(".nsh-updater-old-")
        .and_then(|s| s.split_once('-'))
        .is_some_and(|(pid, file)| pid.parse::<u32>().is_ok() && matches!(file, EXE | DLL))
}

fn uninstaller(name: &str) -> bool {
    name.to_ascii_lowercase()
        .strip_prefix("unins")
        .and_then(|s| s.split_once('.'))
        .is_some_and(|(num, ext)| {
            num.len() == 3
                && num.bytes().all(|c| c.is_ascii_digit())
                && matches!(ext, "exe" | "dat" | "msg")
        })
}

pub(super) struct Installation {
    root: PathBuf,
    nsh: NshInstallation,
    package: Package,
    config: &'static str,
    portable: bool,
    swap: Swap,
}

impl Installation {
    pub(super) fn is_portable() -> bool {
        std::env::current_exe()
            .ok()
            .and_then(|p| portable::detect(p.parent()?, true).ok())
            .unwrap_or(false)
    }

    pub fn current(raw: &'static str) -> Result<Self, Status> {
        Self::at(&std::env::current_exe().map_err(|_| Status::Manual)?, raw)
    }

    fn at(exe: &Path, raw: &'static str) -> Result<Self, Status> {
        let config = Config::parse(raw.as_bytes()).map_err(|_| Status::Manual)?;
        if config.version != VERSION || !matches_channel(&config) {
            return Err(Status::Manual);
        }
        let root = exe.parent().ok_or(Status::Manual)?.to_owned();
        let nsh = NshInstallation::of(exe, APP_ID, raw.as_bytes()).ok_or(Status::Manual)?;
        let package = fs::read(root.join(APP))
            .ok()
            .and_then(|bytes| Package::parse(&bytes, VERSION))
            .ok_or(Status::Manual)?;
        let portable = portable::detect(&root, false).map_err(|_| Status::Manual)?;
        if !exe
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(EXE))
        {
            return Err(Status::Manual);
        }
        let swap = if portable {
            Swap::Files
        } else {
            if !nsh.can_install() {
                return Err(Status::Manual);
            }
            package.installed_swap(&root, true)?
        };
        if swap == Swap::Files && !portable::writable(&root) {
            return Err(Status::Manual);
        }
        Ok(Self {
            root,
            nsh,
            package,
            config: raw,
            portable,
            swap,
        })
    }

    pub(super) fn download(self, asset: &Available, job: &Transfer) -> Result<Pending, Status> {
        self.download_with(asset, job, |url, limit, sink| {
            http::get(job, url, limit, sink).map_err(|_| ())
        })
    }

    fn download_from(
        self,
        asset: &Available,
        job: &Transfer,
        fetch: impl FnOnce(&mut dyn FnMut(&[u8]) -> Result<(), ()>) -> Result<(), ()>,
    ) -> Result<Pending, Status> {
        if !job.active() {
            return Err(Status::Idle);
        }
        if asset.size.is_some_and(|s| s > ARCHIVE_LIMIT) {
            return Err(Status::Invalid);
        }
        let (path, mut file) = Self::temporary()?;
        let mut verify = Download::new(asset.sha256.as_deref().ok_or(Status::Invalid)?, asset.size);
        let mut failure = Status::Network;
        fetch(&mut |bytes| {
            if !job.active() {
                failure = Status::Idle;
                return Err(());
            }
            let count = verify
                .update(bytes)
                .map_err(|_| failure = Status::Invalid)?;
            file.write_all(bytes)
                .map_err(|_| failure = Status::Failed)?;
            job.received(count)
        })
        .map_err(|_| failure)?;
        if !job.active() {
            return Err(Status::Idle);
        }
        verify.finish().map_err(|_| Status::Invalid)?;
        let staged = self.stage(file, &path, &asset.version)?;
        Ok(Pending {
            current: self,
            staged,
        })
    }

    fn temporary() -> Result<(PathBuf, File), Status> {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "pdf-reader-{}-{}-{}.zip",
            std::process::id(),
            super::now(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .share_mode(FILE_SHARE_READ.0)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0)
            .open(&path)
            .map_err(|_| Status::Failed)?;
        Ok((path, file))
    }

    fn stage(&self, file: File, path: &Path, version: &str) -> Result<Payload, Status> {
        let next = valid_archive(path, version).ok_or(Status::Invalid)?;
        let staged = match self.swap {
            // Hold the verified ZIP locked until the per-file exchange.
            Swap::Files => Payload::Files { file, next },
            Swap::Directory => {
                Payload::Installed(self.nsh.stage(path).map_err(|_| Status::Manual)?)
            }
        };
        Ok(staged)
    }
}

// NSH permits application ID and executable renames. Check our narrower
// contract, including the bundled PDF engine, before allowing a replacement.
fn valid_archive(path: &Path, version: &str) -> Option<Package> {
    let mut zip = zip::ZipArchive::new(File::open(path).ok()?).ok()?;
    if zip.len() > 1024 {
        return None;
    }
    let mut read = |name: &str| {
        let mut entry = zip.by_name(&format!("{ARCHIVE_ROOT}/{name}")).ok()?;
        if entry.size() > 65536 {
            return None;
        }
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).ok()?;
        Some(bytes)
    };
    let package = Package::parse(&read(APP)?, version)?;
    let config = Config::parse(&read(FEED)?).ok()?;
    if config.version != version || !matches_channel(&config) || zip.len() != package.files.len() {
        return None;
    }
    let mut remaining = 512 * 1024 * 1024_u64;
    for name in &package.files {
        let entry = zip.by_name(&format!("{ARCHIVE_ROOT}/{name}")).ok()?;
        if !entry.is_file() || entry.is_symlink() || entry.size() == 0 {
            return None;
        }
        remaining = remaining.checked_sub(entry.size())?;
    }
    Some(package)
}

enum Payload {
    Files { file: File, next: Package },
    Installed(Staged),
}

pub(super) struct Pending {
    current: Installation,
    staged: Payload,
}

impl Pending {
    pub(super) fn portable(&self) -> bool {
        // The installer, not the location of preferences, determines consent.
        self.current.portable
    }

    pub fn finish(self) -> Result<(), Status> {
        self.finish_or_defer(true)
    }

    fn finish_or_defer(self, allow_defer: bool) -> Result<(), Status> {
        // The user may have moved or updated the app since the download.
        let old = self.current;
        if NshInstallation::of(&old.root.join(EXE), APP_ID, old.config.as_bytes()).is_none()
            || fs::read(old.root.join(APP))
                .ok()
                .and_then(|v| Package::parse(&v, VERSION))
                .as_ref()
                != Some(&old.package)
            || portable::detect(&old.root, false).ok() != Some(old.portable)
            // A newly created local profile invalidates a staged directory swap.
            || (!old.portable && old.package.installed_swap(&old.root, false)? != old.swap)
        {
            return Err(Status::Manual);
        }
        match self.staged {
            Payload::Files { file, next } => {
                portable::install(&old.root, file, &old.package, &next, !old.portable)
            }
            Payload::Installed(staged) => match staged.finish() {
                Ok(_) => Ok(()),
                // NSH reserves ResourceBusy for our own locks after a clean rollback.
                // Run once more after window teardown, before the requested restart.
                Err(nsh_updater::Error::Io(e))
                    if allow_defer && e.kind() == io::ErrorKind::ResourceBusy =>
                {
                    let pending = Pending {
                        current: old,
                        staged: Payload::Installed(staged),
                    };
                    nsh_core::restart::set_at_exit(Some(Box::new(move || {
                        if pending.finish_or_defer(false).is_err() {
                            eprintln!("Could not install staged update at exit");
                        }
                    })));
                    Ok(())
                }
                Err(_) => Err(Status::Manual),
            },
        }
    }
}
