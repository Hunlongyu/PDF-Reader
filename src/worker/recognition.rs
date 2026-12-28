//! PDFium stays on the document thread. A single background thread consumes
//! one page at a time, so neither a long search nor a slow model stalls tiles.
use super::*;
use crate::ocr::{Bitmap, Line, MODEL_DIR, Tier};
use crate::protocol::Rect;
use std::collections::HashMap;

pub(super) mod layer;
pub(super) mod mixed;
use mixed::Scan;

#[cfg(test)]
mod tests;

const CACHE_BYTES: usize = 32 * 1024 * 1024;
const MODEL_IDLE: Duration = Duration::from_secs(60);
pub(super) const POLL: Duration = Duration::from_millis(20);
type Output = Result<Vec<Line>, PdfError>;

#[derive(Default)]
struct Cache {
    entries: HashMap<usize, Scan>,
    order: VecDeque<(usize, usize)>,
    changed: VecDeque<Option<usize>>,
    bytes: usize,
}

impl Cache {
    fn insert(&mut self, page: usize, scan: Scan, notify: bool) {
        let size = scan.cost();
        while self.bytes + size > CACHE_BYTES {
            let Some((old, cost)) = self.order.pop_front() else {
                break;
            };
            if self
                .entries
                .remove(&old)
                .is_some_and(|s| s.layer().is_some())
            {
                self.changed.push_back(Some(old));
            }
            self.bytes -= cost;
        }
        self.bytes += size;
        self.order.push_back((page, size));
        if notify && scan.layer().is_some() {
            self.changed.push_back(Some(page));
        }
        self.entries.insert(page, scan);
    }
}

struct Inference {
    tx: SyncSender<Bitmap>,
    rx: Receiver<Output>,
}

impl Inference {
    fn submit<F: FnMut(Bitmap) -> Output>(
        previous: Option<Self>,
        mut bitmap: Bitmap,
        idle: Duration,
        load: impl FnOnce() -> Result<F, PdfError> + Send + 'static,
    ) -> Result<Self, PdfError> {
        // A rendezvous cannot queue a page behind a receiver that just timed
        // out. Only submit after consuming the previous result. If the worker
        // isn't waiting, transfer the same raster to its replacement.
        if let Some(worker) = previous {
            match worker.tx.try_send(bitmap) {
                Ok(()) => return Ok(worker),
                Err(TrySendError::Full(b) | TrySendError::Disconnected(b)) => bitmap = b,
            }
        }
        let (tx, images) = mpsc::sync_channel(0);
        // A cancelled request may never be polled. Buffer its one result so
        // the model can still expire and the next poll can recover the page.
        let (results, rx) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("local-ocr".into())
            .spawn(move || {
                let mut recognize = match load() {
                    Ok(recognize) => recognize,
                    Err(error) => {
                        let _ = results.send(Err(error));
                        return;
                    }
                };
                loop {
                    let result = recognize(bitmap);
                    let failed = result.is_err();
                    if results.send(result).is_err() || failed {
                        break;
                    }
                    let Ok(next) = images.recv_timeout(idle) else {
                        break;
                    };
                    bitmap = next;
                }
            })
            .map_err(|_| PdfError::new("pro.ocr.failed"))?;
        Ok(Self { tx, rx })
    }
}

pub(super) struct Pages {
    cache: Cache,
    dir: Option<PathBuf>,
    pub(super) fingerprint: Option<[u8; 32]>,
    persist: bool,
    pending_save: bool,
    pub(super) tier: Tier,
    worker: Option<Inference>,
    pending: Option<(usize, Option<Rect>)>,
}

impl Pages {
    pub(super) fn new() -> Self {
        Self {
            cache: Cache::default(),
            fingerprint: None,
            persist: false,
            pending_save: false,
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
            self.cache.changed.push_back(None);
            self.pending = None;
            self.tier = tier;
        }
    }

    pub(super) fn cached(&self, page: usize) -> bool {
        self.cache.entries.contains_key(&page)
    }

    pub(super) fn set_persist(&mut self, enabled: bool) {
        self.persist = enabled;
        // Enabling or re-enabling must not retroactively persist an old job.
        self.pending_save &= enabled;
    }

    pub(super) fn changed(&mut self) -> Option<Option<usize>> {
        self.cache.changed.pop_front()
    }

    fn disk(&self) -> Option<(&std::path::Path, [u8; 32])> {
        if !self.persist {
            return None;
        }
        Some((self.dir.as_deref()?, self.fingerprint?))
    }

    // Disk entries are never an alternative path around document permissions.
    fn restore(&mut self, doc: &Document<'_>, page: usize, notify: bool) {
        if !self.cached(page)
            && let Some((root, id)) = self.disk()
            && page < doc.len()
            && doc.check_copy_permission().is_ok()
            && let Some(raw) = crate::ocr::cache::load(root, id, self.tier, page)
        {
            self.cache.insert(page, Scan::new(raw, doc, page), notify);
        }
    }

