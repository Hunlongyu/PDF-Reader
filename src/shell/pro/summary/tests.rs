use super::*;
use plan::{Plan, sections};

fn chapter(start: usize, end: usize) -> book::Chapter {
    book::Chapter {
        title: format!("Chapter {start}"),
        start,
        end,
    }
}

fn document(count: usize, outline: &[book::Chapter]) -> Plan {
    Plan::new(
        Identity {
            doc: [0; 32],
            route: "test".into(),
            tier: None,
            chinese: true,
        },
        "Test".into(),
        sections(Scope::All, 1, count, 0, outline).unwrap(),
    )
}

fn page(number: usize, text: &str) -> Value {
    json!({"page":number, "error":"", "passages":[
        {"page":number, "text":text, "rects":[[0.1,0.2,0.3,0.1]]}
    ]})
}

fn point(refs: &[usize]) -> Point {
    Point {
        kind: api::Kind::Key,
        text: "Summary".into(),
        refs: refs.to_vec(),
    }
}

#[test]
fn current_and_chapter_scopes_never_expand_an_invalid_selection() {
    let outline = [chapter(1, 6), chapter(2, 4), chapter(6, 5), chapter(5, 7)];
    let current = sections(Scope::Current, 7, 7, 0, &outline).unwrap();
    assert_eq!((current[0].first, current[0].last), (6, 6));
    let chosen = sections(Scope::Chapter, 7, 7, 1, &outline).unwrap();
    assert_eq!(chosen.len(), 1);
    assert_eq!((chosen[0].first, chosen[0].last), (2, 4));
    assert_eq!(chosen[0].title, outline[1].title);
    for index in [2, 3, 4] {
        assert!(sections(Scope::Chapter, 1, 7, index, &outline).is_err());
    }
    for n in [0, 8] {
        assert!(sections(Scope::Current, n, 7, 0, &outline).is_err());
    }
    assert!(sections(Scope::All, 1, 0, 0, &[]).is_err());
    assert!(sections(Scope::Chapter, 1, 7, 0, &[]).is_err());
}

#[test]
fn the_whole_book_includes_the_preface_and_partitions_nested_or_unordered_bookmarks() {
    let outline = [chapter(2, 11), chapter(2, 5), chapter(8, 9), chapter(5, 8)];
    for (entries, expected) in [
        (&outline[..], vec![(0, 1), (2, 4), (5, 7), (8, 22)]),
        (&[][..], vec![(0, 9), (10, 19), (20, 22)]),
    ] {
        let plan = document(23, entries);
        let ranges: Vec<_> = plan.sections.iter().map(|s| (s.first, s.last)).collect();
        assert_eq!(ranges, expected);
    }
}

#[test]
fn every_page_is_read_once_and_citations_survive_multiple_levels_of_reduction() {
    // Six batches in the first chapter and six chapters exercise both reduction trees.
    let count = api::MAX_INPUTS * 5 + 6;
    let mut outline = vec![chapter(0, count - 6)];
    outline.extend((count - 5..count).map(|i| chapter(i, i)));
    let mut plan = document(count, &outline);
    for i in 0..count {
        assert_eq!(plan.add(&page(i, "文")), Ok(i + 1));
    }
    plan.finish().unwrap();
    let anchors = [0, count / 2, count - 1];
    let mut extracted = Vec::new();
    let mut notes = 0;
    let mut chapters = 0;
    let mut documents = 0;
    let total = plan.total();
    for i in 0..total {
        let batch = plan.next().unwrap();
        let chars = batch
            .inputs
            .iter()
            .map(|p| p.text.chars().count())
            .sum::<usize>();
        assert!(chars <= api::MAX_CHARS);
        assert!((1..=api::MAX_INPUTS).contains(&batch.inputs.len()));
        match batch.step {
            Step::Extract => extracted.extend(batch.inputs.iter().map(|p| p.page)),
            Step::Chapter => chapters += 1,
            Step::Document => documents += 1,
        }
        if batch.step != Step::Extract {
            notes += chars;
        }
        // Simulate a model preserving one claim per landmark at every stage.
        let mut claims: Vec<_> = anchors
            .iter()
            .filter_map(|a| {
                batch
                    .origins
                    .iter()
                    .position(|ids| ids.contains(a))
                    .map(|index| point(&[index]))
            })
            .collect();
        let mut filler = point(&[0]);
        filler.kind = api::Kind::Conclusion;
        filler.text = "结".repeat(api::MAX_POINT_CHARS);
        claims.resize(api::MAX_POINTS, filler);
        assert_eq!(plan.accept(claims, &batch.origins), Ok(i + 1 == total));
    }
    assert!(extracted.into_iter().eq(1..=count));
    assert!(chapters >= 2 && documents >= 2);
    assert!(notes <= plan.note_budget());
    assert!(plan.sections.iter().all(|s| s.root.is_some()));
    let summary = plan.results.last().unwrap();
    for (claim, source) in summary.iter().zip(anchors) {
        assert_eq!(claim.refs, [source]);
        assert_eq!(plan.sources[claim.refs[0]].page, source);
    }
    assert!(plan.next().is_none());
    assert!(plan.pending_pages().is_empty());
}

