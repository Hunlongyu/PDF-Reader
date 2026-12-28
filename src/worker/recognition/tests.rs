use super::*;
use crate::protocol::{
    FindOptions, OcrMode, ParallelResult, ParallelTarget, PreviewRequest, ProTextRange,
};

fn pixel(value: u8) -> Bitmap {
    Bitmap {
        width: 1,
        height: 1,
        bgra: vec![value, value, value, 255],
    }
}

#[test]
fn unpolled_result_survives_model_expiry_and_next_page_restarts() {
    let (seen, received) = mpsc::channel();
    let wait = Duration::from_secs(5);
    let worker = Inference::submit(None, pixel(1), Duration::ZERO, move || {
        Ok(move |image: Bitmap| {
            seen.send(image.bgra[0]).unwrap();
            Ok(Vec::new())
        })
    })
    .unwrap();
    assert_eq!(received.recv_timeout(wait), Ok(1));
    // Dropping the recognizer disconnects its sender even though a cancelled
    // caller has left the result unread.
    assert_eq!(
        received.recv_timeout(wait),
        Err(RecvTimeoutError::Disconnected)
    );
    assert!(worker.rx.try_recv().unwrap().is_ok());

    let next = Inference::submit(Some(worker), pixel(2), MODEL_IDLE, || {
        Ok(|image: Bitmap| {
            assert_eq!(image.bgra[0], 2);
            Ok(Vec::new())
        })
    })
    .unwrap();
    assert!(next.rx.recv_timeout(wait).unwrap().is_ok());
}

#[test]
fn model_load_error_reaches_the_caller_and_allows_retry() {
    let wait = Duration::from_secs(5);
    let failed = Inference::submit::<fn(Bitmap) -> Output>(None, pixel(1), MODEL_IDLE, || {
        Err("pro.ocr.invalid".into())
    })
    .unwrap();
    let error = failed.rx.recv_timeout(wait).unwrap().unwrap_err();
    assert_eq!(error.key(), "pro.ocr.invalid");
    let retry = Inference::submit(Some(failed), pixel(2), MODEL_IDLE, || {
        Ok(|_| Ok(Vec::new()))
    })
    .unwrap();
    assert!(retry.rx.recv_timeout(wait).unwrap().is_ok());
}

