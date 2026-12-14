//! Only the active document has a watch. The PDF worker's existing timed
//! wait checks one path without reading file contents or waking the UI.
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const CHECK: Duration = Duration::from_secs(1);
const SETTLE: Duration = Duration::from_millis(350);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Stamp {
    volume: u64,
    file: u64,
    #[cfg(windows)]
    written: u64,
    #[cfg(unix)]
    written: std::time::SystemTime,
    bytes: u64,
}

impl Stamp {
    #[cfg(windows)]
    fn read(path: &Path) -> Option<Self> {
        use std::{
            fs::File,
            os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
        };
        use windows::Win32::{
            Foundation::HANDLE,
            Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle},
        };
        // An atomic save can keep both the original length and timestamps.
        // Request metadata access only, with the default read/write/delete sharing.
        let f = File::options().access_mode(0).open(path).ok()?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: f owns the live handle for the entire call.
        unsafe { GetFileInformationByHandle(HANDLE(f.as_raw_handle()), &mut info) }.ok()?;
        let wide = |hi: u32, lo: u32| (u64::from(hi) << 32) | u64::from(lo);
        Some(Self {
            volume: info.dwVolumeSerialNumber.into(),
            file: wide(info.nFileIndexHigh, info.nFileIndexLow),
            written: wide(
                info.ftLastWriteTime.dwHighDateTime,
                info.ftLastWriteTime.dwLowDateTime,
            ),
            bytes: wide(info.nFileSizeHigh, info.nFileSizeLow),
        })
    }

    #[cfg(unix)]
    fn read(path: &Path) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        // Device and inode also detect a replacement with identical size and mtime.
        let info = std::fs::metadata(path).ok()?;
        Some(Self {
            volume: info.dev(),
            file: info.ino(),
            written: info.modified().ok()?,
            bytes: info.len(),
        })
    }
}

pub(super) struct Watch {
    pub(super) path: PathBuf,
    loaded: Option<Stamp>,
    pending: Option<Stamp>,
    due: Instant,
    retries: u8,
}

impl Watch {
    pub(super) fn new(path: PathBuf) -> Self {
        Self {
            loaded: Stamp::read(&path),
            path,
            pending: None,
            due: Instant::now() + CHECK,
            retries: 0,
        }
    }

    pub(super) fn delay(&self, now: Instant) -> Duration {
        self.due.saturating_duration_since(now)
    }

    pub(super) fn changed(&mut self, now: Instant) -> bool {
        if now < self.due {
            return false;
        }
        self.due = now + CHECK;
        let Some(stamp) = Stamp::read(&self.path).filter(|s| s.bytes > 0) else {
            // Keep the current session alive across deletion, a transient
            // sharing violation, or the truncate/write gap of an in-place save.
            self.loaded = None;
            self.pending = None;
            return false;
        };
        if self.loaded == Some(stamp) {
            self.pending = None;
            return false;
        }
        if self.pending != Some(stamp) {
            self.pending = Some(stamp);
            self.retries = 0;
            self.due = now + SETTLE;
            return false;
        }
        // Don't repeatedly queue refreshes while the UI is minimized.
        self.loaded = self.pending.take();
        true
    }

    pub(super) fn still_current(&self) -> bool {
        self.loaded.is_some() && self.loaded == Stamp::read(&self.path)
    }

    /// Called after PDFium opens the document. Don't associate a session with
    /// a file that changed between the initial watch and the completed open.
    #[cfg(feature = "pro")]
    pub(super) fn revision(&self) -> Option<[u8; 32]> {
        use sha2::{Digest, Sha256};

        let stamp = self.loaded?;
        let path = self.path.canonicalize().ok()?;
        if stamp.file == 0 || stamp.bytes == 0 || Stamp::read(&path)? != stamp {
            return None;
        }
        #[cfg(windows)]
        let path = path.as_os_str().to_ascii_lowercase();
        let mut hash = Sha256::new();
        hash.update(path.as_os_str().as_encoded_bytes());
        hash.update(stamp.volume.to_le_bytes());
        hash.update(stamp.file.to_le_bytes());
        hash.update(stamp.bytes.to_le_bytes());
        #[cfg(windows)]
        {
            if stamp.written == 0 {
                return None;
            }
            hash.update(stamp.written.to_le_bytes());
        }
        #[cfg(unix)]
        {
            let nanos = match stamp.written.duration_since(std::time::UNIX_EPOCH) {
                Ok(d) => d.as_nanos() as i128,
                Err(e) => -(e.duration().as_nanos() as i128),
            };
            hash.update(nanos.to_le_bytes());
        }
        Some(hash.finalize().into())
    }

    pub(super) fn retry(&mut self) {
        // A writer can keep the file locked even after the metadata settles.
        // Back off on a permanently unreadable file and reset on the next edit.
        if self.retries < 3 {
            self.pending = self.loaded.take();
            self.due = Instant::now() + CHECK * (1 << self.retries);
            self.retries += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, File};

    #[test]
    fn tracks_content_changes_and_same_metadata_replacements_after_settling() {
        let dir = std::env::temp_dir().join(format!("leaf-watch-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("阅读.pdf");
        fs::write(&path, b"first").unwrap();
        let mut watch = Watch::new(path.clone());
        assert!(watch.still_current());
        assert!(!watch.changed(watch.due));

        fs::write(&path, b"").unwrap();
        assert!(!watch.changed(watch.due));
        fs::write(&path, b"part").unwrap();
        assert!(!watch.changed(watch.due));
        fs::write(&path, b"complete").unwrap();
        assert!(!watch.changed(watch.due));
        assert!(!watch.changed(watch.due - Duration::from_millis(1)));
        assert!(watch.changed(watch.due));
        assert!(!watch.changed(watch.due));

        #[cfg(feature = "pro")]
        let original = watch.revision().unwrap();
        #[cfg(feature = "pro")]
        assert_eq!(
            Watch::new(dir.join("./阅读.pdf")).revision(),
            Some(original)
        );
        let second = dir.join("replacement.pdf");
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        fs::write(&second, b"replaced").unwrap();
        File::options()
            .write(true)
            .open(&second)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        fs::rename(&second, &path).unwrap();
        assert!(!watch.still_current());
        #[cfg(feature = "pro")]
        {
            assert_eq!(watch.revision(), None);
            let replacement = Watch::new(path.clone()).revision().unwrap();
            assert_ne!(replacement, original);
        }
        assert!(!watch.changed(watch.due));
        assert!(watch.changed(watch.due));

        fs::rename(&path, &second).unwrap();
        assert!(!watch.changed(watch.due));
        fs::rename(&second, &path).unwrap();
        assert!(!watch.changed(watch.due));
        assert!(watch.changed(watch.due));
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
