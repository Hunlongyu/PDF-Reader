//! One on-demand child hosts PDFium for the active document. Its only IPC
//! endpoints are inherited anonymous pipes. Paths and passwords stay off the
//! command line. Pixel data never goes through JSON or a temporary file.
use crate::protocol::{Event, ImageHit, MAX_PAGES, Reply, Request, Tile};
use std::{
    collections::HashMap,
    io::{self, Read, Write},
    process::{ChildStdin, Command, ExitCode, Stdio},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

#[cfg(feature = "pro")]
pub(crate) mod ocr;

const MODE: &str = "--pdf-reader-renderer";
const MAX_HEADER: usize = 16 << 20;
const MAX_BYTES: usize = 64 << 20;
const HEARTBEAT: Duration = Duration::from_secs(5);
const TIMEOUT: Duration = Duration::from_secs(30);
type Flag = Arc<AtomicBool>;
type Commands = (u64, Option<Request>);

pub fn is_child() -> bool {
    std::env::args_os().skip(1).eq([MODE])
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn write_header(out: &mut impl Write, value: &impl serde::Serialize) -> io::Result<()> {
    let json = serde_json::to_vec(value)?;
    if json.len() > MAX_HEADER {
        return Err(invalid());
    }
    out.write_all(&(json.len() as u32).to_le_bytes())?;
    out.write_all(&json)
}

fn read_header<T: serde::de::DeserializeOwned>(input: &mut impl Read) -> io::Result<T> {
    let mut prefix = [0; 4];
    input.read_exact(&mut prefix)?;
    let n = u32::from_le_bytes(prefix) as usize;
    if !(1..=MAX_HEADER).contains(&n) {
        return Err(invalid());
    }
    let mut json = vec![0; n];
    input.read_exact(&mut json)?;
    Ok(serde_json::from_slice(&json)?)
}

fn bitmap(event: &mut Event) -> io::Result<Option<(&mut Vec<u8>, usize)>> {
    let (pixels, w, h) = match event {
        Event::TabPrepared {
            count,
            page,
            size,
            revision,
            preview: Some((tile, pixels)),
            ..
        } => {
            // Validate before allocating the body. The preview is a full
            // page bounded by the same geometry rule as the PDF worker.
            if revision.is_none()
                || *count > MAX_PAGES
                || *page >= *count
                || Tile::tab_preview(*page, *size, tile.rotation) != Some(*tile)
            {
                return Err(invalid());
            }
            (pixels, tile.full.0, tile.full.1)
        }
        Event::Image {
            tile,
            pixels: Ok(p),
            ..
        } => (p, tile.region.2, tile.region.3),
        Event::ImageAt {
            result:
                Ok(ImageHit::Bitmap {
                    width,
                    height,
                    pixels,
                }),
            ..
        } => (pixels, *width, *height),
        _ => return Ok(None),
    };
    let size = (w as usize)
        .checked_mul(h as usize)
        .and_then(|n| n.checked_mul(4))
        .filter(|n| (1..=MAX_BYTES).contains(n))
        .ok_or_else(invalid)?;
    Ok(Some((pixels, size)))
}

fn write_reply(out: &mut impl Write, id: u64, mut reply: Reply) -> io::Result<()> {
    let mut raw = Vec::new();
    if let Some((pixels, size)) = bitmap(&mut reply.event)? {
        if size != pixels.len() {
            return Err(invalid());
        }
        raw = std::mem::take(pixels);
    }
    write_header(out, &(id, reply))?;
    out.write_all(&raw)?;
    out.flush()
}

fn read_reply(input: &mut impl Read) -> io::Result<(u64, Reply)> {
    let (id, mut reply): (u64, Reply) = read_header(input)?;
    if let Some((pixels, size)) = bitmap(&mut reply.event)? {
        if !pixels.is_empty() {
            return Err(invalid());
        }
        pixels.resize(size, 0);
        input.read_exact(pixels)?;
    }
    Ok((id, reply))
}

// Conversion between serial numbers and process-local cancellation flags.
// A newer request for the same tile may already be in flight.
type ChildFlags = Mutex<HashMap<u64, Weak<AtomicBool>>>;

fn dispatch(flags: &ChildFlags, tx: &Sender<Request>, (id, request): Commands) -> io::Result<()> {
    let Some(request) = request else {
        if let Some(flag) = flags.lock().unwrap().remove(&id).and_then(|v| v.upgrade()) {
            flag.store(true, Ordering::Relaxed);
        }
        return Ok(());
    };
    if let Request::Render { cancel, .. } = &request {
        let mut map = flags.lock().unwrap();
        map.retain(|_, v| v.strong_count() > 0);
        map.insert(id, Arc::downgrade(cancel));
    }
    tx.send(request).map_err(|_| invalid())
}

pub fn serve() -> ExitCode {
    let (tx, rx) = crate::worker::start(|| {});
    let flags = Arc::new(ChildFlags::default());
    let shared = flags.clone();
    let closing = Arc::new(AtomicBool::new(false));
    let stopping = closing.clone();
    thread::spawn(move || {
        let mut out = io::stdout().lock();
        for reply in rx {
            let id = if let Event::Image { cancel, .. } = &reply.event {
                let mut map = shared.lock().unwrap();
                let Some(id) = map
                    .iter()
                    .find_map(|(&id, v)| (v.as_ptr() == Arc::as_ptr(cancel)).then_some(id))
                else {
                    continue;
                };
                map.remove(&id);
                id
            } else {
                0
            };
            if write_reply(&mut out, id, reply).is_err() {
                break;
            }
        }
        // A worker panic or a broken pipe must not leave an idle child behind.
        if !stopping.load(Ordering::Acquire) {
            std::process::exit(1);
        }
    });
    let mut input = io::stdin().lock();
    while let Ok(command) = read_header(&mut input) {
        if dispatch(&flags, &tx, command).is_err() {
            return ExitCode::FAILURE;
        }
    }
    // Signal normal EOF before dropping the final request sender. Otherwise
    // the writer could mistake clean shutdown for a crashed worker.
    closing.store(true, Ordering::Release);
    ExitCode::SUCCESS
}

struct PendingTab {
    epoch: u64,
    ticket: u64,
    page: usize,
    rotation: Option<u8>,
}

struct Status {
    waiting: HashMap<u64, (Tile, Flag)>,
    // A preview travels with the tab reply, not with a Render serial number.
    preparing: Option<PendingTab>,
    // None while blocked by the bounded UI queue (e.g. a minimized window).
    last_response: Option<Instant>,
    broken: bool,
}

impl Status {
    fn stalled(&self, now: Instant) -> bool {
        self.broken
            || self
                .last_response
                .is_some_and(|t| now.duration_since(t) >= TIMEOUT)
    }

    fn accept(&mut self, id: u64, reply: &mut Reply) -> io::Result<bool> {
        self.last_response = Some(Instant::now());
        match &mut reply.event {
            Event::Pong => Ok(false),
            Event::TabPrepared {
                ticket,
                page,
                count,
                preview,
                revision,
                ..
            } => {
                let Some(request) = self.preparing.take_if(|p| p.ticket == *ticket) else {
                    return Ok(false);
                };
                if id != 0
                    || reply.epoch != request.epoch
                    || *count > MAX_PAGES
                    || (*count == 0) != revision.is_none()
                    || *page != request.page.min(count.saturating_sub(1))
                    || preview
                        .as_ref()
                        .is_some_and(|(t, _)| Some(t.rotation) != request.rotation)
                {
                    return Err(invalid());
                }
                Ok(true)
            }
            Event::Image { tile, cancel, .. } => {
                let Some((requested, flag)) = self.waiting.remove(&id) else {
                    return Ok(false);
                };
                if *tile != requested {
                    return Err(invalid());
                }
                *cancel = flag;
                Ok(!cancel.load(Ordering::Relaxed))
            }
            _ => Ok(true),
        }
    }
}

fn relay(
    mut input: impl Read,
    status: &Mutex<Status>,
    replies: &SyncSender<Reply>,
    redraw: &impl Fn(),
) -> io::Result<()> {
    loop {
        let (id, mut reply) = read_reply(&mut input)?;
        {
            let mut state = status.lock().unwrap();
            if !state.accept(id, &mut reply)? {
                continue;
            }
            state.last_response = None;
        }
        replies.send(reply).map_err(|_| invalid())?;
        redraw();
        status.lock().unwrap().last_response = Some(Instant::now());
    }
}

fn pump(
    mut out: ChildStdin,
    requests: &Receiver<Request>,
    mut command: Request,
    status: &Mutex<Status>,
    epoch: &mut u64,
) -> io::Result<()> {
    let mut id = 0u64;
    let mut ping = Instant::now();
    loop {
        match &command {
            Request::Close => return Ok(()),
            Request::Open { epoch: e, .. }
            | Request::Resume { epoch: e }
            | Request::CommitTab { epoch: e, .. } => {
                *epoch = *e;
                status.lock().unwrap().preparing = None;
            }
            Request::PrepareTab {
                ticket,
                page,
                preview_rotation,
                ..
            } => {
                status.lock().unwrap().preparing = Some(PendingTab {
                    epoch: *epoch,
                    ticket: *ticket,
                    page: *page,
                    rotation: *preview_rotation,
                });
            }
            Request::DiscardTab { ticket } => {
                let _ = status
                    .lock()
                    .unwrap()
                    .preparing
                    .take_if(|p| p.ticket == *ticket);
            }
            Request::Render { cancel, tile, .. } => {
                id += 1;
                status
                    .lock()
                    .unwrap()
                    .waiting
                    .insert(id, (*tile, cancel.clone()));
            }
            _ => {}
        }
        write_header(&mut out, &(id, Some(command)))?;
        loop {
            let now = Instant::now();
            let delay = {
                let mut state = status.lock().unwrap();
                if state.stalled(now) {
                    return Err(invalid());
                }
                let mut cancelled = Vec::new();
                state.waiting.retain(|&serial, (_, flag)| {
                    if flag.load(Ordering::Relaxed) {
                        cancelled.push(serial);
                        false
                    } else {
                        true
                    }
                });
                let idle = state.waiting.is_empty();
                drop(state);
                for serial in cancelled {
                    write_header(&mut out, &(serial, None::<Request>))?;
                }
                if idle {
                    Duration::from_millis(500)
                } else {
                    Duration::from_millis(12)
                }
            };
            if now.duration_since(ping) >= HEARTBEAT {
                // Processed on the PDF thread, not by the pipe listener.
                write_header(&mut out, &(0u64, Some(Request::Ping)))?;
                ping = now;
            }
            match requests.recv_timeout(delay) {
                Ok(next) => {
                    command = next;
                    break;
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
        }
    }
}

fn child_command(mode: &str) -> io::Result<Command> {
    let mut command = Command::new(std::env::current_exe()?);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    command
        .arg(mode)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    Ok(command)
}

fn session(
    first: Request,
    epoch: &mut u64,
    requests: &Receiver<Request>,
    replies: &SyncSender<Reply>,
    redraw: &(impl Fn() + Sync),
) -> io::Result<()> {
    let mut command = child_command(MODE)?;
    // A pending profile change must not affect a renderer restarted before
    // the main application exits. Use its active directory for this session.
    #[cfg(feature = "pro")]
    command.env(
        crate::ocr::MODEL_DIR,
        crate::shell::ocr_dir().unwrap_or_default(),
    );
    let mut child = command.spawn()?;
    let input = child.stdout.take().unwrap();
    let output = child.stdin.take().unwrap();
    let status = Mutex::new(Status {
        waiting: HashMap::new(),
        preparing: None,
        last_response: Some(Instant::now()),
        broken: false,
    });
    thread::scope(|scope| {
        scope.spawn(|| {
            let _ = relay(input, &status, replies, redraw);
            status.lock().unwrap().broken = true;
        });
        // Never run the watchdog on the pipe writer. A suspended child can
        // fill the pipe and block even the write of the next heartbeat.
        let (done, stop) = mpsc::channel::<()>();
        let status_ref = &status;
        scope.spawn(move || {
            while let Err(RecvTimeoutError::Timeout) = stop.recv_timeout(Duration::from_secs(1)) {
                if status_ref.lock().unwrap().stalled(Instant::now()) {
                    break;
                }
            }
            let _ = child.kill();
            let _ = child.wait();
        });
        let result = pump(output, requests, first, &status, epoch);
        drop(done);
        result
    })
}

pub fn start(redraw: impl Fn() + Send + 'static) -> (Sender<Request>, Receiver<Reply>) {
    let (tx, requests) = mpsc::channel();
    let (replies, rx) = mpsc::sync_channel(2);
    thread::spawn(move || {
        let callback = Mutex::new(redraw);
        let redraw = || callback.lock().unwrap()();
        while let Ok(first) = requests.recv() {
            let epoch = match first {
                Request::Open { mut epoch, .. } => {
                    if session(first, &mut epoch, &requests, &replies, &redraw).is_ok() {
                        continue;
                    }
                    epoch
                }
                // The child died after Refreshed or TabPrepared. Its failure
                // report used the old epoch, so notify the new owner too.
                Request::Resume { epoch } | Request::CommitTab { epoch, .. } => epoch,
                _ => continue,
            };
            if replies
                .send(Reply {
                    epoch,
                    event: Event::RendererLost,
                })
                .is_err()
            {
                break;
            }
            redraw();
        }
    });
    (tx, rx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{PageLink, PdfError};
    use crate::web_url::WebUrl;

    fn tile() -> Tile {
        Tile {
            page: 2,
            rotation: 1,
            full: (900, 600),
            region: (100, 10, 10, 25),
            thumb: false,
        }
    }

    fn frame() -> Reply {
        Reply {
            epoch: 7,
            event: Event::Image {
                tile: tile(),
                cancel: Flag::default(),
                pixels: Ok((0..1000).map(|i| i as u8).collect()),
                links: Some(vec![PageLink {
                    bounds: (0.1, 0.2, 0.3, 0.4),
                    url: WebUrl::document("https://example.org/a"),
                }]),
            },
        }
    }

    fn tab_reply(ticket: u64, tile: Tile, pixels: Vec<u8>) -> Reply {
        Reply {
            epoch: 8,
            event: Event::TabPrepared {
                ticket,
                count: 5,
                page: 2,
                size: (200., 300.),
                revision: Some([5; 32]),
                fingerprint: None,
                preview: Some((tile, pixels)),
            },
        }
    }

    #[test]
    fn tab_previews_use_raw_bytes_and_validate_geometry_before_allocation() {
        let tile = Tile::tab_preview(2, (200., 300.), 1).unwrap();
        let len = 600 * 400 * 4;
        let mut wire = Vec::new();
        write_reply(&mut wire, 0, tab_reply(7, tile, vec![43; len])).unwrap();
        assert!(wire.len() < len + 1024);
        let (_, reply) = read_reply(&mut &wire[..]).unwrap();
        assert!(
            matches!(reply.event, Event::TabPrepared { preview: Some((t, bytes)), .. }
            if t == tile && bytes == vec![43; len])
        );
        wire.pop();
        assert!(read_reply(&mut &wire[..]).is_err());

        for bad in [
            Tile { page: 3, ..tile },
            Tile {
                thumb: false,
                ..tile
            },
            Tile {
                rotation: 4,
                ..tile
            },
            Tile {
                full: (601, 400),
                ..tile
            },
            Tile {
                region: (0, 0, 600, 401),
                ..tile
            },
        ] {
            let mut wire = Vec::new();
            write_header(&mut wire, &(0, tab_reply(7, bad, Vec::new()))).unwrap();
            assert!(
                matches!(read_reply(&mut &wire[..]), Err(err) if err.kind() == io::ErrorKind::InvalidData)
            );
        }
    }

    #[test]
    fn only_the_requested_tab_preview_may_reach_the_viewport() {
        let tile = Tile::tab_preview(2, (200., 300.), 1).unwrap();
        let status = |page, rotation| Status {
            preparing: Some(PendingTab {
                epoch: 8,
                ticket: 7,
                page,
                rotation,
            }),
            waiting: HashMap::new(),
            last_response: None,
            broken: false,
        };
        let mut current = status(2, Some(1));
        assert!(
            !current
                .accept(0, &mut tab_reply(6, tile, Vec::new()))
                .unwrap()
        );
        let mut reply = tab_reply(7, tile, Vec::new());
        assert!(current.accept(0, &mut reply).unwrap());
        assert!(!current.accept(0, &mut reply).unwrap());
        assert!(status(2, None).accept(0, &mut reply).is_err());
        assert!(status(2, Some(3)).accept(0, &mut reply).is_err());
        assert!(status(1, Some(1)).accept(0, &mut reply).is_err());
    }

    #[test]
    fn frames_preserve_pixel_bytes_urls_errors_and_clipboard_without_text_encoding() {
        let mut pipe = Vec::new();
        write_reply(&mut pipe, 12, frame()).unwrap();
        assert!(pipe.len() < 1400);
        write_reply(
            &mut pipe,
            0,
            Reply {
                epoch: 7,
                event: Event::ImageAt {
                    token: 5,
                    result: Ok(ImageHit::Bitmap {
                        width: 1,
                        height: 1,
                        pixels: vec![255, 33, 0, 255],
                    }),
                },
            },
        )
        .unwrap();
        write_reply(
            &mut pipe,
            0,
            Reply {
                epoch: 8,
                event: Event::Failed(PdfError::new(PdfError::PASSWORD)),
            },
        )
        .unwrap();
        let mut input = &pipe[..];
        let (id, response) = read_reply(&mut input).unwrap();
        assert_eq!((id, response.epoch), (12, 7));
        let Event::Image {
            tile: actual,
            pixels: Ok(pixels),
            links: Some(links),
            ..
        } = response.event
        else {
            panic!()
        };
        assert_eq!(actual, tile());
        assert_eq!(pixels, (0..1000).map(|i| i as u8).collect::<Vec<_>>());
        assert_eq!(
            links[0].url.as_ref().unwrap().as_str(),
            "https://example.org/a"
        );
        assert!(
            matches!(read_reply(&mut input).unwrap().1.event, Event::ImageAt {
            token: 5, result: Ok(ImageHit::Bitmap { pixels, .. })
        } if pixels == [255, 33, 0, 255])
        );
        assert!(
            matches!(read_reply(&mut input).unwrap().1.event, Event::Failed(err) if err.is_password())
        );
        assert!(input.is_empty());
    }

    #[test]
    fn short_bodies_oversized_headers_and_impossible_dimensions_fail_closed() {
        let mut pipe = Vec::new();
        write_reply(&mut pipe, 1, frame()).unwrap();
        pipe.pop();
        assert!(read_reply(&mut &pipe[..]).is_err());
        assert!(read_reply(&mut &u32::MAX.to_le_bytes()[..]).is_err());
        let mut value = frame();
        if let Event::Image { tile, .. } = &mut value.event {
            tile.region = (0, 0, u32::MAX, u32::MAX);
        }
        assert!(write_reply(&mut pipe, 2, value).is_err());
    }

    #[test]
    fn cancellation_does_not_suppress_a_reissued_tile_or_accept_its_old_reply() {
        let (tx, rx) = mpsc::channel();
        let flags = ChildFlags::default();
        for id in [4, 5] {
            let mut wire = Vec::new();
            let req = Request::Render {
                tile: tile(),
                read_links: true,
                cancel: Flag::default(),
            };
            write_header(&mut wire, &(id, Some(req))).unwrap();
            dispatch(&flags, &tx, read_header(&mut &wire[..]).unwrap()).unwrap();
        }
        dispatch(&flags, &tx, (4, None)).unwrap();
        let Request::Render { cancel: a, .. } = rx.recv().unwrap() else {
            panic!()
        };
        let Request::Render { cancel: b, .. } = rx.recv().unwrap() else {
            panic!()
        };
        assert!(a.load(Ordering::Relaxed));
        assert!(!b.load(Ordering::Relaxed));
        let mut status = Status {
            waiting: [(4, (tile(), a)), (5, (tile(), b.clone()))].into(),
            preparing: None,
            last_response: None,
            broken: false,
        };
        assert!(!status.accept(4, &mut frame()).unwrap());
        let mut latest = frame();
        assert!(status.accept(5, &mut latest).unwrap());
        assert!(matches!(latest.event, Event::Image { cancel, .. } if Arc::ptr_eq(&cancel, &b)));
        assert!(!status.accept(5, &mut frame()).unwrap());
    }

    #[test]
    fn watchdog_distinguishes_a_hung_document_from_a_minimized_ui() {
        let now = Instant::now();
        let mut status = Status {
            waiting: HashMap::new(),
            preparing: None,
            last_response: Some(now),
            broken: false,
        };
        assert!(!status.stalled(now + HEARTBEAT));
        assert!(status.stalled(now + TIMEOUT));
        status.last_response = None;
        assert!(!status.stalled(now + TIMEOUT));
        status.broken = true;
        assert!(status.stalled(now));
    }

    #[test]
    fn failed_commit_crosses_the_renderer_pipe_and_covers_a_dead_child() {
        let mut pipe = Vec::new();
        write_reply(
            &mut pipe,
            0,
            Reply {
                epoch: 11,
                event: Event::RendererLost,
            },
        )
        .unwrap();
        let (_, reply) = read_reply(&mut &pipe[..]).unwrap();
        assert_eq!(reply.epoch, 11);
        assert!(matches!(reply.event, Event::RendererLost));

        let (tx, rx) = start(|| {});
        tx.send(Request::CommitTab {
            ticket: 9,
            epoch: 12,
        })
        .unwrap();
        let report = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(report.epoch, 12);
        assert!(matches!(report.event, Event::RendererLost));
    }

    #[test]
    fn losing_child_during_refresh_notifies_the_new_epoch() {
        let (tx, rx) = start(|| {});
        tx.send(Request::Resume { epoch: 7 }).unwrap();
        let report = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(report.epoch, 7);
        assert!(matches!(report.event, Event::RendererLost));
    }
}