#[test]
fn cache_remembers_empty_scans_and_evicts_the_oldest_page_first() {
    let mut cache = Cache::default();
    cache.insert(0, Scan::default(), true);
    assert!(cache.entries[&0].raw.is_empty());
    // Simulate a full cache without reserving the entire memory budget.
    let extra = CACHE_BYTES - cache.bytes;
    cache.order.front_mut().unwrap().1 += extra;
    cache.bytes += extra;
    cache.insert(1, Scan::default(), true);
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
                Event::Outline(_) | Event::Sizes(_) | Event::OcrLayerChanged(_) => {}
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
                    assert_eq!(start < 0, page < 2 && query != "42");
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

// Keep all cases requiring the downloaded Tiny model in the opt-in OCR
// fixture test. Release builds run other ignored tests without model assets.
fn check_translation_pages(engine: &OnceCell<Engine>, root: &std::path::Path) {
    use crate::protocol::TranslationSource;
    let path = root.join("samples/ocr-scan.pdf");
    let (mut session, _) = Session::open(engine, 1, path, None, 0, false).unwrap();
    session.ocr.dir = None;
    session.wait_until = None;
    let pull = |id, page, tier| Request::TranslationPage {
        id,
        page,
        tier,
        passages: false,
    };
    let reply = |s: &mut Session<'_>, expected| {
        let Event::TranslationPage { id, page, result } = next(s) else {
            panic!("missing translation page")
        };
        assert_eq!((id, page), expected);
        result.map(|(source, partial)| {
            let TranslationSource::Text(text) = source else {
                panic!("expected text")
            };
            (text, partial)
        })
    };
    let located = |s: &mut Session<'_>, id, page, tier| {
        s.enqueue(Request::TranslationPage {
            id,
            page,
            tier,
            passages: true,
        });
        let Event::TranslationPage {
            id: actual,
            page: target,
            result,
        } = next(s)
        else {
            panic!("missing passages")
        };
        assert_eq!((actual, target), (id, page));
        result.map(|(source, partial)| {
            let TranslationSource::Passages(rows) = source else {
                panic!("expected passages")
            };
            assert!(rows.iter().all(|p| p.page == page && !p.rects.is_empty()));
            (rows, partial)
        })
    };
    session.enqueue(pull(1, 0, None));
    assert_eq!(reply(&mut session, (1, 0)).unwrap(), (String::new(), true));
    session.enqueue(pull(2, 1, None));
    assert_eq!(reply(&mut session, (2, 1)).unwrap(), ("42".into(), true));
    assert_eq!(located(&mut session, 10, 0, None).unwrap(), (vec![], true));
    let (folio, partial) = located(&mut session, 11, 1, None).unwrap();
    assert!(partial && folio.len() == 1 && folio[0].text == "42");
    assert_eq!(
        located(&mut session, 12, 1, Some(Tier::Tiny)).unwrap(),
        (folio, true)
    );
    assert!(session.ocr.worker.is_none());
    session.enqueue(pull(3, 1, Some(Tier::Tiny)));
    assert_eq!(reply(&mut session, (3, 1)).unwrap(), ("42".into(), true));
    session.enqueue(pull(4, 0, Some(Tier::Tiny)));
    assert_eq!(
        reply(&mut session, (4, 0)).unwrap_err().key(),
        "pro.ocr.missing"
    );

    session.ocr.dir = Some(root.join("ocr-sample"));
    session.enqueue(Request::TranslationPage {
        id: 5,
        page: 0,
        tier: Some(Tier::Tiny),
        passages: true,
    });
    assert!(matches!(session.step(), Step::Wait(_)));
    assert_eq!(session.ocr.pending, Some((0, None)));
    session.enqueue(Request::CancelTranslationPage(5));
    assert!(session.translation.is_none());
    session.enqueue(pull(6, 1, Some(Tier::Tiny)));
    session.enqueue(Request::CancelTranslationPage(5));
    let (text, partial) = reply(&mut session, (6, 1)).unwrap();
    assert!(!partial);
    assert!(text.contains("山脊观察") && !text.contains("溪谷观察"));
    assert_eq!(text.matches("42").count(), 1);
    // Exercise pending OCR on a fresh scan as well as a cached mixed page.
    let mixed = session.ocr.cache.entries.remove(&1).unwrap();
    session.ocr.cache = Cache::default();
    session.ocr.cache.insert(1, mixed, false);
    for page in 0..2 {
        let (rows, partial) =
            located(&mut session, 13 + page as u64, page, Some(Tier::Tiny)).unwrap();
        assert!(!partial);
        assert!(rows.iter().any(|p| p.text.contains("本地识别")));
        let text = rows.iter().map(|p| p.text.as_str()).collect::<String>();
        assert_eq!(text.matches("42").count(), page);
        let first = session.ocr.cache.entries[&page].layer().unwrap()[0].rect;
        assert_eq!(rows[0].rects[0], first);
    }
    session.enqueue(pull(7, 2, Some(Tier::Tiny)));
    let native = session.doc.copy_page_range(2, 0, None).unwrap();
    assert_eq!(reply(&mut session, (7, 2)).unwrap(), (native, false));
    session.enqueue(pull(8, 3, None));
    assert_eq!(
        reply(&mut session, (8, 3)).unwrap_err().key(),
        "pdf.page_index"
    );
    drop(session);

    let denied_path = root.join("samples/ocr-scan-restricted.pdf");
    let (mut denied, _) = Session::open(engine, 2, denied_path, None, 0, false).unwrap();
    denied.ocr.dir = Some(root.join("ocr-sample"));
    denied.enqueue(pull(9, 0, Some(Tier::Tiny)));
    assert_eq!(reply(&mut denied, (9, 0)).unwrap_err().key(), "pdf.no_copy");
    for tier in [None, Some(Tier::Tiny)] {
        assert_eq!(
            located(&mut denied, 15, 0, tier).unwrap_err().key(),
            "pdf.no_copy"
        );
    }
    assert!(denied.ocr.worker.is_none());
}

