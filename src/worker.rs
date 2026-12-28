//! All PDFium calls, including destruction, run on this one thread.
#[cfg(feature = "pro")]
mod context;
#[cfg(feature = "pro")]
mod index;
#[cfg(feature = "pro")]
mod recognition;
#[cfg(feature = "pro")]
mod retrieval;
mod source;
use crate::{
    pdfium::{Document, Engine},
    protocol::{Event, PageMatches, Part, PdfError, Point, ReadRange, Reply, Request, Tile},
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

pub(super) fn start(redraw: impl Fn() + Send + 'static) -> (Sender<Request>, Receiver<Reply>) {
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
    // Keep the epoch even if the current document failed to open. A new
    // preparation must still receive an answer in the requesting epoch.
    let mut current_epoch = 0;
    let mut prepared: Option<(u64, Session<'_>)> = None;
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
            Request::Ping => publish(
                Reply {
                    epoch: 0,
                    event: Event::Pong,
                },
                active.as_ref(),
            )?,
            Request::Open {
                epoch,
                path,
                password,
                page,
                recent,
            } => {
                awaiting_resume = false;
                current_epoch = epoch;
                prepared = None;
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
            Request::PrepareTab {
                ticket,
                path,
                page,
                preview_rotation,
                restore_tool,
            } => {
                // Release any superseded candidate before opening another.
                // Never ask for a password or run interactive work on it.
                prepared = None;
                let event = if !awaiting_resume
                    && active.is_some()
                    && let Some((session, event)) = Session::prepare_tab(
                        &engine,
                        current_epoch,
                        ticket,
                        path,
                        page,
                        preview_rotation,
                        restore_tool,
                    ) {
                    prepared = Some((ticket, session));
                    event
                } else {
                    Event::TabPrepared {
                        ticket,
                        count: 0,
                        page: 0,
                        size: (0., 0.),
                        revision: None,
                        fingerprint: None,
                        preview: None,
                    }
                };
                publish(
                    Reply {
                        epoch: current_epoch,
                        event,
                    },
                    active.as_ref(),
                )?;
            }
            Request::DiscardTab { ticket } => {
                if prepared.as_ref().is_some_and(|(id, _)| *id == ticket) {
                    prepared = None;
                }
            }
            Request::CommitTab { ticket, epoch } => {
                // The UI has already changed epochs. Even on a failed handoff
                // no subsequent request may be interpreted against the old PDF.
                current_epoch = epoch;
                awaiting_resume = false;
                active = prepared.take().and_then(|(id, mut session)| {
                    if id != ticket || !session.watch.still_current() {
                        return None;
                    }
                    session.epoch = epoch;
                    // A restored viewport can have every visible tile already.
                    session.wait_until = None;
                    Some(session)
                });
                if active.is_none() {
                    publish(
                        Reply {
                            epoch,
                            event: Event::RendererLost,
                        },
                        None,
                    )?;
                }
            }
            // End this session and release the engine after its last document.
            // The outer loop waits for the next Open on the same channel.
            Request::Close => return Some(()),
            Request::Resume { epoch } => {
                if awaiting_resume && let Some(session) = &mut active {
                    current_epoch = epoch;
                    session.epoch = epoch;
                    awaiting_resume = false;
                }
            }
            _ if awaiting_resume => continue,
            #[cfg(feature = "pro")]
            Request::ProText(range) => {
                if let Some(session) = &mut active {
                    if session.contexts.len() < 4 {
                        session.contexts.push_back(context::Read::new(range));
                    } else {
                        let event = Event::ProText {
                            id: range.id,
                            page: range.page,
                            result: Err("pdf.read_text".into()),
                        };
                        publish(
                            Reply {
                                epoch: session.epoch,
                                event,
                            },
                            Some(session),
                        )?;
                    }
                }
            }
            Request::Print { job, revision } => {
                let Some(session) = active.as_mut() else {
                    continue;
                };
                let total = job.pages.len();
                let phase = if session.printing.is_some() {
                    "print.busy"
                } else if revision.is_none() || revision != session.watch.revision() {
                    "print.changed"
                } else {
                    match crate::printing::Task::start(job, &session.doc) {
                        Ok(task) => {
                            session.printing = Some(task);
                            "print.waiting"
                        }
                        Err(error) => error,
                    }
                };
                publish(
                    Reply {
                        epoch: session.epoch,
                        event: Event::PrintStatus {
                            phase: phase.into(),
                            done: 0,
                            total,
                        },
                    },
                    active.as_ref(),
                )?;
            }
            Request::ImageAt {
                token,
                page,
                at,
                copy,
            } => {
                if let Some(session) = &active {
                    let event = Event::ImageAt {
                        token,
                        result: session.doc.image_at(page, at, copy),
                    };
                    publish(
                        Reply {
                            epoch: session.epoch,
                            event,
                        },
                        Some(session),
                    )?;
                }
            }
            Request::Properties { token, page } => {
                if let Some(session) = &active {
                    let event = Event::Properties {
                        token,
                        data: Box::new(session.doc.properties(page)),
                    };
                    publish(
                        Reply {
                            epoch: session.epoch,
                            event,
                        },
                        Some(session),
                    )?;
                }
            }
            Request::Refresh { page, password } => {
                prepared = None;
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
                    Ok((
                        next,
                        Event::Ready {
                            count,
                            size,
                            revision,
                            ..
                        },
                    )) => {
                        active = Some(next);
                        awaiting_resume = true;
                        publish(
                            Reply {
                                epoch,
                                event: Event::Refreshed {
                                    count,
                                    size,
                                    revision,
                                },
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
    options: crate::protocol::FindOptions,
    token: u64,
    next: usize,
    remaining: usize,
    batch: SearchBatch,
    no_text: bool,
    #[cfg(feature = "pro")]
    image: Option<PageMatches>,
    #[cfg(feature = "pro")]
    reported_error: bool,
}

// Keep the first hit immediate. A dense search would otherwise block on the
// two-slot image channel and wake the renderer once for every matching page.
#[derive(Default)]
struct SearchBatch {
    pages: Vec<(usize, PageMatches)>,
    rects: usize,
    sent: Option<Instant>,
}

impl SearchBatch {
    const INTERVAL: Duration = Duration::from_millis(16);
    const PAGES: usize = 16;
    const RECTS: usize = 1024;

    fn ready(&self, now: Instant, last: bool) -> bool {
        !self.pages.is_empty()
            && (last
                || self.pages.len() >= Self::PAGES
                || self.rects >= Self::RECTS
                || self
                    .sent
                    .is_none_or(|t| now.duration_since(t) >= Self::INTERVAL))
    }

    fn take(&mut self, now: Instant) -> Vec<(usize, PageMatches)> {
        self.sent = Some(now);
        self.rects = 0;
        std::mem::take(&mut self.pages)
    }

    fn push(
        &mut self,
        page: usize,
        matches: PageMatches,
        now: Instant,
    ) -> Option<Vec<(usize, PageMatches)>> {
        // Never split the rectangles of a page. Even a single page above
        // the batch limit travels alone and is capped by PDFium's MAX_RECTS.
        let previous = (!self.pages.is_empty() && self.rects + matches.rects.len() > Self::RECTS)
            .then(|| self.take(now));
        self.rects += matches.rects.len();
        self.pages.push((page, matches));
        previous
    }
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

// The ordinary source-watch wakeup checks this deadline. Keep hot PDFium
// resources while scrolling and avoid paying a cold start on every page.
#[cfg(windows)]
struct CacheTrim {
    revision: [u8; 32],
    due: Option<Instant>,
    earliest: Instant,
}

#[cfg(windows)]
impl CacheTrim {
    const QUIET: Duration = Duration::from_secs(8);
    const INTERVAL: Duration = Duration::from_secs(60);
    const MAX_OPEN: Duration = Duration::from_millis(40);

    fn activity(&mut self, now: Instant, dirty: bool) {
        if dirty || self.due.is_some() {
            self.due = Some(self.earliest.max(now + Self::QUIET));
        }
    }

    fn ready(&mut self, now: Instant) -> bool {
        if self.due.is_some_and(|due| now >= due) {
            self.due = None;
            self.earliest = now + Self::INTERVAL;
            return true;
        }
        false
    }
}

struct Session<'a> {
    doc: Document<'a>,
    watch: Watch,
    printing: Option<crate::printing::Task>,
    #[cfg(windows)]
    trim: Option<CacheTrim>,
    fingerprint: Option<source::Fingerprint>,
    identify: bool,
    epoch: u64,
    renders: VecDeque<(Tile, Arc<AtomicBool>, bool)>,
    selection_boxes: Option<usize>,
    read_range: Option<(ReadRange, String, usize, bool)>,
    #[cfg(feature = "pro")]
    contexts: VecDeque<context::Read>,
    #[cfg(feature = "pro")]
    translation: Option<context::TranslationPage>,
    #[cfg(feature = "pro")]
    parallel: Option<(u64, usize, crate::protocol::ParallelTarget)>,
    #[cfg(feature = "pro")]
    ocr: recognition::Pages,
    #[cfg(feature = "pro")]
    retrieval: retrieval::Retrieval,
    yield_copy: bool,
    word: Option<(u64, usize, Point, bool)>,
    end_boxes: Option<usize>,
    parts: VecDeque<(u64, usize, Part)>,
    selection: Option<(u64, usize, Point, Point)>,
    link: Option<(usize, Point)>,
    text_links: VecDeque<usize>,
    search: Option<Search>,
    previews: Option<crate::protocol::PreviewRequest>,
    searched_last: bool,
    wait_until: Option<Instant>,
    need_outline: bool,
    size_scan: SizeScan,
}

impl<'a> Session<'a> {
    fn prepare_tab(
        engine: &'a OnceCell<Engine>,
        epoch: u64,
        ticket: u64,
        path: PathBuf,
        page: usize,
        preview_rotation: Option<u8>,
        restore_tool: bool,
    ) -> Option<(Self, Event)> {
        let (
            mut session,
            Event::Ready {
                count,
                page,
                size,
                revision: Some(revision),
                ..
            },
        ) = Self::open(engine, epoch, path, None, page, false).ok()?
        else {
            return None;
        };
        // Verify the incoming book while the old one is still on screen.
        // Overlap the read with the preview and spend at most one frame
        // waiting on the renderer. A slow read continues across CommitTab.
        let mut fingerprint = source::Fingerprint::for_tab(&session.watch);
        let deadline = Instant::now() + Duration::from_millis(16);
        if restore_tool && fingerprint.is_none() {
            session.fingerprint = source::Fingerprint::start(&session.watch);
        }
        // The preview is optional. A render failure should still let the
        // viewport switch and request the visible page at its actual scale.
        let preview = preview_rotation.and_then(|rotation| {
            let tile = Tile::tab_preview(page, size, rotation)?;
            let pixels = session
                .doc
                .render_cancellable(
                    page,
                    tile.full,
                    tile.region,
                    rotation,
                    &AtomicBool::new(false),
                    None,
                )
                .ok()?;
            Some((tile, pixels))
        });
        if let Some(task) = &session.fingerprint
            && let Some(id) = task.poll(deadline.saturating_duration_since(Instant::now()))
        {
            fingerprint = id;
            session.fingerprint = None;
        }
        if !session.watch.still_current() {
            return None;
        }
        #[cfg(feature = "pro")]
        {
            session.ocr.fingerprint = fingerprint;
        }
        Some((
            session,
            Event::TabPrepared {
                ticket,
                count,
                page,
                size,
                revision: Some(revision),
                fingerprint,
                preview,
            },
        ))
    }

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
        #[cfg(windows)]
        let opened = Instant::now();
        let watch = Watch::new(path);
        let doc = engine
            .get()
            .expect("engine initialized")
            .open(&watch.path, password)?;
        let count = doc.len();
        if count > crate::protocol::MAX_PAGES {
            return Err(PdfError::new("pdf.page_limit"));
        }
        let page = target.min(count - 1);
        let size = doc.size(page)?;
        let revision = watch.revision();
        let session = Self {
            doc,
            watch,
            printing: None,
            #[cfg(windows)]
            trim: revision
                .filter(|_| password.is_none() && opened.elapsed() <= CacheTrim::MAX_OPEN)
                .map(|revision| CacheTrim {
                    revision,
                    due: None,
                    earliest: opened,
                }),
            fingerprint: None,
            identify: false,
            epoch,
            renders: VecDeque::new(),
            selection_boxes: None,
            read_range: None,
            #[cfg(feature = "pro")]
            contexts: VecDeque::new(),
            #[cfg(feature = "pro")]
            translation: None,
            #[cfg(feature = "pro")]
            parallel: None,
            #[cfg(feature = "pro")]
            ocr: recognition::Pages::new(),
            #[cfg(feature = "pro")]
            retrieval: retrieval::Retrieval::default(),
            yield_copy: false,
            word: None,
            end_boxes: None,
            parts: VecDeque::new(),
            selection: None,
            link: None,
            text_links: VecDeque::new(),
            search: None,
            previews: None,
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
                revision,
            },
        ))
    }

    fn enqueue(&mut self, request: Request) {
        #[cfg(windows)]
        if let Some(trim) = &mut self.trim
            && !matches!(request, Request::ReleaseIdleHeap)
        {
            trim.activity(
                Instant::now(),
                matches!(request, Request::Render { .. } | Request::Find { .. }),
            );
        }
        match request {
            #[cfg(windows)]
            Request::ReleaseIdleHeap => crate::release_idle_heap(),
            #[cfg(feature = "pro")]
            Request::OcrSettings { tier, cache } => {
                self.ocr.set_persist(cache);
                if self.ocr.tier != tier {
                    self.ocr.select(tier);
                    // The shell cancels pending extraction on a model change.
                    // Never use a previous layer's indices against the new tier.
                    self.contexts.clear();
                    self.translation = None;
                    self.parallel = None;
                    self.enqueue(Request::CancelSelection);
                    self.selection_boxes = None;
                    self.retrieval = Default::default();
                    if self
                        .previews
                        .as_ref()
                        .is_some_and(|r| r.starts.iter().any(|&i| i < 0))
                    {
                        self.previews = None;
                    }
                    if self.search.as_ref().is_some_and(|s| s.options.ocr) {
                        self.search = None;
                    }
                }
            }
            #[cfg(feature = "pro")]
            Request::Retrieve {
                id,
                question,
                tier,
                pages,
            } => self.retrieval.start(id, question, tier, pages),
            #[cfg(feature = "pro")]
            Request::CancelRetrieve(id) => self.retrieval.cancel(id),
            #[cfg(feature = "pro")]
            Request::TranslationPage {
                id,
                page,
                tier,
                passages,
            } => {
                self.translation = Some(context::TranslationPage::new(id, page, tier, passages));
            }
            #[cfg(feature = "pro")]
            Request::CancelTranslationPage(id) => {
                if self.translation.as_ref().is_some_and(|task| task.id == id) {
                    self.translation = None;
                }
            }
            #[cfg(feature = "pro")]
            Request::ParallelLookup {
                ticket,
                page,
                target,
            } => {
                if let Some(target) = target {
                    self.parallel = Some((ticket, page, target));
                } else if self.parallel.as_ref().is_some_and(|p| p.0 == ticket) {
                    self.parallel = None;
                }
            }
            Request::Identify => {
                self.identify = true;
                if self.fingerprint.is_none() {
                    self.fingerprint = source::Fingerprint::start(&self.watch);
                }
            }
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
                options,
                token,
                start,
            } => {
                self.previews = None;
                let count = self.doc.len();
                let invalid = query.len() > 16 * 1024 || query.contains('\0');
                self.search = Some(Search {
                    query,
                    options,
                    token,
                    next: start.min(count - 1),
                    remaining: if invalid { 0 } else { count },
                    batch: SearchBatch::default(),
                    no_text: !invalid,
                    #[cfg(feature = "pro")]
                    image: None,
                    #[cfg(feature = "pro")]
                    reported_error: false,
                });
                self.searched_last = false;
            }
            Request::Previews(req) => self.previews = Some(req),
            #[cfg(feature = "pro")]
            Request::ProText(_) => unreachable!(),
            Request::SelectionBoxes { page } => self.selection_boxes = Some(page),
            Request::ReadRange(range) => {
                self.read_range = Some((range, String::new(), 0, true));
                self.yield_copy = false;
            }
            Request::CancelSelection => {
                // Keep the anchor map request: a new gesture on the same page
                // can be waiting for it already.
                self.read_range = None;
                self.parts.clear();
                self.end_boxes = None;
                self.word = None;
                self.selection = None;
            }
            Request::Word {
                token,
                page,
                at,
                paragraph,
            } => self.word = Some((token, page, at, paragraph)),
            Request::EndBoxes(page) => self.end_boxes = Some(page),
            Request::Part { token, page, part } => {
                self.parts.retain(|(t, p, _)| *t == token && *p != page);
                if part == Part::Full {
                    self.parts.push_back((token, page, part));
                } else {
                    self.parts.push_front((token, page, part));
                }
            }
            Request::Select {
                token,
                page,
                from,
                to,
            } => self.selection = Some((token, page, from, to)),
            Request::CancelPrint => {
                if let Some(task) = &self.printing {
                    task.cancel();
                }
            }
            Request::Link { page, at } => self.link = Some((page, at)),
            Request::TextLinks(page) => {
                if !self.text_links.contains(&page) {
                    self.text_links.push_back(page);
                }
            }
            Request::Ping
            | Request::Open { .. }
            | Request::PrepareTab { .. }
            | Request::DiscardTab { .. }
            | Request::CommitTab { .. }
            | Request::ImageAt { .. }
            | Request::Print { .. }
            | Request::Properties { .. }
            | Request::Refresh { .. }
            | Request::Resume { .. }
            | Request::Close => unreachable!(),
        }
    }

    #[cfg(feature = "pro")]
    fn parallel_lookup(
        &mut self,
        page: usize,
        target: crate::protocol::ParallelTarget,
    ) -> crate::protocol::ParallelResult {
        use crate::protocol::{MAX_PRO_TEXT_CHARS, ParallelResult, ParallelTarget};
        match target {
            ParallelTarget::Selection { start, end } => {
                let text = self
                    .ocr
                    .copy(&self.doc, page, start, Some(end), false)
                    .ok()
                    .filter(|s| s.chars().nth(MAX_PRO_TEXT_CHARS).is_none())
                    .unwrap_or_default();
                ParallelResult::Text(text)
            }
            ParallelTarget::Phrase(phrase) => {
                // Use the same layer as selection. A mixed layer already
                // contains the native rows, so each match is counted once.
                let options = crate::protocol::FindOptions {
                    match_case: true,
                    // "hill" inside "uphill" is not a second hit. PDFium's
                    // whole-word option is unsuitable for unspaced CJK.
                    whole_word: phrase.bytes().all(|b| b.is_ascii_alphanumeric()),
                    ..Default::default()
                };
                let hits = if self.doc.check_copy_permission().is_err() {
                    PageMatches::default()
                } else if let Some(lines) = self.ocr.layer(&self.doc, page) {
                    crate::ocr::search::find(lines, &phrase, options)
                } else {
                    self.doc.find(page, &phrase, options).unwrap_or_default()
                };
                ParallelResult::Hits(hits)
            }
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
            self.printing = None;
            return reply(Event::SourceChanged);
        }
        #[cfg(feature = "pro")]
        if let Some(page) = self.ocr.changed() {
            return reply(Event::OcrLayerChanged(page));
        }
        let deadline = self.watch.delay(now);
        let mut idle = tile_timeout.map_or(deadline, |ttl| ttl.min(deadline));
        if let Some(task) = &mut self.printing {
            if let Some((event, finished)) = task.poll(&self.doc) {
                if finished {
                    self.printing = None;
                    #[cfg(windows)]
                    if let Some(trim) = &mut self.trim {
                        trim.activity(Instant::now(), true);
                    }
                }
                return reply(event);
            }
            idle = idle.min(Duration::from_millis(16));
        }
        if self.identify {
            if let Some(id) = self
                .fingerprint
                .as_ref()
                .map_or(Some(None), |task| task.poll(Duration::ZERO))
            {
                self.identify = false;
                self.fingerprint = None;
                #[cfg(feature = "pro")]
                {
                    self.ocr.fingerprint = id;
                }
                return reply(Event::Fingerprint(id));
            }
            idle = idle.min(Duration::from_millis(25));
        }
        if let Some((page, at)) = self.link.take() {
            return match self.doc.link(page, at) {
                Some(dest) => reply(Event::Jump(dest)),
                None => Step::Continue,
            };
        }
        if let Some((token, page, at, paragraph)) = self.word.take() {
            #[cfg(feature = "pro")]
            if let Some(lines) = self.ocr.layer(&self.doc, page) {
                return reply(Event::Word {
                    token,
                    page,
                    result: self
                        .doc
                        .size(page)
                        .and_then(|size| recognition::layer::text_at(lines, size, at, paragraph)),
                });
            }
            return reply(Event::Word {
                token,
                page,
                result: self.doc.text_at(page, at, paragraph),
            });
        }
        if !(std::mem::take(&mut self.yield_copy) && self.renders.iter().any(|(t, _, _)| !t.thumb))
            && let Some((mut range, mut text, mut units, _first)) = self.read_range.take()
        {
            // Yield to the request loop between pages, including empty scans.
            let last = range.page == range.last_page;
            #[cfg(feature = "pro")]
            let page_text = self.ocr.copy(
                &self.doc,
                range.page,
                range.start,
                last.then_some(range.end),
                !_first && !last,
            );
            #[cfg(not(feature = "pro"))]
            let page_text = if last {
                self.doc.copy_range(range.page, range.start, range.end)
            } else {
                self.doc.copy_page_range(range.page, range.start, None)
            };
            let result = page_text.and_then(|item| {
                if !item.is_empty() {
                    if !text.is_empty()
                        && !text.ends_with(['\r', '\n'])
                        && !item.starts_with(['\r', '\n'])
                    {
                        text.push_str("\r\n");
                        units += 2;
                    }
                    units += item.encode_utf16().count();
                    if units > crate::pdfium::MAX_COPY_CHARS {
                        return Err("pdf.selection_limit".into());
                    }
                    text.push_str(&item);
                }
                Ok(())
            });
            if result.is_ok() && !last {
                range.start = 0;
                range.page += 1;
                self.read_range = Some((range, text, units, false));
                self.yield_copy = true;
                return Step::Continue;
            }
            return reply(Event::RangeText {
                token: range.token,
                action: range.action,
                result: result.map(|_| range.action.prepare(text)),
            });
        }
        if let Some(page) = self.selection_boxes.take() {
            #[cfg(feature = "pro")]
            let layer = self.ocr.layer(&self.doc, page);
            return reply(Event::SelectionBoxes {
                page,
                #[cfg(feature = "pro")]
                ocr: layer.is_some(),
                #[cfg(feature = "pro")]
                result: layer.map_or_else(
                    || self.doc.selection_boxes(page),
                    recognition::layer::selection_boxes,
                ),
                #[cfg(not(feature = "pro"))]
                result: self.doc.selection_boxes(page),
            });
        }
        if let Some(page) = self.end_boxes.take() {
            #[cfg(feature = "pro")]
            let layer = self.ocr.layer(&self.doc, page);
            return reply(Event::EndBoxes {
                page,
                #[cfg(feature = "pro")]
                ocr: layer.is_some(),
                #[cfg(feature = "pro")]
                result: layer.map_or_else(
                    || self.doc.selection_boxes(page),
                    recognition::layer::selection_boxes,
                ),
                #[cfg(not(feature = "pro"))]
                result: self.doc.selection_boxes(page),
            });
        }
        if let Some((token, page, part)) = self.parts.pop_front() {
            #[cfg(feature = "pro")]
            if let Some(lines) = self.ocr.layer(&self.doc, page) {
                return reply(Event::Part {
                    token,
                    page,
                    part,
                    result: self
                        .doc
                        .size(page)
                        .and_then(|size| recognition::layer::highlight_part(lines, size, part)),
                });
            }
            return reply(Event::Part {
                token,
                page,
                part,
                result: self.doc.highlight_part(page, part),
            });
        }
        if let Some((token, page, from, to)) = self.selection.take() {
            #[cfg(feature = "pro")]
            if let Some(lines) = self.ocr.layer(&self.doc, page) {
                return reply(Event::Selection {
                    token,
                    page,
                    result: self
                        .doc
                        .size(page)
                        .and_then(|size| recognition::layer::select(lines, size, from, to)),
                });
            }
            return reply(Event::Selection {
                token,
                page,
                result: self.doc.select(page, from, to),
            });
        }
        #[cfg(feature = "pro")]
        if let Some((ticket, page, target)) = self.parallel.take() {
            return reply(Event::ParallelLookup {
                ticket,
                page,
                result: self.parallel_lookup(page, target),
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
                tile.rotation,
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

        // A selection change or a Ctrl+C must not cancel a submitted source
        // snapshot. Yield to UI requests and rendering between pages.
        #[cfg(feature = "pro")]
        if let Some(mut read) = self.contexts.pop_front() {
            if let Some(event) = read.step(&self.doc, &mut self.ocr) {
                return reply(event);
            }
            let waiting = read.waiting_for_image();
            if waiting {
                self.contexts.push_front(read);
                return Step::Wait(idle.min(recognition::POLL));
            }
            self.contexts.push_back(read);
            return Step::Continue;
        }

        // Translation has its own slot so pausing a batch never cancels a
        // user's selection, chat quotation or manual OCR task.
        #[cfg(feature = "pro")]
        if let Some(task) = &mut self.translation {
            if let Some(event) = task.step(&self.doc, &mut self.ocr) {
                self.translation = None;
                return reply(event);
            }
            return Step::Wait(idle.min(recognition::POLL));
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
        if let Some(req) = self.previews.take() {
            // Negative keys address OCR text, including hits on a page whose
            // bounded cache entry has since been evicted.
            #[cfg(feature = "pro")]
            if req.starts.iter().any(|&i| i < 0) {
                let Some(result) = self.ocr.read(&self.doc, req.page) else {
                    self.previews = Some(req);
                    return Step::Wait(idle.min(recognition::POLL));
                };
                let mut lines = result
                    .map(|scan| crate::ocr::search::previews(scan.extra(), &req.starts))
                    .unwrap_or_else(|_| vec![Default::default(); req.starts.len()]);
                let native: Vec<_> = req.starts.iter().copied().filter(|&i| i >= 0).collect();
                if !native.is_empty()
                    && let Ok(previews) = self.doc.previews(req.page, &native)
                {
                    let targets = lines.iter_mut().zip(&req.starts).filter(|(_, i)| **i >= 0);
                    for ((slot, _), preview) in targets.zip(previews) {
                        *slot = preview;
                    }
                }
                return reply(Event::Previews {
                    token: req.token,
                    first: req.first,
                    lines,
                });
            }
            let lines = self
                .doc
                .previews(req.page, &req.starts)
                .unwrap_or_else(|_| vec![Default::default(); req.starts.len()]);
            return reply(Event::Previews {
                token: req.token,
                first: req.first,
                lines,
            });
        }
        // Interleave metadata with long searches. Each new query starts at
        // the current page and wraps exactly once. Yield to the request loop
        // after every page, including while collecting a partial batch.
        let count = self.doc.len();
        if let Some(search) = &mut self.search {
            let token = search.token;
            // Check between pages, including empty pages, before SearchDone.
            #[cfg(feature = "pro")]
            let flush = search.image.is_some();
            #[cfg(not(feature = "pro"))]
            let flush = false;
            if search.batch.ready(now, search.remaining == 0 || flush) {
                return reply(Event::Found {
                    token,
                    pages: search.batch.take(now),
                });
            }
            if search.remaining == 0 {
                let no_text = search.no_text;
                self.search = None;
                return reply(if no_text {
                    Event::NoText(token)
                } else {
                    Event::SearchDone(token)
                });
            }
            if !self.searched_last || (!self.need_outline && self.size_scan.next == count) {
                let page = search.next;
                #[cfg(not(feature = "pro"))]
                let result = self.doc.find(page, &search.query, search.options);
                #[cfg(feature = "pro")]
                let result: Result<PageMatches, PdfError> = if search.image.is_some() {
                    self.ocr.select(search.options.tier);
                    let Some(result) = self.ocr.read(&self.doc, page) else {
                        return Step::Wait(idle.min(recognition::POLL));
                    };
                    let native = search.image.take().unwrap();
                    if let Err(error) = &result {
                        if matches!(
                            error.key(),
                            "pro.ocr.missing" | "pro.ocr.invalid" | "pdf.no_copy"
                        ) {
                            search.options.ocr = false;
                        }
                        if !search.reported_error {
                            search.reported_error = true;
                            search.next = (page + 1) % count;
                            search.remaining -= 1;
                            search.no_text = false;
                            if !native.groups.is_empty() {
                                // The previous batch is flushed before starting OCR.
                                let _ = search.batch.push(page, native, now);
                            }
                            return reply(Event::OcrError {
                                token,
                                error: error.clone(),
                            });
                        }
                    }
                    Ok(match result {
                        Ok(scan) => recognition::mixed::combine(
                            native,
                            crate::ocr::search::find(scan.extra(), &search.query, search.options),
                        ),
                        Err(_) => native,
                    })
                } else {
                    let result = self.doc.find(page, &search.query, search.options);
                    if search.options.ocr
                        && result
                            .as_ref()
                            .is_ok_and(|m| !m.has_text || self.doc.has_scan(page))
                    {
                        search.image = result.ok();
                        if self.ocr.cached(page) {
                            return Step::Continue;
                        }
                        return reply(Event::OcrProgress {
                            token,
                            processed: count - search.remaining + 1,
                            total: count,
                        });
                    }
                    result
                };
                search.next = (page + 1) % count;
                search.remaining -= 1;
                self.searched_last = true;
                let Ok(matches) = result else {
                    // A failed extraction is not evidence of an image-only document.
                    search.no_text = false;
                    return Step::Continue;
                };
                search.no_text &= !matches.has_text;
                if !matches.groups.is_empty()
                    && let Some(pages) = search.batch.push(page, matches, Instant::now())
                {
                    return reply(Event::Found { token, pages });
                }
                return Step::Continue;
            }
        }
        #[cfg(feature = "pro")]
        let yield_to_sizes = self.searched_last && self.size_scan.next < count;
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
        #[cfg(feature = "pro")]
        if self.retrieval.active() && self.search.is_none() && !yield_to_sizes {
            // Alternate with the page-size scan. In particular, waiting for
            // OCR must not delay layout corrections in a mixed-size PDF.
            let step = self.retrieval.step(&self.doc, &mut self.ocr, epoch);
            if self.size_scan.next == count || !matches!(step, Step::Wait(_)) {
                self.searched_last = true;
                return step;
            }
        }
        if self.size_scan.next < count {
            if let Some(changes) = self.size_scan.step(count, |page| self.doc.size(page).ok()) {
                return reply(Event::Sizes(changes));
            }
            return Step::Continue;
        }
        #[cfg(windows)]
        if tile_timeout.is_none()
            && self.printing.is_none()
            && !self.identify
            && let Some(trim) = &mut self.trim
            && trim.ready(now)
        {
            let unchanged = || self.watch.revision() == Some(trim.revision);
            let released = unchanged() && self.doc.release_cache(unchanged);
            // Don't retry encrypted, changed, inaccessible or slow documents.
            if !released || now.elapsed() > CacheTrim::MAX_OPEN {
                self.trim = None;
            }
            if released {
                crate::release_idle_heap();
            }
        }
        Step::Wait(idle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::SelectionAction;
    use std::path::Path;

    #[cfg(windows)]
    #[test]
    fn document_cache_requires_quiet_and_new_work_between_trims() {
        let start = Instant::now();
        let mut trim = CacheTrim {
            revision: [1; 32],
            due: None,
            earliest: start,
        };
        trim.activity(start, false);
        assert!(!trim.ready(start + CacheTrim::QUIET));
        let next = start + CacheTrim::QUIET;
        trim.activity(next, true);
        let busy = next + Duration::from_secs(1);
        trim.activity(busy, false);
        assert!(!trim.ready(next + CacheTrim::QUIET));
        let first = busy + CacheTrim::QUIET;
        assert!(trim.ready(first));
        trim.activity(first, true);
        assert!(!trim.ready(first + CacheTrim::QUIET));
        assert!(trim.ready(first + CacheTrim::INTERVAL));
        assert!(!trim.ready(first + 2 * CacheTrim::INTERVAL));
    }

    fn page_matches(n: usize) -> PageMatches {
        PageMatches {
            has_text: true,
            rects: vec![(0.1, 0.2, 0.1, 0.02); n],
            groups: (0..n).map(|i| (i as i32, i + 1)).collect(),
        }
    }

    #[test]
    fn search_batch_sends_first_hit_then_flushes_by_time_or_end_even_on_empty_pages() {
        let now = Instant::now();
        let mut batch = SearchBatch::default();
        assert!(!batch.ready(now, true));
        assert!(batch.push(8, page_matches(1), now).is_none());
        assert!(batch.ready(now, false));
        assert_eq!(batch.take(now)[0].0, 8);

        assert!(batch.push(9, page_matches(2), now).is_none());
        assert!(batch.push(0, page_matches(3), now).is_none());
        assert!(!batch.ready(now, false));
        let later = now + SearchBatch::INTERVAL;
        assert!(batch.ready(later, false));
        let pages = batch.take(later);
        assert_eq!((pages[0].0, pages[1].0), (9, 0));
        assert_eq!(batch.rects, 0);

        assert!(batch.push(1, page_matches(1), later).is_none());
        assert!(!batch.ready(later, false));
        assert!(batch.ready(later, true));
        assert_eq!(batch.take(later).len(), 1);
        assert!(!batch.ready(later, true));
    }

    #[test]
    fn search_batch_bounds_dense_replies_without_splitting_pages() {
        let now = Instant::now();
        let mut batch = SearchBatch {
            sent: Some(now),
            ..Default::default()
        };
        for page in 0..SearchBatch::PAGES {
            assert!(!batch.ready(now, false));
            assert!(batch.push(page, page_matches(1), now).is_none());
        }
        assert!(batch.ready(now, false));
        assert_eq!(batch.take(now).len(), SearchBatch::PAGES);
        let limit = SearchBatch::RECTS;
        assert!(batch.push(18, page_matches(limit), now).is_none());
        assert!(batch.ready(now, false));
        assert_eq!(batch.take(now)[0].1.groups.len(), limit);

        assert!(batch.push(19, page_matches(1), now).is_none());
        let earlier = batch.push(20, page_matches(limit + 1), now).unwrap();
        assert_eq!((earlier.len(), earlier[0].0), (1, 19));
        assert!(batch.ready(now, false));
        let dense = batch.take(now);
        assert_eq!((dense.len(), dense[0].0), (1, 20));
        assert_eq!(dense[0].1.groups.len(), limit + 1);
    }

    #[test]
    fn unprepared_commit_reports_the_new_epoch_and_drops_document_commands() {
        let (tx, rx) = start(|| {});
        let receive = || rx.recv_timeout(Duration::from_secs(3)).unwrap();
        tx.send(Request::CommitTab {
            ticket: 1,
            epoch: 35,
        })
        .unwrap();
        assert!(matches!(
            receive(),
            Reply {
                epoch: 35,
                event: Event::RendererLost
            }
        ));
        tx.send(Request::Properties { token: 1, page: 0 }).unwrap();
        tx.send(Request::PrepareTab {
            ticket: 2,
            page: 0,
            path: "missing.pdf".into(),
            preview_rotation: Some(0),
            restore_tool: false,
        })
        .unwrap();
        assert!(matches!(
            receive(),
            Reply {
                epoch: 35,
                event: Event::TabPrepared {
                    ticket: 2,
                    count: 0,
                    revision: None,
                    fingerprint: None,
                    ..
                }
            }
        ));
    }

    #[test]
    #[ignore = "Requires PDFium and the generated sample"]
    fn tab_preparation_preserves_the_active_pdf_until_a_matching_commit() {
        let _exclusive = crate::pdfium::ENGINE_TEST.lock().unwrap();
        let a = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/samples/reading.pdf");
        let dir = tempfile::tempdir().unwrap();
        let b = dir.path().join("second.pdf");
        std::fs::write(&b, concat!(
            "%PDF-1.4\n",
            "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
            "2 0 obj\n<< /Type /Pages /Count 1 /Kids [3 0 R] >>\nendobj\n",
            "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] /Resources <<>> >>\nendobj\n",
            "xref\n0 4\n0000000000 65535 f \n0000000009 00000 n \n",
            "0000000058 00000 n \n0000000115 00000 n \n",
            "trailer\n<< /Size 4 /Root 1 0 R >>\nstartxref\n202\n%%EOF\n",
        )).unwrap();
        let watch = Watch::new(b.clone());
        let expected = source::Fingerprint::start(&watch)
            .unwrap()
            .result()
            .unwrap();
        // Gate the worker between replies, so there are no timing assumptions
        // about when the old outline or the new page-size scan will finish.
        let (advance, gate) = mpsc::channel();
        let (tx, rx) = start(move || {
            let _ = gate.recv();
        });
        let send = |request| tx.send(request).unwrap();
        let next = |epoch| {
            let reply = rx.recv_timeout(Duration::from_secs(6)).unwrap();
            assert_eq!(reply.epoch, epoch);
            reply.event
        };
        let prepare = |ticket, path: &Path, preview_rotation| {
            send(Request::PrepareTab {
                ticket,
                path: path.to_owned(),
                page: 2,
                preview_rotation,
                restore_tool: true,
            })
        };
        let resume = |epoch| {
            advance.send(()).unwrap();
            next(epoch)
        };
        send(Request::Open {
            epoch: 1,
            path: a.clone(),
            password: None,
            page: 0,
            recent: false,
        });
        assert!(matches!(next(1), Event::Ready { count: 5, .. }));
        prepare(1, &dir.path().join("missing.pdf"), Some(0));
        assert!(matches!(
            resume(1),
            Event::TabPrepared {
                ticket: 1,
                revision: None,
                preview: None,
                ..
            }
        ));
        prepare(2, &b, Some(1));
        assert!(matches!(resume(1), Event::TabPrepared {
            ticket: 2, page: 0, count: 1, size, revision, fingerprint: Some(id),
            preview: Some((tile, pixels)),
        } if size == (200., 300.) && revision == watch.revision() && id == expected
            && tile.page == 0 && tile.rotation == 1 && tile.thumb
            && tile.full == (600, 400) && pixels.len() == 600 * 400 * 4));
        send(Request::Properties { token: 1, page: 0 });
        assert!(matches!(resume(1), Event::Properties { data, .. } if data.count == 5));
        prepare(3, &b, None);
        assert!(matches!(
            resume(1),
            Event::TabPrepared {
                ticket: 3,
                count: 1,
                preview: None,
                ..
            }
        ));
        send(Request::DiscardTab { ticket: 2 });
        send(Request::CommitTab {
            ticket: 3,
            epoch: 2,
        });
        send(Request::Properties { token: 2, page: 0 });
        assert!(matches!(resume(2), Event::Properties { data, .. } if data.count == 1));
        prepare(4, &a, Some(0));
        assert!(matches!(
            resume(2),
            Event::TabPrepared {
                ticket: 4,
                count: 5,
                page: 2,
                preview: Some((tile, pixels)),
                ..
            } if tile.page == 2 && pixels.iter().any(|&channel| channel < 128)
        ));
        send(Request::DiscardTab { ticket: 4 });
        send(Request::CommitTab {
            ticket: 4,
            epoch: 3,
        });
        send(Request::Properties { token: 3, page: 0 });
        send(Request::Ping);
        assert!(matches!(resume(3), Event::RendererLost));
        assert!(matches!(resume(0), Event::Pong));
        drop(tx);
        drop(advance);
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(3)),
            Err(RecvTimeoutError::Disconnected)
        ));
    }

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
                options: Default::default(),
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
        tx.send(Request::PrepareTab {
            ticket: 8,
            path: path.clone(),
            page: 1,
            preview_rotation: None,
            restore_tool: false,
        })
        .unwrap();
        let refreshed = receive(1);
        assert!(matches!(refreshed, Event::Refreshed { count: 5, .. }));
        assert!(matches!(
            refreshed,
            Event::Refreshed { revision: Some(id), .. }
                if Watch::new(path.clone()).revision() == Some(id)
        ));
        assert!(matches!(
            receive(1),
            Event::TabPrepared {
                ticket: 8,
                revision: None,
                ..
            }
        ));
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
                revision,
            } => {
                assert_eq!((count, page, size), (5, 2, (612., 792.)));
                assert_eq!(recent.as_ref(), Some(&path));
                assert!(revision.is_some());
            }
            Event::Failed(error) => panic!("{error:?}"),
            _ => panic!("expected the requested page's size first"),
        }

        let visible = Tile {
            rotation: 0,
            page: 2,
            full: (612, 792),
            region: (0, 0, 612, 792),
            thumb: false,
        };
        let thumb = Tile {
            rotation: 0,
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
        assert_eq!(outline[0], (Some(0), "从等高线读懂山谷".into(), 0));
        send(Request::Properties { token: 7, page: 2 });
        let Event::Properties { token: 7, data } = next(1) else {
            panic!("missing document properties")
        };
        assert_eq!(data.bytes, path.metadata().unwrap().len());
        assert_eq!(data.title, "自然地理读本 · 山地与水系");
        assert_eq!(data.author, "PDF Reader");
        assert_eq!((data.page, data.count), (2, 5));
        assert_eq!(data.size, Some((612., 792.)));
        assert!(data.version.is_some());
        assert!(data.created.starts_with("D:"));
        let find = |token, query: &str| {
            send(Request::Find {
                query: query.into(),
                options: Default::default(),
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
            Event::Found { token: 10, pages } if pages.len() == 1 && pages[0].0 == 2
        ));
        // Replacing a query after the first hit must interrupt the old scan.
        find(11, "等高线");
        let mut title = None;
        let mut found = Vec::new();
        loop {
            match next(1) {
                Event::Found { token: 11, pages } => {
                    assert!(!pages.is_empty());
                    if found.is_empty() {
                        assert_eq!(pages.len(), 1);
                    }
                    found.extend(pages);
                }
                Event::SearchDone(11) => break,
                _ => panic!("unexpected search reply"),
            }
        }
        assert_eq!(found.len(), 3);
        for ((page, matches), (expected, n)) in found.into_iter().zip([(2, 2), (3, 1), (0, 3)]) {
            assert_eq!(matches.groups.len(), n);
            assert_eq!((page, matches.rects.len()), (expected, n));
            for &(x, y, w, h) in &matches.rects {
                assert!(x >= 0. && y >= 0. && w > 0. && h > 0. && x + w <= 1. && y + h <= 1.);
            }
            if page == 0 {
                title = Some(matches.rects[0]);
            }
        }
        let (x, y, w, h) = title.unwrap();
        // Before an ordinary render, prepare only the last requested page.
        // Use the search result to find character indices, including the
        // generated line breaks before this title, then copy that exact range.
        let queued = render(visible, false);
        send(Request::SelectionBoxes { page: 4 });
        send(Request::SelectionBoxes { page: 0 });
        let Event::SelectionBoxes {
            page: 0, result, ..
        } = next(1)
        else {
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
            (23, SelectionAction::SmartCopy, end, "等高线"),
        ] {
            send(Request::ReadRange(ReadRange {
                token,
                action,
                page: 0,
                last_page: 0,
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
        #[cfg(feature = "pro")]
        {
            use crate::protocol::{ParallelResult, ParallelTarget};
            let lookup = |ticket, target| {
                send(Request::ParallelLookup {
                    ticket,
                    page: 0,
                    target: Some(target),
                })
            };
            lookup(5, ParallelTarget::Selection { start, end: start });
            assert!(matches!(next(1), Event::ParallelLookup {
                ticket: 5, page: 0, result: ParallelResult::Text(text)
            } if text == "等"));
            lookup(6, ParallelTarget::Phrase("等高线".into()));
            assert!(matches!(next(1), Event::ParallelLookup {
                ticket: 6, page: 0, result: ParallelResult::Hits(hits)
            } if hits.rects.contains(&(x, y, w, h))));
        }
        send(Request::ReadRange(ReadRange {
            token: 22,
            action: SelectionAction::Copy,
            page: 0,
            start,
            last_page: 4,
            end: 0,
        }));
        let Event::RangeText { result, .. } = next(1) else {
            panic!("missing cross-page text")
        };
        let content = result.unwrap();
        assert!(content.starts_with("等高线"));
        let second = content.find("RIDGES AND SADDLES").unwrap();
        let third = content.find("FOLLOW THE STREAM").unwrap();
        let fourth = content.find("ELEVATION PROFILE").unwrap();
        assert!(second < third && third < fourth);
        send(Request::ReadRange(ReadRange {
            token: 24,
            action: SelectionAction::SmartCopy,
            page: 0,
            start,
            last_page: 4,
            end: 0,
        }));
        let Event::RangeText {
            token: 24,
            action: SelectionAction::SmartCopy,
            result,
        } = next(1)
        else {
            panic!("missing smart copy reply")
        };
        assert_eq!(result.unwrap(), crate::smart_copy::clean(&content));
        #[cfg(feature = "pro")]
        {
            use crate::protocol::ProTextRange;
            // A submitted selection and a page request are independent of
            // each other and of the next pointer gesture.
            for (id, page, start, last_page, end) in [
                (31, 0, start, 4, Some(0)),
                (32, 2, 0, 2, None),
                (33, 0, start, 0, Some(end)),
                (34, 4, 0, 4, None),
            ] {
                send(Request::ProText(ProTextRange {
                    id,
                    ocr: crate::protocol::OcrMode::Off,
                    tier: Default::default(),
                    page,
                    start,
                    last_page,
                    end,
                }));
            }
            send(Request::CancelSelection);
            let mut replies = std::collections::HashMap::new();
            for _ in 0..4 {
                let Event::ProText { id, page, result } = next(1) else {
                    panic!("missing context reply")
                };
                replies.insert(id, (page, result.unwrap()));
            }
            assert_eq!(replies[&31], (0, content));
            let (page, text) = &replies[&32];
            assert_eq!(*page, 2);
            assert!(text.contains("FOLLOW THE STREAM") && !text.contains("RIDGES AND SADDLES"));
            assert_eq!(replies[&33], (0, "等高线".into()));
            assert_eq!(replies[&34], (4, String::new()));
        }
        send(Request::Part {
            token: 22,
            page: 2,
            part: Part::Full,
        });
        let Event::Part { result, .. } = next(1) else {
            panic!("missing interior highlights")
        };
        assert!(!result.unwrap().1.is_empty());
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
            rotation: 0,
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
