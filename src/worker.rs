//! All PDFium calls, including destruction, run on this one thread.
mod source;
use crate::{
    pdfium::{Document, Engine},
    protocol::{Event, PdfError, Point, ReadRange, Reply, Request, Tile},
};
use source::Watch;
use std::{
    cell::OnceCell,
    collections::VecDeque,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TryRecvError, TrySendError},
    },
    time::{Duration, Instant},
};

pub fn start(redraw: impl Fn() + Send + 'static) -> (Sender<Request>, Receiver<Reply>) {
    let (tx, requests) = mpsc::channel();
    let (results, rx) = mpsc::sync_channel(2);
    std::thread::spawn(move || while run(&requests, &results, &redraw).is_some() {});
    (tx, rx)
}

fn run(
    requests: &Receiver<Request>,
    results: &SyncSender<Reply>,
    redraw: &impl Fn(),
) -> Option<()> {
    let publish = |reply, session: Option<&Session<'_>>| {
        match results.try_send(reply) {
            Ok(()) => {}
            Err(TrySendError::Disconnected(_)) => return None,
            Err(TrySendError::Full(reply)) => {
                // A minimized window can stop draining the channel. Do not
                // hold a decoded page across a potentially unbounded wait.
                if let Some(s) = session {
                    s.doc.release_tile_page();
                }
                results.send(reply).ok()?;
            }
        }
        redraw();
        Some(())
    };
    let engine = OnceCell::new();
    let mut active: Option<Session<'_>> = None;
    let mut awaiting_resume = false;
    loop {
        // After a validated swap, drain pre-swap requests without running
        // them on the new file. Open/Close can supersede the handshake.
        let request = if awaiting_resume {
            requests.recv().ok()?
        } else {
            match requests.try_recv() {
                Ok(request) => request,
                Err(TryRecvError::Disconnected) => return None,
                Err(TryRecvError::Empty) => match active.as_mut().map(Session::step) {
                    Some(Step::Reply(reply)) => {
                        publish(reply, active.as_ref())?;
                        continue;
                    }
                    Some(Step::Continue) => continue,
                    Some(Step::Wait(delay)) => match requests.recv_timeout(delay) {
                        Ok(request) => request,
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => return None,
                    },
                    None => requests.recv().ok()?,
                },
            }
        };
        match request {
            Request::Open {
                epoch,
                path,
                password,
                page,
                recent,
            } => {
                awaiting_resume = false;
                active = None;
                let event =
                    match Session::open(&engine, epoch, path, password.as_deref(), page, recent) {
                        Ok((session, ready)) => {
                            active = Some(session);
                            ready
                        }
                        Err(error) => Event::Failed(error),
                    };
                publish(Reply { epoch, event }, active.as_ref())?;
            }
            // End this session and release the engine after its last document.
            // The outer loop waits for the next Open on the same channel.
            Request::Close => return Some(()),
            Request::Resume { epoch } => {
                if awaiting_resume && let Some(session) = &mut active {
                    session.epoch = epoch;
                    awaiting_resume = false;
                }
            }
            _ if awaiting_resume => continue,
            Request::Refresh { page, password } => {
                let Some(old) = &mut active else { continue };
                if !old.watch.still_current() {
                    continue;
                }
                let epoch = old.epoch;
                let path = old.watch.path.clone();
                let candidate =
                    Session::open(&engine, epoch, path, password.as_deref(), page, false);
                if !old.watch.still_current() {
                    continue;
                }
                match candidate {
                    Ok((next, Event::Ready { count, size, .. })) => {
                        active = Some(next);
                        awaiting_resume = true;
                        publish(
                            Reply {
                                epoch,
                                event: Event::Refreshed { count, size },
                            },
                            active.as_ref(),
                        )?;
                    }
                    Err(error) if error.is_password() => {
                        publish(
                            Reply {
                                epoch,
                                event: Event::Failed(error),
                            },
                            active.as_ref(),
                        )?;
                    }
                    Err(_) => old.watch.retry(),
                    Ok(_) => unreachable!(),
                }
            }
            Request::Find { token, query, .. } if query.is_empty() => {
                if let Some(session) = &mut active {
                    session.search = None;
                    publish(
                        Reply {
                            epoch: session.epoch,
                            event: Event::SearchDone(token),
                        },
                        Some(session),
                    )?;
                }
            }
            other => {
                if let Some(session) = &mut active {
                    session.enqueue(other);
                }
            }
        }
    }
}

