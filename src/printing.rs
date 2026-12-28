//! Printing uses the live document, including its original permissions and
//! password session. Only small requests and progress cross the UI boundary.
//! The printer thread pulls one band at a time from the PDFium thread.
use crate::{
    pdfium::{Document, RenderTarget},
    protocol::{Event, MAX_PAGES, Point},
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, Sender, SyncSender, TryRecvError},
};

#[cfg(any(unix, test))]
#[cfg_attr(not(unix), allow(dead_code))]
mod unix;
#[cfg(windows)]
mod windows;
#[cfg(unix)]
use unix::run;
#[cfg(windows)]
use windows::run;

const INVALID: &str = "print.invalid_range";
const FAILED: &str = "print.failed";
const CANCELLED: &str = "print.cancelled";

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Job {
    pub title: String,
    pub owner: usize,
    pub pages: Vec<usize>,
    pub copies: u16,
    pub fit: bool,
    pub auto_rotate: bool,
    pub grayscale: bool,
}

impl Job {
    pub(crate) fn valid(&self, count: usize) -> bool {
        (1..=99).contains(&self.copies)
            && !self.pages.is_empty()
            && self.pages.len() <= count
            && self.pages.iter().all(|&page| page < count)
    }
}

/// Convert human page numbers to document indices. Preserve the requested
/// order and print overlaps only once. A typo must never mean "print all".
pub(crate) fn parse_pages(text: &str, count: usize) -> Result<Vec<usize>, &'static str> {
    if !(1..=MAX_PAGES).contains(&count) || text.len() > 16 * 1024 {
        return Err(INVALID);
    }
    let number = |s: &str| {
        let s = s.trim();
        if !s.bytes().all(|b| b.is_ascii_digit()) {
            return Err(INVALID);
        }
        s.parse::<usize>()
            .ok()
            .filter(|&p| (1..=count).contains(&p))
            .ok_or(INVALID)
    };
    let mut seen = vec![false; count];
    let mut pages = Vec::new();
    let mut budget = MAX_PAGES * 4;
    for item in text.split([',', '，', '、', ';', '；']) {
        let (start, end) = match item.split_once(['-', '－', '–', '—', '~', '～']) {
            Some((start, end)) => (number(start)?, number(end)?),
            None => {
                let n = number(item)?;
                (n, n)
            }
        };
        if end < start {
            return Err(INVALID);
        }
        budget = budget.checked_sub(end - start + 1).ok_or(INVALID)?;
        for (page, selected) in seen.iter_mut().enumerate().take(end).skip(start - 1) {
            if !std::mem::replace(selected, true) {
                pages.push(page);
            }
        }
    }
    Ok(pages)
}

type Reply<T> = SyncSender<Result<T, &'static str>>;

enum Work {
    Size(usize, Reply<Point>),
    Raster {
        page: usize,
        full: (u32, u32),
        region: (u32, u32, u32, u32),
        rotation: u8,
        reply: Reply<Vec<u8>>,
    },
    Progress(usize, usize),
    Finished(Result<(), &'static str>),
}

struct Source {
    tx: Sender<Work>,
    cancelled: Arc<AtomicBool>,
    max_dpi: u32,
}

impl Source {
    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    fn max_dpi(&self) -> u32 {
        self.max_dpi
    }

    fn request<T>(&self, work: impl FnOnce(Reply<T>) -> Work) -> Result<T, &'static str> {
        if self.cancelled() {
            return Err(CANCELLED);
        }
        let (tx, rx) = mpsc::sync_channel(1);
        self.tx.send(work(tx)).map_err(|_| CANCELLED)?;
        rx.recv().map_err(|_| CANCELLED)?
    }

    fn size(&self, page: usize) -> Result<Point, &'static str> {
        self.request(|reply| Work::Size(page, reply))
    }

    fn raster(
        &self,
        page: usize,
        full: (u32, u32),
        region: (u32, u32, u32, u32),
        rotation: u8,
    ) -> Result<Vec<u8>, &'static str> {
        if region.2 == 0 || region.3 == 0 || region.2 > 4 * 1024 * 1024 / region.3 {
            return Err(FAILED);
        }
        self.request(|reply| Work::Raster {
            page,
            full,
            region,
            rotation,
            reply,
        })
    }

    fn progress(&self, done: usize, total: usize) {
        let _ = self.tx.send(Work::Progress(done, total));
    }
}

pub(crate) struct Task {
    rx: Receiver<Work>,
    cancelled: Arc<AtomicBool>,
    grayscale: bool,
}