#[test]
fn empty_failed_and_partially_read_pages_are_distinct_and_empty_sections_cost_nothing() {
    let mut plan = document(4, &[chapter(0, 1), chapter(2, 3)]);
    plan.add(&json!({"page":0,"error":"","passages":[]}))
        .unwrap();
    plan.add(&json!({"page":1,"error":"pro.ocr.failed"}))
        .unwrap();
    let mut partial = page(2, "可读");
    partial["partial"] = json!(true);
    plan.add(&partial).unwrap();
    plan.add(&json!({"page":3,"error":"pdf.read_text"}))
        .unwrap();
    plan.finish().unwrap();
    assert_eq!(plan.missing, [0]);
    assert_eq!(plan.failed, [1, 3]);
    assert_eq!(plan.partial, [2]);
    assert_eq!(plan.chars, 2);
    assert_eq!(plan.total(), 1);
    assert_eq!(plan.note_budget(), 0);
    assert_eq!(plan.sections[0].root, None);
    assert_eq!(plan.sections[1].root, Some(0));
    assert_eq!(plan.pending_pages(), [2]);
    assert_eq!(plan.next().unwrap().inputs[0].page, 3);

    let mut blank = document(1, &[]);
    blank
        .add(&json!({"page":0,"error":"","passages":[]}))
        .unwrap();
    blank.finish().unwrap();
    assert_eq!(blank.total(), 0);
    assert!(blank.next().is_none());
}

#[test]
fn an_unrenderable_scan_does_not_hide_later_pages_or_mask_worker_loss() {
    let mut plan = document(3, &[]);
    plan.add(&json!({"page":0,"error":"pdf.render_area"}))
        .unwrap();
    plan.add(&json!({"page":1,"error":"pdf.read_page"}))
        .unwrap();
    assert!(
        plan.add(&json!({"page":2,"error":"pdf.renderer_lost"}))
            .is_err()
    );
    assert_eq!(plan.read, 2);
    plan.add(&page(2, "last")).unwrap();
    plan.finish().unwrap();
    assert_eq!(plan.failed, [0, 1]);
    assert_eq!(plan.next().unwrap().inputs[0].page, 3);
}

#[test]
fn permission_mismatched_or_incomplete_page_data_cannot_be_submitted() {
    let mut plan = document(2, &[]);
    assert_eq!(
        plan.add(&json!({"page":0,"error":"pdf.no_copy"})),
        Err("pro.error.permission")
    );
    assert!(plan.add(&page(1, "unexpected")).is_err());
    let mut wrong = page(0, "wrong page");
    wrong["passages"][0]["page"] = json!(1);
    assert!(plan.add(&wrong).is_err());
    assert!(plan.add(&page(0, "  ")).is_err());
    assert_eq!(plan.read, 0);
    plan.add(&page(0, "first")).unwrap();
    assert!(plan.add(&page(0, "duplicate")).is_err());
    assert!(plan.finish().is_err());
    assert!(plan.next().is_none());
}

#[test]
fn a_split_page_retries_only_the_failed_batch_and_prioritizes_distinct_citations() {
    let mut plan = document(1, &[]);
    let mut data = page(0, &"字".repeat(1500));
    let mut passages = vec![data["passages"][0].clone(); api::MAX_CHARS / 1500];
    let split = passages.len();
    passages.push(page(0, "尾")["passages"][0].clone());
    data["passages"] = Value::Array(passages);
    plan.add(&data).unwrap();
    plan.finish().unwrap();
    assert_eq!(plan.chars, api::MAX_CHARS + 1);
    assert_eq!(plan.total(), 3);
    assert_eq!(plan.pending_pages(), [0]);
    let first = plan.next().unwrap();
    assert_eq!(first.inputs.len(), split);
    assert_eq!(
        plan.accept(vec![point(&[0, 1, 2])], &first.origins),
        Ok(false)
    );
    assert_eq!(plan.pending_pages(), [0]);
    let second = plan.next().unwrap();
    assert_eq!(second.inputs[0].text, "尾");
    assert_eq!(
        plan.accept(vec![point(&[0]), point(&[1])], &second.origins),
        Err("pro.summary.invalid")
    );
    assert_eq!(plan.results.len(), 1);
    let retry = plan.next().unwrap();
    assert_eq!(retry.inputs, second.inputs);
    assert_eq!(retry.origins, second.origins);
    assert_eq!(plan.accept(vec![point(&[0])], &retry.origins), Ok(false));
    assert!(plan.pending_pages().is_empty());
    let last = plan.next().unwrap();
    assert_eq!(last.step, Step::Chapter);
    assert_eq!(plan.accept(vec![point(&[0, 1])], &last.origins), Ok(true));
    assert_eq!(plan.results[2][0].refs, [0, split, 1]);
    assert!(plan.accept(vec![point(&[0])], &last.origins).is_err());
}

#[test]
fn preflight_rejects_oversized_ranges_and_too_many_paid_steps() {
    assert_eq!(
        sections(Scope::All, 1, 20_001, 0, &[]).err(),
        Some("pro.summary.limit")
    );
    assert!(sections(Scope::Current, 20_001, 20_001, 0, &[]).is_ok());
    let outline: Vec<_> = (0..4096).map(|i| chapter(i, i)).collect();
    let mut plan = document(outline.len(), &outline);
    for i in 0..outline.len() {
        plan.add(&page(i, "x")).unwrap();
    }
    // Individual extractions fit, but combining them would exceed the limit.
    assert_eq!(plan.finish(), Err("pro.summary.limit"));
}