    // Gestures can reuse a completed page, but never launch inference or
    // silently expand a selection to the rest of a page.
    pub(super) fn layer(&mut self, doc: &Document<'_>, page: usize) -> Option<&[Line]> {
        doc.check_copy_permission().ok()?;
        self.restore(doc, page, false);
        self.cache.entries.get(&page)?.layer()
    }

    pub(super) fn copy(
        &mut self,
        doc: &Document<'_>,
        page: usize,
        start: usize,
        end: Option<usize>,
        interior: bool,
    ) -> Result<String, PdfError> {
        doc.check_copy_permission()?;
        let marked = layer::is_ocr(start) || end.is_some_and(layer::is_ocr);
        if marked || interior {
            if let Some(lines) = self.layer(doc, page) {
                return layer::copy_page_range(lines, start, end);
            }
            if marked {
                return Err("pdf.selection".into());
            }
        }
        match end {
            Some(end) => doc.copy_range(page, start, end),
            None => doc.copy_page_range(page, start, None),
        }
    }

    // Inference is single-flight. Completing an interrupted full page while
    // waiting for a crop can populate its own cache, never the crop's reply.
    fn poll(&mut self, doc: &Document<'_>, page: usize, area: Option<Rect>) -> Option<Output> {
        if let Some((previous, crop)) = self.pending {
            let result = match self.worker.as_ref().unwrap().rx.try_recv() {
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => {
                    self.worker = None;
                    Err("pro.ocr.failed".into())
                }
                Ok(result) => result,
            };
            self.pending = None;
            if (previous, crop) == (page, area) {
                return Some(result);
            }
            if crop.is_none()
                && let Ok(lines) = result
            {
                self.remember(doc, previous, lines);
            }
        }
        self.start(doc, page, area).err().map(Err)
    }

    fn remember(&mut self, doc: &Document<'_>, page: usize, raw: Vec<Line>) {
        if self.cached(page) {
            return;
        }
        if self.pending_save
            && let Some((root, id)) = self.disk()
        {
            crate::ocr::cache::save(root, id, self.tier, page, &raw);
        }
        self.cache.insert(page, Scan::new(raw, doc, page), true);
    }

    pub(super) fn region(&mut self, doc: &Document<'_>, page: usize, area: Rect) -> Option<Output> {
        self.poll(doc, page, Some(area))
    }

    // Pending work is never assigned to a different page or document. A new
    // query may reuse its result, but only the current token publishes hits.
    pub(super) fn read(
        &mut self,
        doc: &Document<'_>,
        page: usize,
    ) -> Option<Result<&Scan, PdfError>> {
        if let Err(error) = doc.check_copy_permission() {
            return Some(Err(error));
        }
        if self.pending.is_none() {
            self.restore(doc, page, true);
        }
        if !self.cached(page) {
            match self.poll(doc, page, None)? {
                Ok(lines) => self.remember(doc, page, lines),
                Err(error) => return Some(Err(error)),
            }
        }
        Some(Ok(&self.cache.entries[&page]))
    }

    fn start(
        &mut self,
        doc: &Document<'_>,
        page: usize,
        area: Option<Rect>,
    ) -> Result<(), PdfError> {
        doc.check_copy_permission()?;
        let (full, region) = raster(doc.size(page)?, area)?;
        let tier = self.tier;
        let dir = self.dir.as_ref().ok_or("pro.ocr.missing")?.join(tier.key());
        if self.worker.is_none() && !crate::ocr::models::installed(&dir, tier) {
            return Err("pro.ocr.missing".into());
        }
        let (_, _, width, height) = region;
        let bgra = doc.render(page, full, region)?;
        let bitmap = Bitmap {
            width,
            height,
            bgra,
        };
        self.worker = Some(Inference::submit(
            self.worker.take(),
            bitmap,
            MODEL_IDLE,
            move || crate::renderer::ocr::recognizer(dir, tier),
        )?);
        self.pending = Some((page, area));
        self.pending_save = self.persist && area.is_none();
        Ok(())
    }
}

type Raster = ((u32, u32), (u32, u32, u32, u32));

fn raster((w, h): Point, area: Option<Rect>) -> Result<Raster, PdfError> {
    let (x, y, a, b) = area.unwrap_or((0., 0., 1., 1.));
    if !(x >= 0. && y >= 0. && a > 0. && b > 0. && x + a <= 1.000001 && y + b <= 1.000001) {
        return Err("pdf.render_area".into());
    }
    // Limit upscaling for small regions. PDFium renders only the crop, and
    // the recognizer sees no pixels from the rest of the page.
    let scale = (2000. / (w * a).max(h * b)).min(8000. / w.max(h));
    let axis = |length: f32, offset: f32, fraction: f32| {
        let full = (length * scale).round().max(1.);
        let start = (offset * full).floor() as u32;
        let end = ((offset + fraction) * full).ceil().min(full) as u32;
        (full as u32, start, end.saturating_sub(start))
    };
    let (width, left, dx) = axis(w, x, a);
    let (height, top, dy) = axis(h, y, b);
    if dx == 0 || dy == 0 {
        return Err("pdf.render_area".into());
    }
    Ok(((width, height), (left, top, dx, dy)))
}