enum Step {
    Reply(Reply),
    Continue,
    Wait(Duration),
}

struct Search {
    query: String,
    token: u64,
    next: usize,
    remaining: usize,
}

// Ready initializes the entire layout to the restored page's size. Only
// exceptions need a message, allocation or redraw.
struct SizeScan {
    seed: usize,
    initial: Point,
    next: usize,
    changes: Vec<(usize, Point)>,
}

impl SizeScan {
    fn new(seed: usize, initial: Point) -> Self {
        Self {
            seed,
            initial,
            next: 0,
            changes: Vec::new(),
        }
    }

    fn step(
        &mut self,
        count: usize,
        read: impl FnOnce(usize) -> Option<Point>,
    ) -> Option<Vec<(usize, Point)>> {
        let page = self.next;
        self.next += 1;
        if page != self.seed
            && let Some(size) = read(page)
            && size != self.initial
        {
            self.changes.push((page, size));
        }
        // Flush by pages visited so sparse corrections arrive promptly, even
        // when a batch ends on the seed page or an unreadable page.
        if !self.changes.is_empty() && (self.next.is_multiple_of(128) || self.next == count) {
            Some(std::mem::take(&mut self.changes))
        } else {
            None
        }
    }
}

struct Session<'a> {
    doc: Document<'a>,
    watch: Watch,
    epoch: u64,
    renders: VecDeque<(Tile, Arc<AtomicBool>, bool)>,
    selection_boxes: Option<usize>,
    read_range: Option<ReadRange>,
    selection: Option<(u64, usize, Point, Point)>,
    link: Option<(usize, Point)>,
    text_links: VecDeque<usize>,
    search: Option<Search>,
    searched_last: bool,
    wait_until: Option<Instant>,
    need_outline: bool,
    size_scan: SizeScan,
}

impl<'a> Session<'a> {
    fn open(
        engine: &'a OnceCell<Engine>,
        epoch: u64,
        path: PathBuf,
        password: Option<&str>,
        target: usize,
        recent: bool,
    ) -> Result<(Self, Event), PdfError> {
        if engine.get().is_none() {
            let _ = engine.set(Engine::new()?);
        }
        let watch = Watch::new(path);
        let doc = engine
            .get()
            .expect("engine initialized")
            .open(&watch.path, password)?;
        let count = doc.len();
        if count > 200_000 {
            return Err(PdfError::new("pdf.page_limit"));
        }
        let page = target.min(count - 1);
        let size = doc.size(page)?;
        let session = Self {
            doc,
            watch,
            epoch,
            renders: VecDeque::new(),
            selection_boxes: None,
            read_range: None,
            selection: None,
            link: None,
            text_links: VecDeque::new(),
            search: None,
            searched_last: false,
            // A cached tab may not need a render request at all.
            wait_until: Some(Instant::now() + Duration::from_millis(200)),
            need_outline: true,
            size_scan: SizeScan::new(page, size),
        };
        let recent = recent.then(|| session.watch.path.clone());
        Ok((
            session,
            Event::Ready {
                count,
                page,
                size,
                recent,
            },
        ))
    }

    fn enqueue(&mut self, request: Request) {
        match request {
            Request::Render {
                tile,
                cancel,
                read_links,
            } => {
                self.renders
                    .retain(|(_, flag, _)| !flag.load(Ordering::Relaxed));
                if !cancel.load(Ordering::Relaxed) {
                    self.renders.push_back((tile, cancel, read_links));
                }
            }
            Request::Find {
                query,
                token,
                start,
            } => {
                let count = self.doc.len();
                let invalid = query.len() > 16 * 1024 || query.contains('\0');
                self.search = Some(Search {
                    query,
                    token,
                    next: start.min(count - 1),
                    remaining: if invalid { 0 } else { count },
                });
                self.searched_last = false;
            }
            Request::SelectionBoxes { page } => self.selection_boxes = Some(page),
            Request::ReadRange(range) => self.read_range = Some(range),
            Request::Select {
                token,
                page,
                from,
                to,
            } => self.selection = Some((token, page, from, to)),
            Request::Link { page, at } => self.link = Some((page, at)),
            Request::TextLinks(page) => {
                if !self.text_links.contains(&page) {
                    self.text_links.push_back(page);
                }
            }
            Request::Open { .. }
            | Request::Refresh { .. }
            | Request::Resume { .. }
            | Request::Close => unreachable!(),
        }
    }

