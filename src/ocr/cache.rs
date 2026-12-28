//! Optional, per-profile cache of full-page OCR. Only store text and normalized
//! boxes. Losing an entry is harmless; any read error falls back to recognition.
use super::{Line, Tier, models};
use crate::protocol::Rect;
use sha2::{Digest, Sha256};
use std::{
    fmt::Write as _,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

// Shard the 128 MiB budget so writing a page only examines one small directory.
// The count limit also bounds the disk usage of thousands of blank scan pages.
const SHARDS: usize = 64;
const MAX_BYTES: usize = 128 * 1024 * 1024 / SHARDS;
const MAX_ENTRIES: usize = 128;
const MAX_FILE: usize = 1024 * 1024;
const CHECKSUM: usize = 32;

fn prefix(id: [u8; 32]) -> String {
    let mut name = String::with_capacity(65);
    for byte in id {
        write!(&mut name, "{byte:02x}").unwrap();
    }
    name.push('-');
    name
}

fn key(id: [u8; 32], tier: Tier, page: usize) -> (usize, String) {
    let shard = page.wrapping_add(id[0] as usize) % SHARDS;
    (shard, format!("{}{}-{page}.ocr", prefix(id), tier.key()))
}

// Bind the payload to the document, page, model and all three pinned assets.
// Bump the format tag when the rasterization or recognition pipeline changes.
fn checksum(name: &str, tier: Tier, data: &[u8]) -> [u8; CHECKSUM] {
    let mut hash = Sha256::new();
    hash.update(b"ppocr-v6-page-v3");
    for digest in models::fingerprints(tier) {
        hash.update(digest);
    }
    hash.update(name);
    hash.update(data);
    hash.finalize().into()
}

pub(crate) fn valid(lines: &[Line]) -> bool {
    let bounds = |&(x, y, w, h): &Rect| {
        x >= 0. && y >= 0. && w >= 0. && h >= 0. && x + w <= 1.000001 && y + h <= 1.000001
    };
    let mut bytes = 0;
    let mut boxes = 0;
    lines.iter().all(|line| {
        bytes += line.text.len() + 1;
        boxes += line.chars.len();
        bytes <= 256 * 1024
            // Even [0,0,0,0] takes nine bytes. Avoid serializing enormous pages.
            && boxes <= MAX_FILE / 9
            && !line.text.trim().is_empty()
            && line.rect.2 > 0.
            && line.rect.3 > 0.
            && bounds(&line.rect)
            && line.chars.iter().all(bounds)
    })
}

// Never follow a link in place of a cache directory, including during cleanup.
fn directory(path: &Path, create: bool) -> io::Result<bool> {
    if create
        && let Err(e) = fs::create_dir(path)
        && e.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(e);
    }
    let meta = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound && !create => return Ok(false),
        result => result?,
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    if !meta.is_dir() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(true)
}

