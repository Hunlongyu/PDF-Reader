//! Choose the NSH data directory before the first window reads preferences.
//! The marker belongs to this copy of the executable and travels with it.
use super::*;
use std::{
    collections::BTreeMap,
    env, fs,
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Write},
    sync::LazyLock,
};

const EDITION: &str = if cfg!(feature = "pro") { "Pro" } else { "Lite" };
const FLAG: &str = "portable.flag";
const FILE: &str = "storage.json";
type Entries = BTreeMap<String, String>;

fn portable_dir() -> Option<PathBuf> {
    let exe = env::current_exe().ok()?;
    #[cfg(target_os = "linux")]
    let exe = env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or(exe);
    let root = exe.parent()?;
    // Never put mutable files inside a signed .app bundle.
    #[cfg(target_os = "macos")]
    let root = if root.ends_with("Contents/MacOS") {
        root.ancestors().nth(3)?
    } else {
        root
    };
    Some(root.join("Data").join(EDITION))
}

// Match NSH's support_dir when switching back from an explicit data_dir.
fn system_dir() -> Option<PathBuf> {
    let var = |key: &str| {
        env::var_os(key)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    #[cfg(windows)]
    let base = var("APPDATA")?;
    #[cfg(target_os = "macos")]
    let base = var("HOME")?.join("Library/Application Support");
    #[cfg(target_os = "linux")]
    let base = var("XDG_DATA_HOME").or_else(|| var("HOME").map(|p| p.join(".local/share")))?;
    base.is_absolute().then(|| base.join(APP_ID))
}

fn marked(dir: &Path) -> io::Result<bool> {
    let path = dir.join(FLAG);
    let meta = match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        result => result?,
    };
    if !meta.is_file() || meta.len() != APP_ID.len() as u64 || fs::read(path)? != APP_ID.as_bytes()
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(true)
}

// Freeze the active mode until restart, even if the settings page is reopened.
static PORTABLE: LazyLock<Option<PathBuf>> =
    LazyLock::new(|| portable_dir().filter(|dir| marked(dir).unwrap_or(false)));

pub(super) fn active_dir() -> Option<PathBuf> {
    PORTABLE.clone()
}

#[cfg(feature = "pro")]
pub(crate) fn ocr_dir() -> Option<PathBuf> {
    active_dir()
        .or_else(system_dir)
        .map(|dir| dir.join("ocr").join("ppocr-v6"))
}

#[cfg(feature = "pro")]
pub(super) fn translation_dir() -> Option<PathBuf> {
    active_dir()
        .or_else(system_dir)
        .map(|dir| dir.join("translations"))
}

pub(super) fn instance_id(dir: Option<&Path>) -> String {
    let Some(dir) = dir else { return APP_ID.into() };
    // Keep a portable launch out of another copy's single-instance queue.
    let mut hash = DefaultHasher::new();
    #[cfg(windows)]
    dir.as_os_str().to_ascii_lowercase().hash(&mut hash);
    #[cfg(not(windows))]
    dir.hash(&mut hash);
    format!("{APP_ID}.portable.p{:016x}", hash.finish())
}