    fn step(&mut self) -> Step {
        // Expire even while a search or the page-size scan is still running.
        // An idle worker wakes once to close the parsed page, then sleeps.
        let now = Instant::now();
        let tile_timeout = self.doc.tile_timeout(now);
        let epoch = self.epoch;
        let reply = |event| Step::Reply(Reply { epoch, event });
        if self.watch.changed(now) {
            return reply(Event::SourceChanged);
        }
        let deadline = self.watch.delay(now);
        let idle = tile_timeout.map_or(deadline, |ttl| ttl.min(deadline));
        if let Some((page, at)) = self.link.take() {
            return match self.doc.link(page, at) {
                Some(dest) => reply(Event::Jump(dest)),
                None => Step::Continue,
            };
        }
        if let Some(range) = self.read_range.take() {
            return reply(Event::RangeText {
                token: range.token,
                action: range.action,
                result: self.doc.copy_range(range.page, range.start, range.end),
            });
        }
        if let Some(page) = self.selection_boxes.take() {
            return reply(Event::SelectionBoxes {
                page,
                result: self.doc.selection_boxes(page),
            });
        }
        if let Some((token, page, from, to)) = self.selection.take() {
            return reply(Event::Selection {
                token,
                page,
                result: self.doc.select(page, from, to),
            });
        }
        if !self.renders.is_empty() {
            let index = self
                .renders
                .iter()
                .position(|(tile, _, _)| !tile.thumb)
                .unwrap_or(0);
            let (tile, cancel, read_links) = self.renders.remove(index).unwrap();
            if cancel.load(Ordering::Relaxed) {
                return Step::Continue;
            }
            let mut links = (read_links && !tile.thumb).then(Vec::new);
            let pixels = self.doc.render_cancellable(
                tile.page,
                tile.full,
                tile.region,
                &cancel,
                links.as_mut(),
            );
            if cancel.load(Ordering::Relaxed) {
                self.doc.release_tile_page();
                return Step::Continue;
            }
            if !tile.thumb {
                self.wait_until = None;
            }
            return reply(Event::Image {
                tile,
                cancel,
                pixels,
                links,
            });
        }

        // Never delay the first bitmap or user interactions for URL detection.
        if let Some(page) = self.text_links.pop_front() {
            let links = self.doc.text_links(page);
            return if links.is_empty() {
                Step::Continue
            } else {
                reply(Event::TextLinks { page, links })
            };
        }
        // Interleave metadata with long searches. Each new query starts at
        // the current page and wraps exactly once, without collecting results.
        let count = self.doc.len();
        if let Some(search) = &mut self.search {
            let token = search.token;
            if search.remaining == 0 {
                self.search = None;
                return reply(Event::SearchDone(token));
            }
            if !self.searched_last || (!self.need_outline && self.size_scan.next == count) {
                let page = search.next;
                search.next = (page + 1) % count;
                search.remaining -= 1;
                self.searched_last = true;
                if let Ok(rects) = self.doc.search(page, &search.query)
                    && !rects.is_empty()
                {
                    return reply(Event::Found { token, page, rects });
                }
                return Step::Continue;
            }
        }
        self.searched_last = false;
        if let Some(until) = self.wait_until {
            if let Some(delay) = until.checked_duration_since(Instant::now()) {
                if self.search.is_some() {
                    return Step::Continue;
                }
                return Step::Wait(idle.min(delay));
            }
            self.wait_until = None;
        }
        if self.need_outline {
            self.need_outline = false;
            return reply(Event::Outline(self.doc.outline()));
        }
        if self.size_scan.next < count {
            if let Some(changes) = self.size_scan.step(count, |page| self.doc.size(page).ok()) {
                return reply(Event::Sizes(changes));
            }
            return Step::Continue;
        }
        Step::Wait(idle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::SelectionAction;
    use std::path::Path;

    #[test]
    #[ignore = "Requires PDFium and the generated sample"]
    fn auto_refresh_keeps_the_old_session_until_a_readable_replacement() {
        use std::fs;
        let _exclusive = crate::pdfium::ENGINE_TEST.lock().unwrap();
        let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/samples/reading.pdf");
        let dir = std::env::temp_dir().join(format!("leaf-refresh-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("active.pdf");
        let staging = dir.join("saving.pdf");
        fs::copy(&sample, &path).unwrap();
        let (tx, rx) = start(|| {});
        let receive = |epoch| {
            let reply = rx.recv_timeout(Duration::from_secs(6)).unwrap();
            assert_eq!(reply.epoch, epoch);
            reply.event
        };
        let refresh = || {
            tx.send(Request::Refresh {
                page: 2,
                password: None,
            })
            .unwrap()
        };
        let cancel = |token| {
            tx.send(Request::Find {
                query: String::new(),
                token,
                start: 0,
            })
            .unwrap()
        };
        tx.send(Request::Open {
            epoch: 1,
            path: path.clone(),
            password: None,
            page: 2,
            recent: true,
        })
        .unwrap();
        assert!(matches!(receive(1), Event::Ready { page: 2, .. }));
        assert!(matches!(receive(1), Event::Outline(_)));

        // A truncated replacement must not send Failed or retire the existing PDF.
        fs::write(&staging, b"%PDF-1.5\n").unwrap();
        fs::rename(&staging, &path).unwrap();
        assert!(matches!(receive(1), Event::SourceChanged));
        refresh();
        tx.send(Request::Link {
            page: 0,
            at: (520. / 612., 1. - 39. / 792.),
        })
        .unwrap();
        assert!(matches!(receive(1), Event::Jump(1)));

        fs::copy(&sample, &staging).unwrap();
        fs::rename(&staging, &path).unwrap();
        assert!(matches!(receive(1), Event::SourceChanged));
        refresh();
        cancel(7);
        assert!(matches!(receive(1), Event::Refreshed { count: 5, .. }));
        tx.send(Request::Resume { epoch: 2 }).unwrap();
        cancel(8);
        // In-flight requests for the old session cannot affect the replacement.
        assert!(matches!(receive(2), Event::SearchDone(8)));
        assert!(matches!(receive(2), Event::Outline(_)));
        drop(tx);
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(3)),
            Err(RecvTimeoutError::Disconnected)
        ));
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn uniform_pages_skip_seed_and_never_send_sizes() {
        let size = (612., 792.);
        for (count, seed) in [(1, 0), (128, 1), (257, 256)] {
            let mut scan = SizeScan::new(seed, size);
            let mut reads = Vec::new();
            for _ in 0..count {
                let batch = scan.step(count, |page| {
                    reads.push(page);
                    Some(size)
                });
                assert!(batch.is_none());
            }
            assert!(reads.into_iter().eq((0..count).filter(|&p| p != seed)));
            assert_eq!(scan.changes.capacity(), 0);
        }
    }

    #[test]
    fn restored_page_sets_default_even_when_first_and_last_pages_differ() {
        let portrait = (612., 792.);
        let landscape = (792., 612.);
        let narrow = (500., 792.);
        let mut scan = SizeScan::new(1, landscape);
        for _ in 0..3 {
            assert!(
                scan.step(4, |page| match page {
                    0 => Some(portrait),
                    2 => Some(landscape),
                    _ => panic!("must not query the restored page twice"),
                })
                .is_none()
            );
        }
        assert_eq!(
            scan.step(4, |_| Some(narrow)),
            Some(vec![(0, portrait), (3, narrow)])
        );
    }

    #[test]
    fn sparse_changes_flush_at_batch_boundaries_and_final_seed() {
        let initial = (612., 792.);
        let wide = (792., 612.);
        let mut scan = SizeScan::new(259, initial);
        for visited in 1..=260 {
            let batch = scan.step(260, |page| match page {
                0 | 127 | 128 | 258 => Some(wide),
                255 => None,
                259 => panic!("must skip the final seed"),
                _ => Some(initial),
            });
            match visited {
                128 => assert_eq!(batch, Some(vec![(0, wide), (127, wide)])),
                256 => assert_eq!(batch, Some(vec![(128, wide)])),
                260 => assert_eq!(batch, Some(vec![(258, wide)])),
                _ => assert!(batch.is_none()),
            }
        }
    }

    // Pause at each redraw to enqueue commands deterministically. No sleeps
    // or assumptions about CPU speed, and no second Engine in this process.
    #[test]
    #[ignore = "Run scripts/prepare-pdfium.ps1 and python scripts/make-sample.py first"]
    fn reading_and_scheduling() {
        let _exclusive = crate::pdfium::ENGINE_TEST.lock().unwrap();
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/samples/reading.pdf");
        assert!(path.is_file(), "Run python scripts/make-sample.py first");
        let (advance, gate) = mpsc::channel();
        let (tx, rx) = start(move || {
            let _ = gate.recv();
        });
        let send = |req| tx.send(req).unwrap();
        let receive = |epoch| {
            let reply = rx.recv_timeout(Duration::from_secs(10)).unwrap();
            assert_eq!(reply.epoch, epoch);
            reply.event
        };
        let next = |epoch| {
            advance.send(()).unwrap();
            receive(epoch)
        };
        let open = |epoch, page, recent| Request::Open {
            epoch,
            path: path.clone(),
            password: None,
            page,
            recent,
        };
        send(open(1, 2, true));
        match receive(1) {
            Event::Ready {
                count,
                page,
                size,
                recent,
            } => {
                assert_eq!((count, page, size), (5, 2, (612., 792.)));
                assert_eq!(recent.as_ref(), Some(&path));
            }
            Event::Failed(error) => panic!("{error:?}"),
            _ => panic!("expected the requested page's size first"),
        }

        let visible = Tile {
            page: 2,
            full: (612, 792),
            region: (0, 0, 612, 792),
            thumb: false,
        };
        let thumb = Tile {
            page: 0,
            full: (102, 132),
            region: (0, 0, 102, 132),
            thumb: true,
        };
        let render = |tile, cancelled| {
            let cancel = Arc::new(AtomicBool::new(cancelled));
            send(Request::Render {
                tile,
                cancel: cancel.clone(),
                read_links: true,
            });
            cancel
        };
        let expect_image = |tile: Tile, flag: &Arc<AtomicBool>| {
            let Event::Image {
                tile: actual,
                pixels,
                cancel,
                links,
            } = next(1)
            else {
                panic!("expected an image");
            };
            assert_eq!(actual, tile);
            assert!(Arc::ptr_eq(&cancel, flag));
            assert_eq!(links.is_some(), !tile.thumb);
            if tile == visible {
                let links = links.unwrap();
                assert_eq!(links.len(), 1);
                assert!(crate::paint::contains(
                    links[0].bounds,
                    (520. / 612., 1. - 39. / 792.)
                ));
            }
            let bytes = pixels.unwrap();
            assert_eq!(bytes.len(), (tile.region.2 * tile.region.3 * 4) as usize);
            assert!(bytes.iter().any(|&channel| channel < 128));
        };
        render(visible, true);
        let bg = render(thumb, false);
        let fg = render(visible, false);
        expect_image(visible, &fg);
        expect_image(thumb, &bg);
        let Event::Outline(outline) = next(1) else {
            panic!("missing outline")
        };
        assert_eq!(outline.len(), 5);
        assert_eq!(outline[0], (0, "从等高线读懂山谷".into(), 0));
        let find = |token, query: &str| {
            send(Request::Find {
                query: query.into(),
                token,
                start: 2,
            })
        };
        // This sample is uniform. Force the interleaved size scan to finish
        // without any redundant Sizes event between the search replies.
        find(8, "absent-phrase-8");
        assert!(matches!(next(1), Event::SearchDone(8)));
        find(9, "absent-phrase-9");
        assert!(matches!(next(1), Event::SearchDone(9)));
        find(10, "FIELD");
        assert!(matches!(
            next(1),
            Event::Found {
                token: 10,
                page: 2,
                ..
            }
        ));
        // Replacing a query after the first hit must interrupt the old scan.
        find(11, "等高线");
        let mut title = None;
        for (expected, n) in [(2, 2), (3, 1), (0, 3)] {
            let Event::Found { token, page, rects } = next(1) else {
                panic!("missing match")
            };
            assert_eq!((token, page, rects.len()), (11, expected, n));
            for &(x, y, w, h) in &rects {
                assert!(x >= 0. && y >= 0. && w > 0. && h > 0. && x + w <= 1. && y + h <= 1.);
            }
            if page == 0 {
                title = Some(rects[0]);
            }
        }
        assert!(matches!(next(1), Event::SearchDone(11)));
        let (x, y, w, h) = title.unwrap();
        // Before an ordinary render, prepare only the last requested page.
        // Use the search result to find character indices, including the
        // generated line breaks before this title, then copy that exact range.
        let queued = render(visible, false);
        send(Request::SelectionBoxes { page: 4 });
        send(Request::SelectionBoxes { page: 0 });
        let Event::SelectionBoxes { page: 0, result } = next(1) else {
            panic!("expected character boxes for the latest page")
        };
        let chars = result.unwrap().expect("sample fits the selection cache");
        let hit = |u: f32| {
            chars
                .iter()
                .position(|&r| crate::paint::contains(r, (x + w * u, y + h / 2.)))
                .expect("title character")
        };
        let (start, end) = (hit(1. / 6.), hit(5. / 6.));
        assert_eq!(end, start + 2);
        for (token, action, end, expected) in [
            (20, SelectionAction::Copy, end, "等高线"),
            (21, SelectionAction::Copy, start, "等"),
            (22, SelectionAction::Search, end, "等高线"),
        ] {
            send(Request::ReadRange(ReadRange {
                token,
                action,
                page: 0,
                start,
                end,
            }));
            let Event::RangeText {
                token: actual,
                action: destination,
                result,
            } = next(1)
            else {
                panic!("expected selected text before the queued render")
            };
            assert_eq!(actual, token);
            assert_eq!(destination, action);
            assert_eq!(result.unwrap(), expected);
        }
        expect_image(visible, &queued);
        for token in [12, 13] {
            send(Request::Select {
                token,
                page: 0,
                from: (x + w / 6., y + h / 2.),
                to: (x + w * 5. / 6., y + h / 2.),
            });
        }
        let Event::Selection {
            token: 13, result, ..
        } = next(1)
        else {
            panic!("expected latest selection")
        };
        let (text, boxes) = result.unwrap();
        assert_eq!(text, "等高线");
        assert!(!boxes.is_empty());
        send(Request::Link {
            page: 0,
            at: (520. / 612., 1. - 39. / 792.),
        });
        assert!(matches!(next(1), Event::Jump(1)));

        let scan = Tile {
            page: 4,
            full: (4896, 6336),
            region: (2200, 2400, 512, 512),
            thumb: false,
        };
        let flag = render(scan, false);
        expect_image(scan, &flag);
        find(14, "FIELD");
        find(15, "");
        assert!(matches!(next(1), Event::SearchDone(15)));
        send(Request::Close);
        send(open(2, usize::MAX, false));
        assert!(matches!(
            next(2),
            Event::Ready {
                page: 4,
                recent: None,
                ..
            }
        ));
        // Queue several explicit opens before letting the worker continue.
        // A failed open must not publish a path or suppress later successes.
        send(Request::Open {
            epoch: 3,
            path: path.join("missing.pdf"),
            password: None,
            page: 0,
            recent: true,
        });
        send(open(4, 0, true));
        send(open(5, 1, true));
        assert!(matches!(next(3), Event::Failed(_)));
        for epoch in [4, 5] {
            assert!(matches!(next(epoch), Event::Ready { recent: Some(p), .. } if p == path));
        }
        drop(tx);
        drop(advance);
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(10)),
            Err(RecvTimeoutError::Disconnected)
        ));
    }
}
