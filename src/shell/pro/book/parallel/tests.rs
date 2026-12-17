use super::*;
use nsh_core::element::{Runtime, create_root};

fn focus() -> Focus {
    Focus {
        id: Identity {
            doc: [9; 32],
            route: "test".into(),
            from: "EN",
            to: "ZH",
            tier: None,
        },
        page: 0,
        count: 3,
    }
}

fn page(number: usize, lines: &[&str]) -> Rc<Page> {
    let passages: Vec<_> = lines
        .iter()
        .enumerate()
        .map(|(i, s)| Passage {
            page: number,
            text: s.to_string(),
            rects: vec![(0.1, i as f32 * 0.01, 0.6, 0.01)],
        })
        .collect();
    Page::read(
        number as u64 + 12,
        number,
        &json!({"page":number,"passages":passages,"error":""}),
        &focus().id,
    )
    .unwrap()
}

#[test]
fn repeated_paragraphs_share_results_but_keep_their_own_coordinates() {
    let p = page(0, &["Hello", "World", "Hello"]);
    let mut memory = Memory::default();
    assert_eq!(p.summary(&memory), (0, 10));
    let next = p.batch(&memory, false);
    assert_eq!(next.texts, ["Hello", "World"]);
    for (key, text) in next.keys.into_iter().zip(["你好", "世界"]) {
        memory.insert(key, text.into()).unwrap();
    }
    assert_eq!(p.copy(&memory).unwrap(), "你好\n\n世界\n\n你好");
    assert_eq!(p.summary(&memory), (3, 0));
    assert_ne!(p.rows[0].source.rects, p.rows[2].source.rects);
    assert!(
        page(2, &["World", "Hello"])
            .batch(&memory, false)
            .keys
            .is_empty()
    );
}

#[test]
fn batching_limits_and_single_retry_are_enforced() {
    let many: Vec<_> = (0..26).map(|i| format!("text {i}")).collect();
    let p = page(0, &many.iter().map(String::as_str).collect::<Vec<_>>());
    let m = Memory::default();
    assert_eq!(p.batch(&m, false).keys.len(), 24);
    assert_eq!(p.batch(&m, true).keys.len(), 1);
    let p = page(0, &[&"中".repeat(1200), &"文".repeat(900)]);
    assert_eq!(p.batch(&m, false).keys.len(), 1);
}

#[test]
fn returning_to_a_paused_book_removes_paragraphs_translated_while_away() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (owner, b) = create_root(|| Book::with_cache(false));
    let mut plan = Plan::new(
        focus().id,
        "Mock".into(),
        vec![0, 1, 2],
        segments::parse("").unwrap(),
    );
    b.memory.with(|m| {
        for (number, text) in ["river", "wood", "hill"].into_iter().enumerate() {
            plan.add(m, number, text, false).unwrap();
        }
        plan.accept(m, plan.current().unwrap().key, "河流".into())
            .unwrap();
        m.insert(page(2, &["hill"]).rows[0].key, "山丘".into())
            .unwrap();
    });
    b.plan.replace(Some(plan));
    b.stage.set(Stage::Paused);
    b.review_shared_answers();
    assert!(b.stage.get() == Stage::Review);
    b.plan.with(|p| {
        let p = p.as_ref().unwrap();
        assert_eq!((p.done, p.reused, p.remaining()), (1, 1, (1, 4)));
        assert_eq!(p.current().unwrap().page, 1);
    });
    b.memory.with(|m| {
        m.insert(page(1, &["wood"]).rows[0].key, "树林".into())
            .unwrap()
    });
    b.review_shared_answers();
    assert!(b.stage.get() == Stage::Complete);
    assert_eq!(
        b.plan
            .with(|p| b.memory.with(|m| p.as_ref().unwrap().combined(m)))
            .unwrap(),
        "河流\n\n树林\n\n山丘"
    );
    owner.dispose();
}

#[test]
fn next_page_needs_both_permissions_and_never_crosses_the_document_end() {
    let mut f = focus();
    assert_eq!(ahead_page(&f, Run::Off, true), None);
    assert_eq!(ahead_page(&f, Run::Once, true), None);
    assert_eq!(ahead_page(&f, Run::Follow, false), None);
    assert_eq!(ahead_page(&f, Run::Follow, true), Some(1));
    f.page = 2;
    assert_eq!(ahead_page(&f, Run::Follow, true), None);
}

#[test]
fn a_late_failure_stops_following_until_the_reader_explicitly_retries() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (owner, b) = create_root(|| Book::with_cache(false));
    let s = b.parallel;
    let mut f = focus();
    f.page = 1;
    s.focus.replace(Some(f.clone()));
    s.current.set(Some(page(1, &["shared", "other"])));
    s.start(Run::Follow);
    s.fail(0, "pro.parallel.alignment");
    assert_eq!(s.failed_page.get(), Some(0));
    assert!(matches!(s.work(b, &f, s.run.get()), Work::Idle));
    s.start(Run::Once);
    let Work::Send(1, batch) = s.work(b, &f, s.run.get()) else {
        panic!()
    };
    assert_eq!(batch.texts, ["shared"]);
    owner.dispose();
}

#[test]
fn stopping_releases_the_prefetch_and_prevents_following_on_return() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (owner, b) = create_root(|| Book::with_cache(false));
    let s = b.parallel;
    let f = focus();
    s.focus.replace(Some(f.clone()));
    let p = page(0, &["now"]);
    s.current.set(Some(p.clone()));
    s.next.set(Some(page(1, &["next"])));
    s.ahead.set(true);
    s.start(Run::Follow);
    assert!(matches!(s.work(b, &f, Run::Follow), Work::Send(0, _)));
    b.memory
        .with(|m| m.insert(p.rows[0].key, "现在".into()).unwrap());
    assert!(matches!(s.work(b, &f, Run::Once), Work::Done));
    assert!(matches!(s.work(b, &f, Run::Follow), Work::Send(1, _)));
    let cancel = Arc::new(AtomicBool::new(false));
    s.flight.replace(Some(cancel.clone()));
    s.stop();
    assert!(cancel.load(Ordering::Acquire));
    assert!(s.next.get().is_none());
    assert!(s.run.get() == Run::Off);
    assert!(s.current.get().is_some());
    let draft = b.snapshot();
    b.restore_if(draft, |_| true);
    assert!(s.run.get() == Run::Off && !s.ahead.get());
    assert!(b.memory.with(|m| p.batch(m, false).keys.is_empty()));
    owner.dispose();
}
