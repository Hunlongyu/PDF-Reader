use nsh_core::storage::Storage;
use serde_json::Value;
use std::path::{Path, PathBuf};

const KEY: &str = "reader.recent.v1";
const LIMIT: usize = 20;

#[derive(Default, Clone, PartialEq)]
pub(super) struct RecentFiles {
    paths: Vec<PathBuf>,
}

pub(super) use crate::protocol::same_path;

// Never probe a drive or network share while restoring history.
pub(super) fn valid(path: &Path) -> bool {
    path.is_absolute()
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
        && path
            .to_str()
            .is_some_and(|s| !s.contains('\0') && !s.ends_with(['/', '\\']))
}

impl RecentFiles {
    pub(super) fn load() -> Self {
        Storage::get_item(KEY)
            .as_deref()
            .map(Self::from_json)
            .unwrap_or_default()
    }

    fn from_json(raw: &str) -> Self {
        let mut files = Self::default();
        let Ok(Value::Array(entries)) = serde_json::from_str(raw) else {
            return files;
        };
        // Keep the first (newest) spelling of a duplicate. A malformed entry
        // should not discard the rest of the user's history.
        for entry in entries {
            let Value::String(name) = entry else { continue };
            let path = PathBuf::from(name);
            if valid(&path) && files.position(&path).is_none() {
                files.paths.push(path);
                if files.paths.len() == LIMIT {
                    break;
                }
            }
        }
        files
    }

    pub(super) fn save(&self) {
        if let Ok(json) = serde_json::to_string(&self.paths) {
            let _ = Storage::set_item(KEY, json);
        }
    }

    pub(super) fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    fn position(&self, path: &Path) -> Option<usize> {
        self.paths.iter().position(|p| same_path(p, path))
    }

    /// Call after a successful open. Persist only when the list changed.
    pub(super) fn record(&mut self, path: PathBuf) -> bool {
        if !valid(&path) {
            return false;
        }
        match self.position(&path) {
            Some(0) => return false,
            Some(i) => {
                self.paths.remove(i);
            }
            None if self.paths.len() == LIMIT => {
                self.paths.pop();
            }
            None => {}
        }
        self.paths.insert(0, path);
        true
    }

    pub(super) fn remove(&mut self, path: &Path) -> bool {
        let Some(i) = self.position(path) else {
            return false;
        };
        self.paths.remove(i);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> PathBuf {
        Path::new(if cfg!(windows) { "C:/" } else { "/" }).join(name)
    }

    #[test]
    fn newest_first_by_full_path_and_unchanged_head_is_a_noop() {
        let mut files = RecentFiles::default();
        let a = file("一/guide.pdf");
        let b = file("二/guide.pdf");
        assert!(files.record(a.clone()));
        assert!(files.record(b.clone()));
        assert!(!files.record(b.clone()));
        assert_eq!(files.paths(), &[b.clone(), a.clone()]);
        assert!(files.record(a.clone()));
        assert_eq!(files.paths(), &[a, b.clone()]);
        assert!(files.remove(&file("一/guide.pdf")));
        assert!(!files.remove(&file("一/guide.pdf")));
        assert_eq!(files.paths(), &[b]);
    }

    #[test]
    fn only_twenty_newest_survive_record_and_load() {
        let paths: Vec<_> = (0..25).rev().map(|i| file(&format!("{i}.pdf"))).collect();
        let mut files = RecentFiles::default();
        for path in paths.iter().rev() {
            assert!(files.record(path.clone()));
        }
        assert_eq!(files.paths(), &paths[..20]);
        let loaded = RecentFiles::from_json(&serde_json::to_string(&paths).unwrap());
        assert_eq!(loaded.paths(), &paths[..20]);
    }

    #[test]
    fn damaged_storage_skips_bad_entries_and_keeps_first_duplicate() {
        for raw in ["", "{", "null", "{}", "42"] {
            assert!(RecentFiles::from_json(raw).paths().is_empty());
        }
        let mut files = RecentFiles::default();
        for path in [
            PathBuf::from("relative.pdf"),
            file("x.txt"),
            file("bad\0name.pdf"),
        ] {
            assert!(!files.record(path));
        }
        let raw = serde_json::json!([
            null,
            42,
            {},
            "relative.pdf",
            file("x.txt"),
            file("bad\0name.pdf"),
            file("A.PDF"),
            file("b.pdf"),
            file("a.pdf")
        ]);
        let loaded = RecentFiles::from_json(&raw.to_string());
        let mut expected = vec![file("A.PDF"), file("b.pdf")];
        if !cfg!(windows) {
            expected.push(file("a.pdf"));
        }
        assert_eq!(loaded.paths(), expected);
    }
}