pub(crate) fn load(root: &Path, id: [u8; 32], tier: Tier, page: usize) -> Option<Vec<Line>> {
    let (index, name) = key(id, tier, page);
    let cache = root.join("cache");
    let dir = cache.join(index.to_string());
    if !directory(&cache, false).ok()? || !directory(&dir, false).ok()? {
        return None;
    }
    let path = dir.join(&name);
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE as u64 {
        return None;
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    File::open(path)
        .ok()?
        .take(MAX_FILE as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() != meta.len() as usize {
        return None;
    }
    let (data, digest) = bytes.split_at(bytes.len().checked_sub(CHECKSUM)?);
    if checksum(&name, tier, data) != digest {
        return None;
    }
    let lines: Vec<Line> = serde_json::from_slice(data).ok()?;
    valid(&lines).then_some(lines)
}

// Serialize eviction and clearing across renderer processes. Reads never wait.
fn lock(cache: &Path) -> io::Result<File> {
    let path = cache.join(".lock");
    if let Ok(meta) = fs::symlink_metadata(&path)
        && !meta.is_file()
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    file.try_lock()?;
    Ok(file)
}

fn entries(dir: &Path, prefix: &str) -> io::Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for item in fs::read_dir(dir)? {
        let item = item?;
        let file = item.file_name();
        if let Some(name) = file.to_str().and_then(|s| s.strip_suffix(".ocr"))
            && name.starts_with(prefix)
            && let Some((id, key)) = name.split_once('-')
            && id.len() == 64
            && id.bytes().all(|b| b.is_ascii_hexdigit())
            && let Some((model, page)) = key.split_once('-')
            && Tier::ALL.iter().any(|tier| tier.key() == model)
            && page.parse::<usize>().is_ok()
            && item.file_type()?.is_file()
        {
            paths.push(item.path());
        }
    }
    Ok(paths)
}

fn write_entry(root: &Path, index: usize, name: &str, bytes: &[u8]) -> io::Result<()> {
    let cache = root.join("cache");
    directory(&cache, true)?;
    let _lock = lock(&cache)?;
    let dir = cache.join(index.to_string());
    directory(&dir, true)?;
    let path = dir.join(name);
    let mut used = bytes.len() as u64;
    let mut old = Vec::new();
    for item in entries(&dir, "")? {
        if item == path {
            fs::remove_file(item)?;
        } else {
            let meta = fs::symlink_metadata(&item)?;
            used = used
                .checked_add(meta.len())
                .ok_or(io::ErrorKind::InvalidData)?;
            old.push((meta.modified()?, item, meta.len()));
        }
    }
    if used > MAX_BYTES as u64 || old.len() >= MAX_ENTRIES {
        old.sort_unstable_by_key(|entry| std::cmp::Reverse(entry.0));
    }
    while used > MAX_BYTES as u64 || old.len() >= MAX_ENTRIES {
        let (_, item, size) = old.pop().ok_or(io::ErrorKind::InvalidData)?;
        fs::remove_file(item)?;
        used -= size;
    }
    // A partial write has no valid checksum and is replaced on the next miss.
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.create_new(true).write(true).open(&path)?;
    if let Err(e) = file.write_all(bytes) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(e);
    }
    Ok(())
}

pub(crate) fn save(root: &Path, id: [u8; 32], tier: Tier, page: usize, lines: &[Line]) {
    if !valid(lines) {
        return;
    }
    let Ok(mut bytes) = serde_json::to_vec(lines) else {
        return;
    };
    if bytes.len() + CHECKSUM > MAX_FILE {
        return;
    }
    let (index, name) = key(id, tier, page);
    bytes.extend_from_slice(&checksum(&name, tier, &bytes));
    let _ = write_entry(root, index, &name, &bytes);
}