fn writable(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let path = dir.join(FILE);
    if path.try_exists()? {
        let meta = fs::symlink_metadata(&path)?;
        if !meta.is_file() || meta.permissions().readonly() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    tempfile::NamedTempFile::new_in(dir)?;
    Ok(())
}

#[cfg(feature = "pro")]
pub(super) fn can_save() -> bool {
    nsh_core::element::data_dir().is_some_and(|dir| writable(&dir).is_ok())
}

pub(super) fn warn_if_unwritable() {
    if PORTABLE
        .as_deref()
        .is_some_and(|dir| writable(dir).is_err())
    {
        show_error(t!("settings.storage"), t!("settings.storage.read_only"));
    }
}

fn create_new(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(dir.join(name))
        .map_err(|e| e.error)?;
    Ok(())
}

fn select(portable: &Path, target: &Path, enable: bool, entries: &Entries) -> io::Result<()> {
    let current = marked(portable)?;
    writable(target)?;
    let path = target.join(FILE);
    if path.try_exists()? {
        // Refuse a broken target without changing it or switching profiles.
        serde_json::from_reader::<_, Entries>(fs::File::open(path)?)?;
    } else {
        create_new(target, FILE, &serde_json::to_vec(entries)?)?;
    }
    if current != enable {
        if enable {
            create_new(portable, FLAG, APP_ID.as_bytes())?;
        } else {
            fs::remove_file(portable.join(FLAG))?;
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) struct Choice {
    pub selected: Signal<bool>,
    pub busy: Signal<bool>,
    owner: Owner,
}

impl Choice {
    pub(super) fn new() -> Self {
        Self {
            selected: signal(PORTABLE.is_some()),
            busy: signal(false),
            owner: Owner::current(),
        }
    }

    pub(super) fn pending(self) -> bool {
        self.selected.get() != PORTABLE.is_some()
    }

    pub(super) fn choose(self, ui: Ui, enable: bool) {
        if self.busy.get_untracked() || enable == self.selected.get_untracked() {
            return;
        }
        // NSH's writer is asynchronous. Capture the current in-memory values,
        // including the latest page, instead of copying a stale file.
        ui.flush_reading();
        let entries: Entries = Storage::get_all_keys()
            .into_iter()
            .filter_map(|key| Storage::get_item(&key).map(|value| (key, value)))
            .collect();
        self.busy.set(true);
        self.owner.run(|| {
            spawn(async move {
                let result = blocking(move || {
                    let portable = portable_dir().ok_or(io::ErrorKind::NotFound)?;
                    let target = if enable {
                        portable.clone()
                    } else {
                        system_dir().ok_or(io::ErrorKind::NotFound)?
                    };
                    select(&portable, &target, enable, &entries)
                })
                .await;
                self.busy.set(false);
                if matches!(result, Ok(Ok(()))) {
                    self.selected.set(enable);
                } else {
                    show_error(t!("settings.storage"), t!("settings.storage.failed"));
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(dir: &Path) -> Entries {
        serde_json::from_slice(&fs::read(dir.join(FILE)).unwrap()).unwrap()
    }

    #[test]
    fn switching_seeds_once_and_never_overwrites_either_profile() {
        let root = tempfile::tempdir().unwrap();
        let portable = root.path().join("便携").join(EDITION);
        let appdata = root.path().join("AppData").join(APP_ID);
        let initial = Entries::from([
            ("reader.theme".into(), "dark".into()),
            ("reader.session.v1".into(), "session".into()),
            ("reader.pro.bookmarks.v1".into(), "章节".into()),
        ]);
        let other = Entries::from([("reader.theme".into(), "light".into())]);
        assert!(!marked(&portable).unwrap());
        select(&portable, &portable, true, &initial).unwrap();
        assert!(marked(&portable).unwrap());
        assert_eq!(read(&portable), initial);
        select(&portable, &appdata, false, &other).unwrap();
        assert!(!marked(&portable).unwrap());
        assert_eq!(read(&appdata), other);
        select(&portable, &portable, true, &other).unwrap();
        assert_eq!(read(&portable), initial);
        select(&portable, &appdata, false, &initial).unwrap();
        assert_eq!(read(&appdata), other);
    }

    #[test]
    fn invalid_target_or_foreign_marker_preserves_files_and_mode() {
        let root = tempfile::tempdir().unwrap();
        let portable = root.path().join("Data").join(EDITION);
        let system = root.path().join("System");
        fs::create_dir_all(&system).unwrap();
        fs::write(system.join(FILE), b"{").unwrap();
        select(&portable, &portable, true, &Entries::new()).unwrap();
        assert!(select(&portable, &system, false, &Entries::new()).is_err());
        assert!(marked(&portable).unwrap());
        assert_eq!(fs::read(system.join(FILE)).unwrap(), b"{");
        fs::write(portable.join(FLAG), b"unrelated").unwrap();
        assert!(select(&portable, &portable, true, &Entries::new()).is_err());
        assert_eq!(fs::read(portable.join(FLAG)).unwrap(), b"unrelated");
        assert!(create_new(&portable, FILE, b"not a profile").is_err());
        assert_eq!(read(&portable), Entries::new());
    }

    #[test]
    fn portable_instances_do_not_forward_to_a_different_profile() {
        let a = instance_id(Some(Path::new("one/Data")));
        let b = instance_id(Some(Path::new("two/Data")));
        assert_ne!(a, b);
        assert_ne!(a, APP_ID);
        assert_eq!(instance_id(None), APP_ID);
        #[cfg(windows)]
        assert_eq!(a, instance_id(Some(Path::new("ONE/DATA"))));
    }
}
