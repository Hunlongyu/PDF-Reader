//! Opt-in, append-only translation cache. Each independently verified line
//! contains just the request digest, the translation and a checksum.
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fmt::Write as _,
    fs::{self, File, Metadata},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::Path,
    sync::Mutex,
};

type Id = [u8; 32];
const TEXT_LIMIT: usize = 512 * 1024;
const DOC_LIMIT: u64 = 32 * 1024 * 1024;
const TOTAL_LIMIT: u64 = 256 * 1024 * 1024;

// A profile has one reader instance. Coordinate its background writers with
// clearing, including when two open copies have the same content fingerprint.
static WRITER: Mutex<()> = Mutex::new(());

fn filename(doc: Id) -> String {
    let mut name = String::from("v1-");
    for b in doc {
        write!(&mut name, "{b:02x}").unwrap();
    }
    name.push_str(".jsonl");
    name
}

fn checksum(doc: Id, key: Id, text: &str) -> Id {
    Sha256::new()
        .chain_update(b"translation-v1")
        .chain_update(doc)
        .chain_update(key)
        .chain_update(text)
        .finalize()
        .into()
}

fn linked(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
    }
    #[cfg(unix)]
    {
        meta.is_symlink()
    }
}

fn exists(path: &Path, directory: bool) -> io::Result<bool> {
    let meta = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        result => result?,
    };
    let expected = if directory {
        meta.is_dir()
    } else {
        meta.is_file()
    };
    if !expected || linked(&meta) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(true)
}

fn open(path: &Path, append: bool) -> io::Result<File> {
    let present = exists(path, false)?;
    let mut options = File::options();
    options
        .read(true)
        .append(append)
        .create_new(append && !present);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0);
    }
    let file = options.open(path)?;
    // In-place appends must never modify a hard-linked file outside this cache.
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::{
            Foundation::HANDLE,
            Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle},
        };
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: file owns this live handle for the duration of the call.
        unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
            .map_err(io::Error::other)?;
        if info.nNumberOfLinks != 1 || linked(&file.metadata()?) {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = file.metadata()?;
        let path = fs::symlink_metadata(path)?;
        if meta.nlink() != 1 || meta.ino() != path.ino() || meta.dev() != path.dev() {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    Ok(file)
}

// Inspect directory entries only, never re-read existing books on each append.
fn visit(
    root: &Path,
    mut visit: impl FnMut(fs::DirEntry, u64) -> io::Result<()>,
) -> io::Result<()> {
    for item in fs::read_dir(root)? {
        let item = item?;
        let name = item.file_name();
        if let Some(hex) = name
            .to_str()
            .and_then(|s| s.strip_prefix("v1-"))
            .and_then(|s| s.strip_suffix(".jsonl"))
            && hex.len() == 64
            && hex
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            let meta = item.metadata()?;
            if meta.is_file() && !linked(&meta) {
                visit(item, meta.len())?;
            }
        }
    }
    Ok(())
}

pub(super) fn load(root: &Path, doc: Id) -> io::Result<HashMap<Id, String>> {
    let mut entries = HashMap::new();
    if !exists(root, true)? {
        return Ok(entries);
    }
    let file = match open(&root.join(filename(doc)), false) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(entries),
        result => result?,
    };
    let size = file.metadata()?.len();
    if size > DOC_LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // Skip damaged lines individually. A torn final write never discards
    // previously completed work or turns a partial answer into a cache hit.
    for line in BufReader::new(file.take(size)).split(b'\n') {
        let line = line?;
        if line.len() <= TEXT_LIMIT * 6 + 512
            && let Ok((key, text, digest)) = serde_json::from_slice::<(Id, String, Id)>(&line)
            && text.len() <= TEXT_LIMIT
            && !text.trim().is_empty()
            && checksum(doc, key, &text) == digest
        {
            entries.insert(key, text);
        }
    }
    Ok(entries)
}

pub(super) fn save(root: &Path, doc: Id, key: Id, translation: &str) -> io::Result<()> {
    if translation.len() > TEXT_LIMIT || translation.trim().is_empty() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut row = serde_json::to_vec(&(key, translation, checksum(doc, key, translation)))?;
    row.push(b'\n');
    let _writer = WRITER.lock().unwrap_or_else(|e| e.into_inner());
    if !exists(root, true)? {
        fs::create_dir_all(root)?;
    }
    let mut remaining = TOTAL_LIMIT - row.len() as u64;
    visit(root, |_, bytes| {
        remaining = remaining
            .checked_sub(bytes)
            .ok_or(io::ErrorKind::StorageFull)?;
        Ok(())
    })?;
    let mut file = open(&root.join(filename(doc)), true)?;
    let size = file.metadata()?.len();
    let budget = DOC_LIMIT - row.len() as u64;
    if size > budget {
        return Err(io::ErrorKind::StorageFull.into());
    }
    if size != 0 {
        file.seek(SeekFrom::End(-1))?;
        let mut last = [0];
        file.read_exact(&mut last)?;
        if last[0] != b'\n' {
            // Separate a truncated tail from the next independently valid row.
            if remaining == 0 || size == budget {
                return Err(io::ErrorKind::StorageFull.into());
            }
            row.insert(0, b'\n');
        }
    }
    file.write_all(&row)
}

