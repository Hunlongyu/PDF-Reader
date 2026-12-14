//! PDFium stays on the document thread. A single background thread consumes
//! one page at a time, so neither a long search nor a slow model stalls tiles.
use super::*;
use crate::ocr::{Bitmap, Engine as Recognizer, Line, MODEL_DIR, Tier};
use std::collections::HashMap;

#[cfg(test)]
mod tests;

const CACHE_BYTES: usize = 32 * 1024 * 1024;
pub(super) const POLL: Duration = Duration::from_millis(20);
type Output = Result<Vec<Line>, PdfError>;

#[derive(Default)]
struct Cache {
    entries: HashMap<usize, Vec<Line>>,
    order: VecDeque<(usize, usize)>,
    bytes: usize,
}

impl Cache {
    fn insert(&mut self, page: usize, lines: Vec<Line>) {
        let size = 128
            + lines.capacity() * size_of::<Line>()
            + lines
                .iter()
                .map(|line| {
                    line.text.capacity()
                        + line.chars.capacity() * size_of::<crate::protocol::Rect>()
                })
                .sum::<usize>();
        while self.bytes + size > CACHE_BYTES {
            let Some((old, cost)) = self.order.pop_front() else {
                break;
            };
            self.entries.remove(&old);
            self.bytes -= cost;
        }
        self.bytes += size;
        self.order.push_back((page, size));
        self.entries.insert(page, lines);
    }
}

struct Inference {
    tx: SyncSender<Bitmap>,
    rx: Receiver<Output>,
}

impl Inference {
    fn start(dir: PathBuf, tier: Tier) -> Result<Self, PdfError> {
        let (tx, images) = mpsc::sync_channel(1);
        let (results, rx) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("local-ocr".into())
            .spawn(move || {
                let mut engine = None;
                while let Ok(bitmap) = images.recv() {
                    let result = (|| {
                        if engine.is_none() {
                            engine = Some(Recognizer::open(&dir, tier)?);
                        }
                        engine.as_ref().unwrap().recognize(bitmap)
                    })();
                    if results.send(result).is_err() {
                        break;
                    }
                }
            })
            .map_err(|_| PdfError::new("pro.ocr.failed"))?;
        Ok(Self { tx, rx })
    }
}

pub(super) struct Pages {
    cache: Cache,
    dir: Option<PathBuf>,
    tier: Tier,
    worker: Option<Inference>,
    pending: Option<usize>,
}

impl Pages {
    pub(super) fn new() -> Self {
        Self {
            cache: Cache::default(),
            tier: Tier::default(),
            dir: std::env::var_os(MODEL_DIR)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute()),
            worker: None,
            pending: None,
        }
    }

    pub(super) fn select(&mut self, tier: Tier) {
        if self.tier != tier {
            self.worker = None;
            self.cache = Cache::default();
            self.pending = None;
            self.tier = tier;
        }
    }

    pub(super) fn cached(&self, page: usize) -> bool {
        self.cache.entries.contains_key(&page)
    }

    // Pending work is never assigned to a different page or document. A new
    // query may reuse its result, but only the current token publishes hits.
    pub(super) fn read(
        &mut self,
        doc: &Document<'_>,
        page: usize,
    ) -> Option<Result<&[Line], PdfError>> {
        if let Some(previous) = self.pending {
            let result = self.worker.as_ref().unwrap().rx.try_recv();
            match result {
                Err(TryRecvError::Empty) => {
                    return self
                        .cache
                        .entries
                        .get(&page)
                        .map(|lines| Ok(lines.as_slice()));
                }
                Err(TryRecvError::Disconnected) => {
                    self.worker = None;
                    self.pending = None;
                    return Some(Err("pro.ocr.failed".into()));
                }
                Ok(result) => {
                    self.pending = None;
                    match result {
                        Ok(lines) => self.cache.insert(previous, lines),
                        Err(error) if previous == page => return Some(Err(error)),
                        Err(_) => {}
                    }
                }
            }
        }
        if !self.cached(page) {
            return self.start(doc, page).err().map(Err);
        }
        Some(Ok(&self.cache.entries[&page]))
    }

    fn start(&mut self, doc: &Document<'_>, page: usize) -> Result<(), PdfError> {
        doc.check_copy_permission()?;
        if self.worker.is_none() {
            let dir = self
                .dir
                .as_ref()
                .map(|root| root.join(self.tier.key()))
                .filter(|dir| crate::ocr::models::installed(dir, self.tier))
                .ok_or("pro.ocr.missing")?;
            self.worker = Some(Inference::start(dir, self.tier)?);
        }
        let (w, h) = doc.size(page)?;
        // Use a predictable resolution independent of DPI, view zoom or dark mode.
        let scale = 2000. / w.max(h);
        let width = (w * scale).round().max(1.) as u32;
        let height = (h * scale).round().max(1.) as u32;
        let bgra = doc.render(page, (width, height), (0, 0, width, height))?;
        self.worker
            .as_ref()
            .unwrap()
            .tx
            .try_send(Bitmap {
                width,
                height,
                bgra,
            })
            .map_err(|_| PdfError::new("pro.ocr.failed"))?;
        self.pending = Some(page);
        Ok(())
    }
}