pub(crate) fn clear(root: &Path, id: Option<[u8; 32]>) -> io::Result<()> {
    let cache = root.join("cache");
    if !directory(&cache, false)? {
        return Ok(());
    }
    let _lock = lock(&cache)?;
    let prefix = id.map(prefix).unwrap_or_default();
    for index in 0..SHARDS {
        let dir = cache.join(index.to_string());
        if directory(&dir, false)? {
            for path in entries(&dir, &prefix)? {
                fs::remove_file(path)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: [u8; 32] = [7; 32];
    const OTHER: [u8; 32] = [8; 32];

    fn sample() -> Line {
        Line {
            text: "扫描 ABC".into(),
            rect: (0.1, 0.2, 0.6, 0.4),
            chars: vec![(0.1, 0.2, 0.1, 0.4)],
        }
    }

    #[test]
    fn preserves_text_and_geometry_and_clears_only_requested_documents() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        assert!(load(root, DOC, Tier::Tiny, 0).is_none());
        clear(root, None).unwrap();
        assert!(!root.join("cache").exists());
        save(root, DOC, Tier::Tiny, 0, &[sample()]);
        let lines = load(root, DOC, Tier::Tiny, 0).unwrap();
        assert_eq!(lines[0].text, sample().text);
        assert_eq!(lines[0].rect, sample().rect);
        assert_eq!(lines[0].chars, sample().chars);
        assert!(load(root, DOC, Tier::Tiny, 1).is_none());
        assert!(load(root, DOC, Tier::Small, 0).is_none());
        assert!(load(root, OTHER, Tier::Tiny, 0).is_none());
        save(root, DOC, Tier::Small, 1, &[]);
        save(root, OTHER, Tier::Tiny, 0, &[]);
        let unrelated = root.join("cache/7/keep.ocr");
        fs::write(&unrelated, b"unrelated").unwrap();
        clear(root, Some(DOC)).unwrap();
        assert!(load(root, DOC, Tier::Tiny, 0).is_none());
        assert!(load(root, DOC, Tier::Small, 1).is_none());
        assert!(load(root, OTHER, Tier::Tiny, 0).unwrap().is_empty());
        clear(root, None).unwrap();
        assert!(load(root, OTHER, Tier::Tiny, 0).is_none());
        assert_eq!(fs::read(unrelated).unwrap(), b"unrelated");
    }

    #[test]
    fn rejects_misdirected_corrupt_or_oversized_entries_and_recovers() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let (index, name) = key(DOC, Tier::Tiny, 0);
        let dir = root.join("cache").join(index.to_string());
        let path = dir.join(&name);
        save(root, DOC, Tier::Tiny, 0, &[sample()]);
        fs::copy(&path, dir.join(key(DOC, Tier::Tiny, SHARDS).1)).unwrap();
        assert!(load(root, DOC, Tier::Tiny, SHARDS).is_none());
        fs::write(&path, b"bad").unwrap();
        assert!(load(root, DOC, Tier::Tiny, 0).is_none());
        File::create(&path)
            .unwrap()
            .set_len(MAX_FILE as u64 + 1)
            .unwrap();
        assert!(load(root, DOC, Tier::Tiny, 0).is_none());
        let mut line = sample();
        line.rect.0 = 5.;
        let mut invalid = serde_json::to_vec(&[line]).unwrap();
        invalid.extend_from_slice(&checksum(&name, Tier::Tiny, &invalid));
        fs::write(&path, invalid).unwrap();
        assert!(load(root, DOC, Tier::Tiny, 0).is_none());
        save(root, DOC, Tier::Tiny, 0, &[sample()]);
        assert!(load(root, DOC, Tier::Tiny, 0).is_some());
    }

    #[test]
    fn evicts_old_entries_within_the_shard_budget() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let (index, _) = key(DOC, Tier::Tiny, 0);
        let dir = root.join("cache").join(index.to_string());
        fs::create_dir_all(&dir).unwrap();
        for i in 1..=MAX_BYTES / MAX_FILE {
            let (_, name) = key(DOC, Tier::Tiny, i * SHARDS);
            File::create(dir.join(name))
                .unwrap()
                .set_len(MAX_FILE as u64)
                .unwrap();
        }
        save(root, DOC, Tier::Tiny, 0, &[sample()]);
        assert!(load(root, DOC, Tier::Tiny, 0).is_some());
        let used: u64 = entries(&dir, "")
            .unwrap()
            .iter()
            .map(|p| p.metadata().unwrap().len())
            .sum();
        assert!(used <= MAX_BYTES as u64);
        let mut line = sample();
        line.chars = vec![line.rect; MAX_FILE / 8];
        save(root, DOC, Tier::Tiny, 1, &[line]);
        assert!(load(root, DOC, Tier::Tiny, 1).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn never_follows_a_linked_cache_directory() {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(other.path(), root.path().join("cache")).unwrap();
        save(root.path(), DOC, Tier::Tiny, 0, &[sample()]);
        assert!(clear(root.path(), None).is_err());
        assert_eq!(fs::read_dir(other.path()).unwrap().count(), 0);
    }
}
