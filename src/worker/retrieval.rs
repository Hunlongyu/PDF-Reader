//! Cancellation keeps completed pages available only for the same open
//! document, page selection, and OCR model.
use super::{Step, index::Index, recognition};
use crate::{
    ocr::Tier,
    pdfium::Document,
    protocol::{Event, PdfError, Reply},
};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Retrieval {
    index: Index,
    tier: Option<Tier>,
    // Empty means the whole document. `next` counts processed pages within
    // the selection, while the index and OCR use original document page IDs.
    pages: Vec<usize>,
    next: usize,
    skipped: usize,
    pending_ocr: Option<Tier>,
    native_indexed: bool,
    blocked: Option<PdfError>,
    query: Option<Query>,
}

struct Query {
    id: u64,
    question: String,
    progress: Option<(usize, Instant)>,
}

impl Query {
    fn report(&mut self, processed: usize, now: Instant) -> bool {
        if let Some((last, at)) = self.progress
            && (last == processed || now.duration_since(at) < Duration::from_millis(80))
        {
            return false;
        }
        self.progress = Some((processed, now));
        true
    }
}

impl Retrieval {
    pub(super) fn start(
        &mut self,
        id: u64,
        question: String,
        tier: Option<Tier>,
        pages: Vec<usize>,
    ) {
        if self.tier != tier || self.pages != pages {
            // Check ordering once, before relying on the last page for bounds.
            let invalid = pages.windows(2).any(|pair| pair[0] >= pair[1]);
            *self = Self {
                tier,
                pages,
                blocked: invalid.then(|| PdfError::new("pdf.page_index")),
                ..Self::default()
            };
        }
        self.query = Some(Query {
            id,
            question,
            progress: None,
        });
    }

    pub(super) fn cancel(&mut self, id: u64) {
        if self.query.as_ref().is_some_and(|query| query.id == id) {
            self.query = None;
        }
    }

    pub(super) fn active(&self) -> bool {
        self.query.is_some()
    }

    fn record(&mut self, result: Result<bool, PdfError>) -> Result<(), PdfError> {
        let result = if self.index.full() {
            Err("pdf.selection_limit".into())
        } else {
            result
        };
        match result {
            Ok(true) => {}
            Err(error) if matches!(error.key(), "pdf.no_copy" | "pdf.selection_limit") => {
                // Release a potentially large partial index. Never answer from
                // its prefix, including on subsequent questions.
                self.index = Index::default();
                self.blocked = Some(error.clone());
                return Err(error);
            }
            // A model can be installed/repaired while the document stays open.
            Err(error) if matches!(error.key(), "pro.ocr.missing" | "pro.ocr.invalid") => {
                return Err(error);
            }
            _ => self.skipped += 1,
        }
        self.pending_ocr = None;
        self.native_indexed = false;
        self.next += 1;
        Ok(())
    }