#[test]
#[ignore = "Local PDFium, scripts/make-ocr-sample.py and PP-OCR models in target/ocr-sample/tiny"]
fn mixed_document_ocr_search_previews_and_translation_source() {
    let _lock = crate::pdfium::ENGINE_TEST.lock().unwrap();
    let engine = OnceCell::new();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target");
    check_translation_pages(&engine, &root);
    let path = root.join("samples/ocr-scan.pdf");
    let (mut session, _) = Session::open(&engine, 1, path.clone(), None, 0, false).unwrap();
    let profile = tempfile::tempdir().unwrap();
    let dir = profile.path().join("tiny");
    std::fs::create_dir(&dir).unwrap();
    for asset in ["dict.txt", "det.onnx", "rec.onnx"] {
        std::fs::copy(root.join("ocr-sample/tiny").join(asset), dir.join(asset)).unwrap();
    }
    session.ocr.dir = Some(profile.path().to_owned());
    session.wait_until = None;
    session.enqueue(Request::Identify);
    let Event::Fingerprint(Some(id)) = next(&mut session) else {
        panic!("no fingerprint")
    };
    session.enqueue(Request::OcrSettings {
        tier: Tier::Tiny,
        cache: true,
    });
    let heading = OcrMode::Region((0.06, 0.04, 0.55, 0.09));
    let crop = extract(&mut session, 0, None, heading);
    assert!(
        crop.to_uppercase().contains("ATLAS") && !crop.contains("本地识别"),
        "{crop}"
    );
    assert!(!session.ocr.cached(0));
    assert!(!profile.path().join("cache").exists());
    assert_eq!(search(&mut session, 1, "ATLAS", false), [2]);
    assert_eq!(search(&mut session, 1, "42", false), [1]);

    // Change the query while page 1 is in flight. The replacement search
    // may reuse the pixels but must only publish its own token and matches.
    session.enqueue(find(2, "STALE", true));
    assert!(matches!(
        next(&mut session),
        Event::OcrProgress { token: 2, .. }
    ));
    assert!(matches!(session.step(), Step::Wait(_)));
    assert_eq!(session.ocr.pending, Some((0, None)));
    assert_eq!(search(&mut session, 3, "ATLAS", true), [0, 1, 2]);
    assert_eq!(search(&mut session, 4, "本地识别", true), [0, 1]);
    assert_eq!(search(&mut session, 5, "ATLAS", false), [2]);
    assert_eq!(search(&mut session, 6, "42", true), [1]);
    let extras = session.ocr.cache.entries[&1].extra();
    let scan_key = crate::ocr::search::find(extras, "ATLAS", FindOptions::default()).groups[0].0;
    let native_key = session
        .doc
        .find(1, "42", FindOptions::default())
        .unwrap()
        .groups[0]
        .0;
    session.enqueue(Request::Previews(PreviewRequest {
        token: 7,
        page: 1,
        first: 0,
        starts: vec![native_key, scan_key],
    }));
    let Event::Previews { lines, .. } = next(&mut session) else {
        panic!()
    };
    assert_eq!(lines[0].text, "42");
    assert!(lines[1].text.to_uppercase().contains("ATLAS"));

    for page in 0..2 {
        let text = extract(&mut session, page, None, OcrMode::IfNeeded);
        assert!(text.contains("本地识别"), "{text}");
        assert!(text.to_uppercase().contains("ATLAS"), "{text}");
        // Neither a selected range nor an opt-out may acquire the full scan.
        let native = if page == 0 { "" } else { "42" };
        assert_eq!(
            extract(&mut session, page, Some(1), OcrMode::IfNeeded),
            native
        );
        assert_eq!(extract(&mut session, page, None, OcrMode::Off), native);
        if page == 1 {
            assert_eq!(text.matches("42").count(), 1);
        }
        check_selection(&mut session, page);
    }
    let original = session.doc.copy_page_range(2, 0, None).unwrap();
    assert_eq!(extract(&mut session, 2, None, OcrMode::IfNeeded), original);
    assert!(!session.ocr.cached(2));

    // A scan must not contribute text without a selected model. A subsequent
    // lookup can use the local model and returns locatable evidence.
    for (tier, page) in [(None, 0), (None, 1), (Some(Tier::Tiny), 1)] {
        session.enqueue(Request::Retrieve {
            id: 22,
            question: "本地识别".into(),
            tier,
            pages: vec![page],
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
            // Page two has a readable native folio even without a model.
            assert_eq!(skipped, usize::from(page == 0));
        }
    }

    // Reload a renamed copy without a model worker. Permission is checked
    // even for an otherwise valid disk entry and an explicit region.
    drop(session);
    let renamed = profile.path().join("renamed.pdf");
    std::fs::copy(&path, &renamed).unwrap();
    let (mut again, _) = Session::open(&engine, 2, renamed, None, 0, false).unwrap();
    again.ocr.dir = Some(profile.path().to_owned());
    again.enqueue(Request::Identify);
    let Event::Fingerprint(verified) = next(&mut again) else {
        panic!()
    };
    assert_eq!(verified, Some(id));
    assert!(again.ocr.layer(&again.doc, 0).is_none());
    again.enqueue(Request::OcrSettings {
        tier: Tier::Tiny,
        cache: true,
    });
    check_selection(&mut again, 0);
    assert!(again.ocr.worker.is_none());
    again.enqueue(Request::ReadRange(ReadRange {
        token: 91,
        page: 0,
        last_page: 0,
        start: crate::viewport::OCR_INDEX,
        end: crate::viewport::OCR_INDEX + 4,
        action: crate::protocol::SelectionAction::Copy,
    }));
    again.contexts.push_back(context::Read::new(ProTextRange {
        id: 92,
        page: 0,
        last_page: 0,
        start: crate::viewport::OCR_INDEX,
        end: Some(crate::viewport::OCR_INDEX + 4),
        ocr: OcrMode::Off,
        tier: Tier::Tiny,
    }));
    again.enqueue(Request::Previews(PreviewRequest {
        token: 93,
        page: 1,
        first: 0,
        starts: vec![native_key],
    }));
    again.enqueue(Request::OcrSettings {
        tier: Tier::Small,
        cache: true,
    });
    assert!(again.read_range.is_none() && again.contexts.is_empty());
    assert!(matches!(
        next(&mut again),
        Event::Previews { token: 93, .. }
    ));
    assert!(again.ocr.layer(&again.doc, 0).is_none());
    assert!(
        again
            .ocr
            .copy(&again.doc, 0, crate::viewport::OCR_INDEX, None, false)
            .is_err()
    );
    drop(again);

    let path = root.join("samples/ocr-scan-restricted.pdf");
    let (mut denied, _) = Session::open(&engine, 3, path, None, 0, false).unwrap();
    denied.ocr.dir = Some(profile.path().to_owned());
    denied.ocr.fingerprint = Some(id);
    denied.ocr.persist = true;
    let range = ParallelTarget::Selection {
        start: crate::viewport::OCR_INDEX,
        end: crate::viewport::OCR_INDEX + 4,
    };
    assert!(matches!(denied.parallel_lookup(0, range), ParallelResult::Text(s) if s.is_empty()));
    assert!(matches!(
        denied.parallel_lookup(0, ParallelTarget::Phrase("ATLAS".into())),
        ParallelResult::Hits(h) if h.rects.is_empty()
    ));
    assert!(denied.ocr.layer(&denied.doc, 0).is_none());
    assert!(matches!(denied.ocr.read(&denied.doc, 0), Some(Err(e)) if e.key() == "pdf.no_copy"));
    assert!(
        matches!(denied.ocr.region(&denied.doc, 0, (0., 0., 0.5, 0.5)), Some(Err(e)) if e.key() == "pdf.no_copy")
    );
    assert!(denied.ocr.worker.is_none());
}

fn check_selection(session: &mut Session<'_>, page: usize) {
    use crate::viewport::OCR_INDEX;
    session.enqueue(Request::SelectionBoxes { page });
    let Event::SelectionBoxes {
        ocr: true,
        result: Ok(Some(boxes)),
        ..
    } = next(session)
    else {
        panic!("missing temporary OCR layer")
    };
    let lines = session.ocr.cache.entries[&page].layer().unwrap();
    if page == 0 {
        let title = lines
            .iter()
            .find(|line| line.text.contains("溪谷观察"))
            .unwrap();
        let (_, y, _, h) = title.rect;
        let (word, _) = layer::text_at(lines, (612., 792.), (0.102, y + h / 2.), false).unwrap();
        assert!(word.starts_with('溪'), "left edge missed the first glyph");
    }
    let top = &lines[0].text;
    let i = top.to_uppercase().find("ATLAS").unwrap();
    let pos = top[..i].encode_utf16().count();
    let (x, y, w, h) = boxes[pos + 2];
    session.enqueue(Request::Word {
        token: 1,
        page,
        at: (x + w * 0.5, y + h * 0.5),
        paragraph: false,
    });
    let Event::Word {
        result: Ok((word, marks)),
        ..
    } = next(session)
    else {
        panic!()
    };
    assert_eq!(word.to_uppercase(), "ATLAS");
    assert!(!marks.is_empty());
    let start = OCR_INDEX | pos;
    let end = start + 4;
    let lookup = |ticket, target| Request::ParallelLookup {
        ticket,
        page,
        target,
    };
    session.enqueue(lookup(1, Some(ParallelTarget::Phrase("STALE".into()))));
    session.enqueue(lookup(2, Some(ParallelTarget::Selection { start, end })));
    session.enqueue(lookup(1, None));
    session.enqueue(Request::ReadRange(ReadRange {
        token: 2,
        page,
        last_page: page,
        start,
        end,
        action: crate::protocol::SelectionAction::Copy,
    }));
    let Event::RangeText {
        result: Ok(copied), ..
    } = next(session)
    else {
        panic!()
    };
    assert_eq!(copied, word);
    assert!(matches!(
        next(session),
        Event::ParallelLookup { ticket:2, result:ParallelResult::Text(text), .. } if text == copied
    ));
    session.enqueue(lookup(3, Some(ParallelTarget::Phrase(copied))));
    let Event::ParallelLookup {
        ticket: 3,
        result: ParallelResult::Hits(hits),
        ..
    } = next(session)
    else {
        panic!("missing local phrase hit")
    };
    assert_eq!(hits.groups.len(), 1);
    assert!(crate::paint::contains(
        hits.rects[0],
        (x + w * 0.5, y + h * 0.5)
    ));
    session.contexts.push_back(context::Read::new(ProTextRange {
        id: 81,
        page,
        last_page: page,
        start,
        end: Some(end),
        ocr: OcrMode::Off,
        tier: Tier::Tiny,
    }));
    let Event::ProText {
        result: Ok(excerpt),
        ..
    } = next(session)
    else {
        panic!()
    };
    assert_eq!(excerpt, word);
}

#[test]
fn enabling_disk_cache_never_opts_an_old_request_in() {
    let mut pages = Pages::new();
    pages.set_persist(true);
    assert!(!pages.pending_save);
    pages.pending_save = true;
    pages.set_persist(false);
    pages.set_persist(true);
    assert!(!pages.pending_save);
}

#[test]
fn crop_is_bounded_and_invalid_rects_never_fall_back_to_whole_page() {
    assert_eq!(
        raster((600., 800.), None).unwrap(),
        ((1500, 2000), (0, 0, 1500, 2000))
    );
    assert_eq!(
        raster((600., 800.), Some((0.25, 0.5, 0.5, 0.25))).unwrap(),
        ((4000, 5333), (1000, 2666, 2000, 1334))
    );
    for area in [
        (0., 0., 0., 0.1),
        (-0.1, 0., 0.5, 0.5),
        (0.8, 0., 0.3, 0.2),
        (f32::NAN, 0., 1., 1.),
    ] {
        assert!(raster((600., 800.), Some(area)).is_err());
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

        // The first two of four 24 pt ideographs begin at x=60 pt.
        // Don't let detector padding or CTC timing move the search span.
        let matches = crate::ocr::search::find(
            &session.ocr.cache.entries[&0].raw,
            "溪谷",
            FindOptions::default(),
        );
        let (x, _, width, height) = matches.rects[0];
        assert!((57.0..=63.0).contains(&(x * 612.)), "{tier:?} {x}");
        assert!(
            (105.0..=111.0).contains(&((x + width) * 612.)),
            "{tier:?} {width}"
        );
        assert!(
            (19.0..=28.0).contains(&(height * 792.)),
            "{tier:?} {height}"
        );
    }
}
