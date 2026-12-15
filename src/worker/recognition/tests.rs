use super::*;
use crate::protocol::{FindOptions, OcrMode, PreviewRequest, ProTextRange};

#[test]
fn cache_remembers_empty_scans_and_evicts_the_oldest_page_first() {
    let mut cache = Cache::default();
    cache.insert(0, Vec::new());
    assert!(cache.entries[&0].is_empty());
    // Simulate a full cache without reserving the entire memory budget.
    let extra = CACHE_BYTES - cache.bytes;
    cache.order.front_mut().unwrap().1 += extra;
    cache.bytes += extra;
    cache.insert(1, Vec::new());
    assert!(!cache.entries.contains_key(&0));
    assert!(cache.entries.contains_key(&1));
    assert_eq!(cache.bytes, cache.order.front().unwrap().1);
}

fn next(session: &mut Session<'_>) -> Event {
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        assert!(Instant::now() < deadline, "OCR worker timed out");
        match session.step() {
            Step::Wait(delay) => std::thread::sleep(delay.min(POLL)),
            Step::Continue => {}
            Step::Reply(reply) => match reply.event {
                Event::Outline(_) | Event::Sizes(_) => {}
                Event::OcrError { error, .. } => panic!("OCR failed: {error:?}"),
                event => return event,
            },
        }
    }
}

fn find(token: u64, query: &str, ocr: bool) -> Request {
    Request::Find {
        query: query.to_owned(),
        options: FindOptions {
            ocr,
            ..Default::default()
        },
        token,
        start: 0,
    }
}

fn search(session: &mut Session<'_>, token: u64, query: &str, ocr: bool) -> Vec<usize> {
    session.enqueue(find(token, query, ocr));
    let mut hits = Vec::new();
    loop {
        match next(session) {
            Event::OcrProgress {
                token: t, total, ..
            } => {
                assert!(ocr);
                assert_eq!((t, total), (token, 3));
            }
            Event::Found { token: t, pages } => {
                assert_eq!(t, token);
                for (page, matches) in pages {
                    assert_eq!(matches.groups.len(), 1);
                    let (start, end) = matches.groups[0];
                    assert_eq!(start < 0, page < 2);
                    assert_eq!(end, matches.rects.len());
                    assert!(end > 0);
                    for (x, y, w, h) in matches.rects {
                        assert!(x >= 0. && y >= 0. && w > 0. && h > 0.);
                        assert!(x + w <= 1. && y + h <= 1.);
                    }
                    let first = hits.len();
                    session.enqueue(Request::Previews(PreviewRequest {
                        page,
                        first,
                        token,
                        starts: vec![start],
                    }));
                    let Event::Previews {
                        token: t,
                        first: index,
                        lines,
                    } = next(session)
                    else {
                        panic!("missing search preview")
                    };
                    assert_eq!((t, index, lines.len()), (token, first, 1));
                    let fragment: Vec<_> = lines[0]
                        .text
                        .encode_utf16()
                        .skip(lines[0].offset as usize)
                        .take(query.encode_utf16().count())
                        .collect();
                    assert_eq!(String::from_utf16(&fragment).unwrap().to_uppercase(), query);
                    hits.push(page);
                }
            }
            Event::SearchDone(t) => {
                assert_eq!(t, token);
                return hits;
            }
            _ => panic!("unexpected search event"),
        }
    }
}

fn extract(session: &mut Session<'_>, page: usize, end: Option<usize>, ocr: OcrMode) -> String {
    session.contexts.push_back(context::Read::new(ProTextRange {
        id: 9,
        page,
        last_page: page,
        start: 0,
        end,
        ocr,
        tier: Tier::Tiny,
    }));
    let Event::ProText {
        id,
        page: source,
        result,
    } = next(session)
    else {
        panic!("missing page text")
    };
    assert_eq!((id, source), (9, page));
    result.unwrap()
}

