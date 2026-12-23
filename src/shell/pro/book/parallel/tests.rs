use super::*;
use nsh_core::element::{Runtime, create_root};
use selection::Highlight;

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

fn aligned(page: &Page, rows: &[(&str, &[(&str, &str)])]) -> Memory {
    let mut memory = Memory::default();
    for (row, &(answer, pairs)) in page.rows.iter().zip(rows) {
        memory.insert(row.key, answer.into()).unwrap();
        memory.remember_pairs(
            row.key,
            pairs.iter().map(|&(a, b)| (a.into(), b.into())).collect(),
        );
    }
    memory
}

fn both_ways(page: &Page, memory: &Memory, a: &str, b: &str) {
    let answer = memory.answer(&page.rows[0].key).unwrap();
    for (reverse, input, target, expected) in [
        (false, a, answer.as_ref(), b),
        (true, b, page.rows[0].source.text.as_str(), a),
    ] {
        let result = page.selection(memory, 0, input, reverse, &focus().id);
        let Highlight::Term(span) = result else {
            panic!("expected {expected:?} for {input:?}, got {result:?}");
        };
        assert_eq!(&target[span], expected);
    }
}

#[test]
fn missing_hints_use_the_actual_gloss_even_when_the_word_order_changes() {
    let p = page(
        0,
        &["3.16  The little stream beneath the hill winds through the woods to the valley."],
    );
    let zh = "3.16  山脚下的小溪穿过树林，蜿蜒流向山谷。";
    let pairs = [("stream", "小溪"), ("woods", "树林"), ("valley", "山谷")];
    for hints in [&pairs[..], &[]] {
        let m = aligned(&p, &[(zh, hints)]);
        for (a, b) in [
            ("hill", "山脚"),
            ("stream", "小溪"),
            ("woods", "树林"),
            ("valley", "山谷"),
        ] {
            both_ways(&p, &m, a, b);
        }
        assert_eq!(
            p.selection(&m, 0, "hill", false, &focus().id),
            p.selection(&m, 0, " “hill,” ", false, &focus().id)
        );
        assert_eq!(
            p.selection(&m, 0, "hill", false, &focus().id),
            p.selection(&m, 0, "the hill", false, &focus().id)
        );
        assert_eq!(
            p.selection(&m, 0, "vall", false, &focus().id),
            Highlight::Marker
        );
    }
}

#[test]
fn narrow_broad_hints_and_clean_line_breaks_in_pdf_and_ocr_selections() {
    let p = page(0, &["They study machine learning."]);
    let m = aligned(
        &p,
        &[("他们研究机器学习。", &[("machine learning", "机器学习")])],
    );
    both_ways(&p, &m, "machine", "机器");
    both_ways(&p, &m, "learning", "学习");
    both_ways(&p, &m, "machine learning", "机器学习");
    let id = focus().id;
    assert_eq!(
        p.selection(&m, 0, "machine\r\nlearning", false, &id),
        p.selection(&m, 0, "machine learning", false, &id)
    );
    let p = page(0, &["这是计算机手册。"]);
    let m = aligned(&p, &[("A computer manual.", &[])]);
    let mut id = id;
    id.from = "";
    id.to = "EN";
    for (text, reverse, target, expected) in [
        ("计 算\r\n机", false, "A computer manual.", "computer"),
        ("computer", true, "这是计算机手册。", "计算机"),
    ] {
        let Highlight::Term(r) = p.selection(&m, 0, text, reverse, &id) else {
            panic!("unmatched {text:?}")
        };
        assert_eq!(&target[r], expected);
    }
}

#[test]
fn verified_phrases_can_be_selected_in_parts_or_joined_without_swallowing_other_words() {
    let p = page(0, &["The blue river flows behind the clock tower."]);
    let m = aligned(
        &p,
        &[(
            "钟楼后方流淌着蓝色河流。",
            &[("blue", "蓝色"), ("river", "河流"), ("clock tower", "钟楼")],
        )],
    );
    both_ways(&p, &m, "blue river", "蓝色河流");
    both_ways(&p, &m, "clock tower", "钟楼");
    let select = |s| p.selection(&m, 0, s, false, &focus().id);
    assert_eq!(select("tower"), select("clock tower"));
    assert_eq!(select("the clock tower"), select("clock tower"));
    assert_eq!(
        select("river flows behind the clock tower"),
        Highlight::Marker
    );
    assert_eq!(select(""), Highlight::Marker);
    assert_eq!(select(&p.rows[0].source.text), Highlight::Paragraph);
}

#[test]
fn same_page_pairs_can_fill_gaps_but_cannot_override_conflicts() {
    let p = page(0, &["The qubit works.", "Second qubit.", "Third qubit."]);
    let m = aligned(
        &p,
        &[
            ("量子位有效。", &[]),
            ("第二个量子位。", &[("qubit", "量子位")]),
            ("第三个量子比特。", &[("qubit", "量子比特")]),
        ],
    );
    both_ways(&p, &m, "qubit", "量子位");
    let mut m = m;
    m.insert(p.rows[0].key, "量子位和量子比特。".into())
        .unwrap();
    assert_eq!(
        p.selection(&m, 0, "qubit", false, &focus().id),
        Highlight::Marker
    );
    let p = page(0, &["The algorithm and the method."]);
    let m = aligned(&p, &[("这种算法和方法。", &[("method", "算法")])]);
    assert_eq!(
        p.selection(&m, 0, "algorithm", false, &focus().id),
        Highlight::Marker
    );
    both_ways(&p, &m, "method", "算法");
}

#[test]
fn unsupported_or_ambiguous_terms_only_mark_the_margin() {
    for (source, answer, word) in [
        ("ID 42", "编号 142", "42"),
        ("42 42", "编号 42", "42"),
        ("ID 42", "42, 42", "42"),
        ("The hill and the hill.", "山坡上", "hill"),
        ("The hill stands tall.", "山坡上有山丘。", "hill"),
        ("The river flows.", "河流旁又有河流。", "river"),
        ("The river flows.", "水在流动。", "river"),
    ] {
        let p = page(0, &[source]);
        let m = aligned(&p, &[(answer, &[])]);
        assert_eq!(
            p.selection(&m, 0, word, false, &focus().id),
            Highlight::Marker
        );
    }
    let p = page(0, &["ID R42 uses algorithms."]);
    let m = aligned(&p, &[("型号 R42 使用算法。", &[])]);
    both_ways(&p, &m, "R42", "R42");
    both_ways(&p, &m, "algorithms", "算法");
    let mut id = focus().id;
    id.from = "DE";
    assert_eq!(
        p.selection(&m, 0, "algorithms", false, &id),
        Highlight::Marker
    );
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
