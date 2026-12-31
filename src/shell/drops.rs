//! Virtual files (e.g. Windows compressed folders) have no durable path.
//! Keep the backing files through tab close/reopen, outside the saved session.
use super::*;
use nsh_core::picker::{PickedFile, PickedStatus};
use tempfile::TempDir;

const LIMIT: u64 = 256 * 1024 * 1024;
#[derive(Default)]
pub(super) struct Files {
    entries: Vec<(PathBuf, TempDir)>,
    bytes: u64,
}
impl Files {
    pub(super) fn contains(&self, path: &Path) -> bool {
        self.entries.iter().any(|(p, _)| recent::same_path(p, path))
    }
}
fn materialize(name: &str, bytes: &[u8]) -> std::io::Result<(PathBuf, TempDir)> {
    use std::io::Write;
    if !bytes.windows(5).take(1024).any(|w| w == b"%PDF-") {
        return Err(std::io::Error::other("not a PDF"));
    }
    let dir = tempfile::Builder::new().prefix("reader-drop-").tempdir()?;
    // Do not interpret a drag source's name as a path or a device.
    let leaf = name.rsplit(['/', '\\']).next().unwrap_or("");
    let stem = Path::new(leaf)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let safe: String = stem
        .chars()
        .filter(|c| c.is_alphanumeric() || " -_.".contains(*c))
        .take(60)
        .collect();
    let path = dir.path().join(format!("PDF-{safe}.pdf"));
    std::fs::File::create_new(&path)?.write_all(bytes)?;
    Ok((path, dir))
}
impl Ui {
    pub(super) fn open_promised(self, files: &[PickedFile], first_only: bool) {
        let mut batch = Vec::new();
        let mut rejected = false;
        for f in files {
            if !f.name.to_ascii_lowercase().ends_with(".pdf") && f.mime != "application/pdf" {
                continue;
            }
            let size = f.data.len() as u64;
            if f.status != PickedStatus::Read
                || size == 0
                || size != f.len
                || !self.dropped.with(|cache| {
                    if size > LIMIT - cache.bytes {
                        return false;
                    }
                    cache.bytes += size;
                    true
                })
            {
                rejected = true;
                continue;
            }
            batch.push((f.name.clone(), f.data.clone()));
            if first_only {
                break;
            }
        }
        if batch.is_empty() && !rejected {
            return;
        }
        spawn(async move {
            for (name, data) in batch {
                let n = data.len() as u64;
                if let Ok(Ok((path, dir))) = blocking(move || materialize(&name, &data)).await {
                    self.dropped
                        .with(|cache| cache.entries.push((path.clone(), dir)));
                    self.open(&path);
                } else {
                    self.dropped.with(|cache| cache.bytes -= n);
                    rejected = true;
                }
            }
            if rejected {
                show_error(t!("common.open_pdf"), t!("drop.failed"))
            }
        });
    }
}
#[test]
fn virtual_pdf_has_private_path_and_session_lifetime() {
    let (path, dir) = materialize("../a/../../CON:bad.pdf", b"%PDF-1.7").unwrap();
    assert_eq!(path.parent(), Some(dir.path()));
    assert!(path.is_file());
    drop(dir);
    assert!(!path.exists());
    assert!(materialize("hello.pdf", b"not pdf").is_err());
}
