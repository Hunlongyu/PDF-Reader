//! The portable ZIP may live beside personal files. Only exchange named
//! package files, never whole directories or entries found by enumeration.
use super::*;
use windows::{Win32::Storage::FileSystem::MoveFileW, core::HSTRING};

const PREFIX: &str = ".pdf-reader-update-";
const COMMITTED: &str = "committed";

// The installer writes Inno's uninstaller next to this executable. An
// installation elsewhere on the machine says nothing about this copy.
pub(super) fn detect(root: &Path, cleanup: bool) -> io::Result<bool> {
    let mut portable = true;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name();
        if name.to_str().is_some_and(uninstaller) {
            portable = false;
            if !cleanup {
                break;
            }
        }
        // A running Windows image can stay locked until the previous process
        // exits. Revisit committed backups on launch, even with updates off.
        if cleanup && name.to_str().is_some_and(|n| n.starts_with(PREFIX)) {
            let _ = clean_committed(&entry.path());
        }
    }
    Ok(portable)
}

fn regular(path: &Path, directory: bool) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| {
        m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0
            && if directory { m.is_dir() } else { m.is_file() }
    })
}

fn separate_copy(root: &Path) -> bool {
    // Both editions and the former app share PDFium and NSH filenames.
    regular(root, true)
        && ["Glyphly.exe", OTHER_EXE]
            .iter()
            .all(|name| matches!(root.join(name).try_exists(), Ok(false)))
}

pub(super) fn writable(root: &Path) -> bool {
    // Probe the actual destination, not its parent (e.g. a USB drive).
    separate_copy(root) && tempfile::tempfile_in(root).is_ok()
}

fn clean_committed(dir: &Path) -> io::Result<()> {
    let marker = dir.join(COMMITTED);
    if !regular(dir, true)
        || !regular(&marker, false)
        || fs::metadata(&marker)?.len() != APP_ID.len() as u64
        || fs::read(&marker)? != APP_ID.as_bytes()
    {
        return Ok(());
    }
    for name in [EXE, DLL] {
        let path = dir.join(name);
        if regular(&path, false) {
            fs::remove_file(path)?;
        }
    }
    fs::remove_file(marker)?;
    fs::remove_dir(dir)
}

// Unlike std::fs::rename on Windows, fail if the destination already exists.
fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    let from = HSTRING::from(from.as_os_str());
    let to = HSTRING::from(to.as_os_str());
    // SAFETY: both paths remain valid for this synchronous call.
    unsafe { MoveFileW(&from, &to) }.map_err(io::Error::from)
}

fn prepare_target(root: &Path, name: &str, owned: bool) -> io::Result<()> {
    let mut dir = root.to_owned();
    // All components came from Package::parse. Reject junctions and other
    // reparse points even inside the licenses and metadata directories.
    for part in Path::new(name)
        .parent()
        .unwrap_or(Path::new(""))
        .components()
    {
        dir.push(part);
        if !dir.try_exists()? {
            fs::create_dir(&dir)?;
        }
        if !regular(&dir, true) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
    }
    let target = root.join(name);
    if target.try_exists()? && (!owned || !regular(&target, false)) {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    Ok(())
}

pub(super) fn install(
    root: &Path,
    file: File,
    old: &Package,
    next: &Package,
    installed: bool,
) -> Result<(), Status> {
    if !separate_copy(root) {
        return Err(Status::Manual);
    }
    // Separate running binaries from the extracted archive and metadata.
    // Windows may stop recursive removal at the first locked image.
    let binaries = tempfile::Builder::new()
        .prefix(PREFIX)
        .tempdir_in(root)
        .map_err(|_| Status::Manual)?;
    let scratch = tempfile::tempdir_in(root).map_err(|_| Status::Manual)?;
    let mut zip = zip::ZipArchive::new(file).map_err(|_| Status::Invalid)?;
    zip.extract(scratch.path()).map_err(|_| Status::Manual)?;
    let source = scratch.path().join(ARCHIVE_ROOT);
    let mut files: Vec<_> = next.files.iter().map(String::as_str).collect();
    // Installed copies must pass the strict file inventory again next time.
    // Retire obsolete bundled licenses in the same rollback transaction.
    if installed {
        files.extend(old.files.difference(&next.files).map(String::as_str));
    }
    // Publish the executable last so a new launch sees its matching metadata.
    files.sort_by_key(|name| *name == EXE);
    for name in &files {
        prepare_target(root, name, old.files.contains(*name)).map_err(|_| Status::Manual)?;
    }
    let mut moves = Vec::new();
    let mut rename = |from: PathBuf, to: PathBuf| {
        move_new(&from, &to)?;
        moves.push((from, to));
        Ok::<(), io::Error>(())
    };
    let result = files.iter().enumerate().try_for_each(|(index, &name)| {
        let target = root.join(name);
        if old.files.contains(name) && target.try_exists()? {
            let backup = if matches!(name, EXE | DLL) {
                binaries.path().join(name)
            } else {
                scratch.path().join(format!("previous-{index}"))
            };
            rename(target.clone(), backup)?;
        }
        if next.files.contains(name) {
            rename(source.join(name), target)?;
        }
        Ok::<(), io::Error>(())
    });
    if result.is_err() {
        let mut recovered = true;
        for (from, to) in moves.iter().rev() {
            if move_new(to, from).is_err() {
                recovered = false;
            }
        }
        // Do not discard backups if a concurrent writer prevented rollback.
        if !recovered {
            let _ = binaries.keep();
            let _ = scratch.keep();
        }
        return Err(Status::Manual);
    }
    if installed {
        for name in old.files.difference(&next.files) {
            // Only empty old license directories can be removed.
            for dir in Path::new(name).ancestors().skip(1) {
                if !dir.starts_with("licenses") || fs::remove_dir(root.join(dir)).is_err() {
                    break;
                }
            }
        }
    }
    let marker = binaries.path().join(COMMITTED);
    if binaries.close().is_err() {
        let _ = File::create_new(marker).and_then(|mut file| file.write_all(APP_ID.as_bytes()));
    }
    Ok(())
}