impl Drop for Task {
    fn drop(&mut self) {
        // Closing a tab must unblock the printer even if it's awaiting a band.
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

fn status(phase: &str) -> Event {
    Event::PrintStatus {
        phase: phase.into(),
        done: 0,
        total: 0,
    }
}

impl Task {
    pub(crate) fn start(job: Job, doc: &Document<'_>) -> Result<Self, &'static str> {
        Self::launch(job, doc, run)
    }

    fn launch(
        job: Job,
        doc: &Document<'_>,
        backend: impl FnOnce(&Job, &Source) -> Result<(), &'static str> + Send + 'static,
    ) -> Result<Self, &'static str> {
        if !job.valid(doc.len()) {
            return Err(INVALID);
        }
        let max_dpi = doc.print_dpi().ok_or("print.denied")?;
        let (tx, rx) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let source = Source {
            tx,
            cancelled: cancelled.clone(),
            max_dpi,
        };
        let grayscale = job.grayscale;
        std::thread::Builder::new()
            .name("print".into())
            .spawn(move || {
                let result = backend(&job, &source);
                let _ = source.tx.send(Work::Finished(result));
            })
            .map_err(|_| FAILED)?;
        Ok(Self {
            rx,
            cancelled,
            grayscale,
        })
    }

    pub(crate) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    // Only the document worker may enter PDFium. Return to the request loop
    // between strips so cancellation, typing and scrolling remain responsive.
    pub(crate) fn poll(&mut self, doc: &Document<'_>) -> Option<(Event, bool)> {
        let work = match self.rx.try_recv() {
            Ok(w) => w,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Work::Finished(Err(FAILED)),
        };
        match work {
            Work::Size(page, reply) => {
                let _ = reply.send(doc.size(page).map_err(|_| FAILED));
            }
            Work::Raster {
                page,
                full,
                region,
                rotation,
                reply,
            } => {
                let pixels = doc
                    .render_to(
                        page,
                        full,
                        region,
                        rotation,
                        &self.cancelled,
                        RenderTarget::Print {
                            grayscale: self.grayscale,
                        },
                    )
                    .map_err(|_| {
                        if self.cancelled.load(Ordering::Relaxed) {
                            CANCELLED
                        } else {
                            FAILED
                        }
                    });
                let _ = reply.send(pixels);
            }
            Work::Progress(done, total) => {
                return Some((
                    Event::PrintStatus {
                        phase: "print.progress".into(),
                        done,
                        total,
                    },
                    false,
                ));
            }
            Work::Finished(result) => {
                doc.release_tile_page();
                return Some((status(result.err().unwrap_or("print.done")), true));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_job() -> Job {
        Job {
            title: "Sample".into(),
            owner: 0,
            pages: vec![4, 0],
            copies: 1,
            fit: true,
            auto_rotate: true,
            grayscale: true,
        }
    }

    #[test]
    fn closing_the_document_releases_a_waiting_printer() {
        let (tx, rx) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let source = Source {
            tx,
            cancelled: cancelled.clone(),
            max_dpi: 300,
        };
        let task = Task {
            rx,
            cancelled,
            grayscale: false,
        };
        let thread = std::thread::spawn(move || source.size(0));
        let pending = task
            .rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap();
        drop(task);
        drop(pending);
        assert_eq!(thread.join().unwrap(), Err(CANCELLED));
    }

    #[test]
    #[ignore = "Requires PDFium and target/samples/reading.pdf. Uses a mock printer."]
    fn print_bands_use_only_selected_pages_and_preserve_the_live_session() {
        let _guard = crate::pdfium::ENGINE_TEST.lock().unwrap();
        let engine = crate::pdfium::Engine::new().unwrap();
        let doc = engine
            .open(
                &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("target/samples/reading.pdf"),
                None,
            )
            .unwrap();
        let mut invalid = sample_job();
        invalid.pages.push(doc.len());
        assert!(matches!(
            Task::launch(invalid, &doc, |_, _| panic!("bad pages")),
            Err(INVALID)
        ));
        let mut task = Task::launch(sample_job(), &doc, |job, source| {
            assert_eq!(source.max_dpi(), 300);
            assert_eq!(job.pages, [4, 0]);
            for (i, &page) in job.pages.iter().enumerate() {
                let (w, h) = source.size(page)?;
                assert!(w > 0. && h > 0.);
                let mut has_ink = false;
                for top in [0, 264] {
                    let data = source.raster(page, (408, 528), (0, top, 408, 264), 0)?;
                    assert_eq!(data.len(), 408 * 264 * 4);
                    let pixels = data.as_chunks::<4>().0;
                    has_ink |= pixels.iter().any(|p| p[0] < 192);
                    assert!(pixels.iter().all(|p| p[0] == p[1] && p[1] == p[2]));
                }
                assert!(has_ink);
                source.progress(i + 1, job.pages.len());
            }
            Ok(())
        })
        .unwrap();
        let mut progress = vec![];
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            if let Some((Event::PrintStatus { phase, done, total }, last)) = task.poll(&doc) {
                if last {
                    assert_eq!(phase, "print.done");
                    break;
                }
                progress.push((done, total));
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(progress, [(1, 2), (2, 2)]);
        assert!(!doc.search(0, "休息").unwrap().is_empty());
    }

    #[test]
    fn custom_pages_preserve_order_and_deduplicate_overlapping_ranges() {
        assert_eq!(
            parse_pages(" 5、2 - 4， 3, 7–8, 2", 8),
            Ok(vec![4, 1, 2, 3, 6, 7])
        );
        assert_eq!(parse_pages("1", 1), Ok(vec![0]));
        assert_eq!(parse_pages("1-200000", MAX_PAGES).unwrap().len(), MAX_PAGES);
    }

    #[test]
    fn malformed_or_unavailable_pages_never_expand_to_all_pages() {
        for text in [
            "",
            "0",
            "0-1",
            "5-3",
            "1-6",
            "-1",
            "2-",
            "1,,2",
            "1 2",
            "1-2-3",
            "1,NaN",
            "3,",
            "+2",
            "999999999999999999999999",
        ] {
            assert_eq!(parse_pages(text, 5), Err(INVALID), "{text}");
        }
        assert_eq!(parse_pages("1", 0), Err(INVALID));
    }
}