    pub(super) fn step(
        &mut self,
        doc: &Document<'_>,
        ocr: &mut recognition::Pages,
        epoch: u64,
    ) -> Step {
        let Some(query) = &mut self.query else {
            return Step::Continue;
        };
        let id = query.id;
        let count = doc.len();
        let total = if self.pages.is_empty() {
            count
        } else {
            self.pages.len()
        };
        let result = if let Some(error) = &self.blocked {
            Err(error.clone())
        } else if self.pages.last().is_some_and(|&page| page >= count) {
            Err("pdf.page_index".into())
        } else if self.next == total {
            Ok(self.index.query(&query.question))
        } else {
            if query.report(self.next, Instant::now()) {
                return Step::Reply(Reply {
                    epoch,
                    event: Event::IndexProgress {
                        id,
                        processed: self.next,
                        total,
                    },
                });
            }
            let page = if self.pages.is_empty() {
                self.next
            } else {
                self.pages[self.next]
            };
            let added = if let Some(tier) = self.pending_ocr {
                // Search or translation may have changed the shared OCR tier.
                ocr.select(tier);
                let Some(result) = ocr.read(doc, page) else {
                    return Step::Wait(recognition::POLL);
                };
                result.map(|scan| self.index.push_ocr(page, scan.extra()) || self.native_indexed)
            } else {
                let result = self.index.push(doc, page);
                if let (Ok(native), Some(tier)) = (&result, self.tier)
                    && (!native || doc.has_scan(page))
                {
                    self.native_indexed = *native;
                    self.pending_ocr = Some(tier);
                    return Step::Continue;
                }
                result
            };
            match self.record(added) {
                Ok(()) => return Step::Continue,
                Err(error) => Err(error),
            }
        };
        self.query = None;
        Step::Reply(Reply {
            epoch,
            event: Event::Retrieved {
                id,
                result,
                skipped: self.skipped,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_is_immediate_then_throttled_even_while_polling_ocr() {
        let now = Instant::now();
        let mut query = Query {
            id: 1,
            question: "谷地".into(),
            progress: None,
        };
        assert!(query.report(0, now));
        assert!(!query.report(1, now + Duration::from_millis(79)));
        assert!(query.report(2, now + Duration::from_millis(80)));
        assert!(!query.report(2, now + Duration::from_secs(1)));
        assert!(query.report(3, now + Duration::from_secs(1)));
    }

    #[test]
    fn pending_ocr_resumes_only_for_the_same_tier() {
        let mut job = Retrieval::default();
        job.start(1, "one".into(), Some(Tier::Tiny), vec![]);
        job.record(Ok(true)).unwrap();
        job.record(Ok(false)).unwrap();
        job.pending_ocr = job.tier;
        job.cancel(1);
        assert!(!job.active());
        job.start(2, "two".into(), Some(Tier::Tiny), vec![]);
        job.cancel(1);
        assert!(job.active());
        assert_eq!(job.pending_ocr, Some(Tier::Tiny));
        assert!(job.record(Err("pro.ocr.missing".into())).is_err());
        assert_eq!((job.next, job.skipped), (2, 1));
        assert!(job.blocked.is_none());
        job.record(Err("pro.ocr.failed".into())).unwrap();
        assert_eq!((job.next, job.skipped), (3, 2));
        assert_eq!(job.pending_ocr, None);
        job.pending_ocr = job.tier;
        job.start(3, "three".into(), Some(Tier::Small), vec![]);
        assert_eq!((job.next, job.skipped, job.pending_ocr), (0, 0, None));
    }

    #[test]
    fn permission_and_capacity_failures_block_partial_answers() {
        for key in ["pdf.no_copy", "pdf.selection_limit"] {
            let mut job = Retrieval::default();
            job.start(1, "one".into(), None, vec![]);
            job.record(Ok(true)).unwrap();
            assert_eq!(job.record(Err(key.into())).unwrap_err().key(), key);
            assert_eq!((job.next, job.skipped), (1, 0));
            job.start(2, "two".into(), None, vec![]);
            assert_eq!(job.blocked.unwrap().key(), key);
        }
    }

    #[test]
    fn ranges_require_strict_order_and_reset_pending_ocr() {
        let mut job = Retrieval::default();
        for pages in [vec![2, 0], vec![2, 2]] {
            job.start(1, "one".into(), None, pages);
            assert_eq!(job.blocked.as_ref().unwrap().key(), "pdf.page_index");
        }
        job.start(2, "two".into(), Some(Tier::Tiny), vec![0, 2]);
        assert!(job.blocked.is_none());
        job.record(Ok(false)).unwrap();
        job.pending_ocr = job.tier;
        job.start(3, "three".into(), Some(Tier::Tiny), vec![0, 2]);
        assert_eq!((job.next, job.skipped, job.pending_ocr), (1, 1, job.tier));
        job.start(4, "four".into(), Some(Tier::Tiny), vec![1, 3]);
        assert_eq!((job.next, job.skipped, job.pending_ocr), (0, 0, None));
    }

    #[test]
    #[ignore = "Run scripts/prepare-pdfium.ps1 and python scripts/make-sample.py first"]
    fn cancel_resume_and_query_again_without_reindexing() {
        use crate::pdfium::{ENGINE_TEST, Engine};
        let _exclusive = ENGINE_TEST.lock().unwrap();
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/samples/reading.pdf");
        let engine = Engine::new().unwrap();
        let doc = engine.open(&path, None).unwrap();
        let mut ocr = recognition::Pages::new();
        let mut job = Retrieval::default();
        let mut step = |job: &mut Retrieval| job.step(&doc, &mut ocr, 9);
        let progress = |step| {
            let Step::Reply(Reply { epoch: 9, event }) = step else {
                panic!("missing progress")
            };
            let Event::IndexProgress {
                id,
                processed,
                total,
            } = event
            else {
                panic!("unexpected event")
            };
            assert_eq!(total, doc.len());
            (id, processed)
        };
        job.start(1, "first".into(), None, vec![]);
        assert_eq!(progress(step(&mut job)), (1, 0));
        assert!(matches!(step(&mut job), Step::Continue));
        job.cancel(1);
        assert!(matches!(step(&mut job), Step::Continue));
        job.start(2, "休息".into(), None, vec![]);
        assert_eq!(progress(step(&mut job)), (2, 1));
        for page in 1..doc.len() {
            let mut next = step(&mut job);
            if matches!(next, Step::Reply(_)) {
                assert_eq!(progress(next), (2, page));
                next = step(&mut job);
            }
            assert!(matches!(next, Step::Continue));
            assert_eq!(job.next, page + 1);
        }
        let first_hit = |step| {
            let Step::Reply(Reply { epoch: 9, event }) = step else {
                panic!("missing result")
            };
            let Event::Retrieved {
                id,
                result,
                skipped,
            } = event
            else {
                panic!("unexpected event")
            };
            assert_eq!(skipped, 1);
            (id, result.unwrap()[0].page)
        };
        assert_eq!(first_hit(step(&mut job)), (2, 0));
        assert!(!job.active());
        job.start(3, "stream".into(), None, vec![]);
        assert_eq!(first_hit(step(&mut job)), (3, 2));
        assert!(!job.active());
    }

    #[test]
    #[ignore = "Run scripts/prepare-pdfium.ps1 and python scripts/make-sample.py first"]
    fn selected_pages_keep_original_numbers_and_never_leak_previous_hits() {
        use crate::pdfium::{ENGINE_TEST, Engine};
        let _exclusive = ENGINE_TEST.lock().unwrap();
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/samples/reading.pdf");
        let engine = Engine::new().unwrap();
        let doc = engine.open(&path, None).unwrap();
        let mut ocr = recognition::Pages::new();
        let mut job = Retrieval::default();
        let mut retrieve = |id, question: &str, pages: &[usize], rebuild: bool| {
            job.start(id, question.into(), None, pages.to_vec());
            let mut first = None;
            for _ in 0..=pages.len() * 2 {
                match job.step(&doc, &mut ocr, 9) {
                    Step::Continue => {}
                    Step::Wait(_) => panic!("OCR is disabled"),
                    Step::Reply(reply) => match reply.event {
                        Event::IndexProgress {
                            id: current,
                            processed,
                            total,
                        } => {
                            assert_eq!((current, total), (id, pages.len()));
                            first.get_or_insert(processed);
                        }
                        Event::Retrieved {
                            id: current,
                            result,
                            skipped,
                        } => {
                            assert_eq!((current, skipped), (id, 0));
                            assert_eq!(first, rebuild.then_some(0));
                            return result;
                        }
                        _ => panic!("unexpected event"),
                    },
                }
            }
            panic!("did not finish within two steps per page");
        };
        assert_eq!(retrieve(1, "休息", &[0, 2], true).unwrap()[0].page, 0);
        assert_eq!(retrieve(2, "stream", &[0, 2], false).unwrap()[0].page, 2);
        assert!(retrieve(3, "休息", &[1, 2], true).unwrap().is_empty());
        assert_eq!(retrieve(4, "stream", &[1, 2], false).unwrap()[0].page, 2);
        let error = retrieve(5, "休息", &[0, doc.len()], false).unwrap_err();
        assert_eq!(error.key(), "pdf.page_index");
    }
}
