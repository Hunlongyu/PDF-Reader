use super::*;
use nsh_core::element::{Runtime, create_root};

fn running(book: Book) -> Rc<Flight> {
    let identity = Identity {
        doc: [5; 32],
        from: "EN",
        to: "ZH",
        route: "mock".into(),
        tier: None,
    };
    let mut plan = Plan::new(
        identity,
        "Mock".into(),
        vec![0, 1],
        segments::parse("").unwrap(),
    );
    book.memory.with(|m| {
        plan.add(m, 0, "river", false).unwrap();
        plan.add(m, 1, "hill", false).unwrap();
    });
    let request = Rc::new(Flight {
        key: plan.current().unwrap().key,
        cancel: Arc::default(),
        reply: Default::default(),
    });
    book.plan.replace(Some(plan));
    book.request.replace(Some(request.clone()));
    book.stage.set(Stage::Running);
    request
}

#[test]
fn switching_tabs_keeps_only_the_submitted_request_and_never_starts_the_next() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (owner, book) = create_root(|| Book::with_cache(false));
    for ready_before_return in [true, false] {
        let request = running(book);
        let draft = book.snapshot();
        book.restore_if(Draft::default(), |_| false);
        assert!(!request.cancel.load(Ordering::Acquire));
        if ready_before_return {
            request.reply.replace(Some(Ok(("河流".into(), true))));
            assert!(!book.deliver(&request));
            assert!(book.stage.get() == Stage::Setup);
        }
        book.restore_if(draft, |id| id.route == "mock");
        if !ready_before_return {
            assert!(book.stage.get() == Stage::Pausing);
            request.reply.replace(Some(Ok(("河流".into(), true))));
            assert!(!book.deliver(&request));
        }
        assert!(book.stage.get() == Stage::Paused);
        assert_eq!(book.progress.get(), 1);
        assert!(!book.deliver(&request));
        book.plan.with(|p| {
            let p = p.as_ref().unwrap();
            assert_eq!(p.remaining(), (1, 4));
            assert_eq!(
                book.memory.with(|m| p.result(m, 0)),
                Some((0, "河流".into()))
            );
        });
        book.restore_if(Draft::default(), |_| false);
    }
    owner.dispose();
}

#[test]
fn changed_route_or_explicit_cancel_discards_pending_work() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (owner, book) = create_root(|| Book::with_cache(false));
    let cancel = running(book).cancel.clone();
    let draft = book.snapshot();
    assert!(!cancel.load(Ordering::Acquire));
    book.restore_if(draft, |id| id.route == "another");
    assert!(cancel.load(Ordering::Acquire));
    assert_eq!(book.error.get(), Some("pro.book.changed"));
    assert!(book.plan.with(|p| p.is_none()));
    let cancel = running(book).cancel.clone();
    book.reset();
    assert!(cancel.load(Ordering::Acquire));
    assert!(book.stage.get() == Stage::Setup);
    owner.dispose();
}

#[test]
fn empty_range_never_selects_a_book_and_permission_errors_stop_extraction() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let (owner, book) = create_root(|| Book::with_cache(false));
    assert!(book.pages(5).is_err());
    book.range.set("1,3-5".into());
    assert_eq!(book.pages(5).unwrap(), [0, 2, 3, 4]);
    book.scope.set(Scope::All);
    assert_eq!(book.pages(5).unwrap(), [0, 1, 2, 3, 4]);
    assert!(book.pages(plan::MAX_PAGES + 1).is_err());
    assert_eq!(
        book.accept_page(&json!({"error":"pdf.no_copy","text":"private"})),
        Err("pro.error.permission")
    );
    owner.dispose();
}