pub(super) fn clear(root: &Path, doc: Option<Id>) -> io::Result<()> {
    let _writer = WRITER.lock().unwrap_or_else(|e| e.into_inner());
    if !exists(root, true)? {
        return Ok(());
    }
    if let Some(doc) = doc {
        let path = root.join(filename(doc));
        if exists(&path, false)? {
            fs::remove_file(path)?;
        }
        return Ok(());
    }
    visit(root, |item, _| fs::remove_file(item.path()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: Id = [1; 32];
    const OTHER: Id = [2; 32];
    const KEY: Id = [3; 32];

    #[test]
    fn resumes_each_document_and_only_clears_owned_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = &temp.path().join("translations");
        assert!(load(root, DOC).unwrap().is_empty());
        clear(root, None).unwrap();
        assert!(!root.exists());
        save(root, DOC, KEY, "old").unwrap();
        save(root, DOC, OTHER, "第一行\n第二行").unwrap();
        save(root, DOC, KEY, "updated").unwrap();
        assert!(load(root, OTHER).unwrap().is_empty());
        save(root, OTHER, KEY, "different").unwrap();
        let translations = load(root, DOC).unwrap();
        assert_eq!(translations.len(), 2);
        assert_eq!(translations[&OTHER], "第一行\n第二行");
        assert_eq!(translations[&KEY], "updated");
        clear(root, Some(DOC)).unwrap();
        assert!(load(root, DOC).unwrap().is_empty());
        assert_eq!(load(root, OTHER).unwrap()[&KEY], "different");
        let unrelated = root.join("v1-not-a-digest.jsonl");
        fs::write(&unrelated, "keep").unwrap();
        let directory = root.join(filename(KEY));
        fs::create_dir(&directory).unwrap();
        clear(root, None).unwrap();
        assert!(load(root, OTHER).unwrap().is_empty());
        assert!(directory.is_dir());
        assert_eq!(fs::read(unrelated).unwrap(), b"keep");
    }

    #[test]
    fn skips_torn_changed_and_misdirected_records_but_can_resume() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let file = root.join(filename(DOC));
        save(root, DOC, KEY, "ok").unwrap();
        save(root, DOC, DOC, "wrong").unwrap();
        fs::copy(&file, root.join(filename(OTHER))).unwrap();
        assert!(load(root, OTHER).unwrap().is_empty());
        let edited = fs::read_to_string(&file)
            .unwrap()
            .replace("wrong", "edited");
        fs::write(&file, edited + "[[21,").unwrap();
        save(root, DOC, OTHER, "new").unwrap();
        let values = load(root, DOC).unwrap();
        assert_eq!(values.len(), 2);
        assert_eq!(values[&KEY], "ok");
        assert_eq!(values[&OTHER], "new");
    }

    #[test]
    fn concurrent_copies_append_complete_records_to_the_same_book() {
        let root = tempfile::tempdir().unwrap();
        let root = &root.path().join("translations");
        std::thread::scope(|threads| {
            for i in 0..4 {
                threads.spawn(move || save(root, DOC, [i; 32], &i.to_string()).unwrap());
            }
        });
        let values = load(root, DOC).unwrap();
        assert_eq!(values.len(), 4);
        for i in 0..4 {
            assert_eq!(values[&[i; 32]], i.to_string());
        }
    }

    #[test]
    fn refuses_invalid_or_oversized_data_without_replacing_previous_work() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        save(root, DOC, KEY, "keep").unwrap();
        assert!(save(root, DOC, KEY, "  ").is_err());
        assert!(save(root, DOC, KEY, &"A".repeat(TEXT_LIMIT + 1)).is_err());
        let other = root.join(filename(OTHER));
        let big = File::create(&other).unwrap();
        big.set_len(DOC_LIMIT + 1).unwrap();
        assert!(load(root, OTHER).is_err());
        assert_eq!(
            save(root, OTHER, KEY, "new").unwrap_err().kind(),
            io::ErrorKind::StorageFull
        );
        big.set_len(TOTAL_LIMIT).unwrap();
        assert_eq!(
            save(root, DOC, KEY, "new").unwrap_err().kind(),
            io::ErrorKind::StorageFull
        );
        assert_eq!(load(root, DOC).unwrap()[&KEY], "keep");
    }

    #[test]
    fn rejects_hard_links_without_altering_the_original() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let foreign = root.join("other-file");
        fs::write(&foreign, "keep").unwrap();
        fs::hard_link(&foreign, root.join(filename(DOC))).unwrap();
        assert!(load(root, DOC).is_err());
        assert!(save(root, DOC, KEY, "new").is_err());
        assert_eq!(fs::read(foreign).unwrap(), b"keep");
    }

    #[cfg(unix)]
    #[test]
    fn never_follows_a_linked_directory_or_file() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let linked = temp.path().join("cache");
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        save(root, DOC, KEY, "keep").unwrap();
        symlink(root, &linked).unwrap();
        assert!(clear(&linked, None).is_err());
        assert!(load(&linked, DOC).is_err());
        symlink(root.join(filename(DOC)), root.join(filename(OTHER))).unwrap();
        assert!(load(root, OTHER).is_err());
        assert!(save(root, OTHER, KEY, "changed").is_err());
        assert_eq!(load(root, DOC).unwrap()[&KEY], "keep");
    }
}