#[test]
#[ignore = "Local PDFium, scripts/make-ocr-sample.py and PP-OCR models in target/ocr-sample/tiny"]
fn mixed_document_ocr_search_previews_and_translation_source() {
    let _lock = crate::pdfium::ENGINE_TEST.lock().unwrap();
    let engine = OnceCell::new();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target");
    let path = root.join("samples/ocr-scan.pdf");
    let (mut session, _) = Session::open(&engine, 1, path, None, 0, false).unwrap();
    session.ocr.dir = Some(root.join("ocr-sample"));
    session.wait_until = None;
    assert_eq!(search(&mut session, 1, "ATLAS", false), [2]);
    assert!(session.ocr.worker.is_none());

    // Change the query while page 1 is in flight. The replacement search
    // may reuse the pixels but must only publish its own token and matches.
    session.enqueue(find(2, "STALE", true));
    assert!(matches!(
        next(&mut session),
        Event::OcrProgress { token: 2, .. }
    ));
    assert!(matches!(session.step(), Step::Wait(_)));
    assert_eq!(session.ocr.pending, Some(0));
    assert_eq!(search(&mut session, 3, "ATLAS", true), [0, 1, 2]);
    assert_eq!(search(&mut session, 4, "本地识别", true), [0, 1]);
    assert_eq!(search(&mut session, 5, "ATLAS", false), [2]);

    for page in 0..2 {
        let text = extract(&mut session, page, None, OcrMode::IfEmpty);
        assert!(text.contains("本地识别"), "{text}");
        assert!(text.to_uppercase().contains("ATLAS"), "{text}");
        // Neither a selected range nor an opt-out may acquire the full scan.
        assert!(extract(&mut session, page, Some(1), OcrMode::IfEmpty).is_empty());
        assert!(extract(&mut session, page, None, OcrMode::Off).is_empty());
    }
    let original = session.doc.copy_page_range(2, 0, None).unwrap();
    assert_eq!(extract(&mut session, 2, None, OcrMode::IfEmpty), original);
    assert!(!session.ocr.cached(2));

    // A scan must not contribute text without a selected model. A subsequent
    // lookup can use the local model and returns locatable evidence.
    for tier in [None, Some(Tier::Tiny)] {
        session.enqueue(Request::Retrieve {
            id: 22,
            question: "本地识别".into(),
            tier,
            pages: vec![1],
        });
        assert!(matches!(
            next(&mut session),
            Event::IndexProgress {
                id: 22,
                total: 1,
                ..
            }
        ));
        let Event::Retrieved {
            id: 22,
            result: Ok(sources),
            skipped,
        } = next(&mut session)
        else {
            panic!("missing full-text scan result")
        };
        if tier.is_some() {
            assert_eq!(skipped, 0);
            assert!(
                sources
                    .iter()
                    .any(|s| s.page == 1 && s.text.contains("本地识别") && !s.rects.is_empty())
            );
        } else {
            assert!(sources.is_empty());
            assert_eq!(skipped, 1);
        }
    }
}

#[test]
#[ignore = "Local PDFium, scripts/make-ocr-sample.py and three verified PP-OCR model sets"]
fn switching_offline_models_drops_old_geometry_and_recognizes_again() {
    let _lock = crate::pdfium::ENGINE_TEST.lock().unwrap();
    let engine = OnceCell::new();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target");
    let path = root.join("samples/ocr-scan.pdf");
    let (mut session, _) = Session::open(&engine, 1, path, None, 0, false).unwrap();
    session.ocr.dir = Some(root.join("ocr-sample"));
    for tier in Tier::ALL {
        session.ocr.select(tier);
        assert!(!session.ocr.cached(0));
        assert!(session.ocr.worker.is_none());
        session.contexts.push_back(context::Read::new(ProTextRange {
            id: 42,
            page: 0,
            last_page: 0,
            start: 0,
            end: None,
            ocr: OcrMode::Image,
            tier,
        }));
        let Event::ProText { result, .. } = next(&mut session) else {
            panic!("no OCR output")
        };
        let text = result.unwrap();
        assert!(
            text.contains("本地识别") && text.to_uppercase().contains("ATLAS"),
            "{tier:?} {text}"
        );
        assert!(session.ocr.cached(0));
    }
}
