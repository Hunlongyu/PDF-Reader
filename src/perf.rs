//! Optional timings for visible PDF tiles submitted to the Direct2D canvas.
//! These measure application drawing, not GPU completion or presentation.
use std::{
    fs::File,
    io::Write,
    sync::{Mutex, OnceLock},
    time::Instant,
};

static LOG: OnceLock<Mutex<Trace<File>>> = OnceLock::new();

/// Only a benchmark with its own newly created trace may opt out of the
/// normal single-instance handoff. Ordinary launches still reuse the window.
pub fn isolated() -> bool {
    LOG.get().is_some() && std::env::var("LEAF_BENCH_ISOLATED").as_deref() == Ok("1")
}

#[cfg(feature = "bench-stages")]
pub fn snapshot(tabs: usize, state: &crate::protocol::State) {
    if let Some(log) = LOG.get()
        && let Ok(mut trace) = log.lock()
    {
        let row = serde_json::json!({
            "event": "state", "action": "verify", "tabs": tabs,
            "active": state.active, "count": state.count, "page": state.page,
            "matches": state.search,
            "panel": state.panel_width, "identifying": state.identifying,
        });
        let _ = writeln!(trace.out, "{row}");
    }
}

/// Record coverage of the first draw, including a preview that is waiting for
/// fresh tiles. The regular first_tile/complete timings count exact hits only.
#[cfg(feature = "bench-stages")]
pub fn first_frame(epoch: u64, visible: usize, exact: usize, covered: bool) {
    if let Some(log) = LOG.get()
        && let Ok(mut trace) = log.lock()
        && let Some(action) = trace.pending.as_ref()
        && action.epoch == epoch
        && action.first
        && action.name == "switch"
        && trace.first_frame != Some(epoch)
    {
        let row = serde_json::json!({
            "event": "switch_frame", "seq": trace.seq, "epoch": epoch,
            "elapsed_ms": action.start.elapsed().as_micros() as f64 / 1000.,
            "visible": visible, "exact": exact, "covered": covered && visible > 0,
        });
        trace.first_frame = Some(epoch);
        let _ = writeln!(trace.out, "{row}");
    }
}

pub fn init() {
    let main = Instant::now();
    // Never truncate or append to an existing file, even if misconfigured.
    if let Some(path) = std::env::var_os("LEAF_PERF_LOG")
        && let Ok(file) = File::create_new(path)
    {
        let _ = LOG.set(Mutex::new(Trace::new(main, file)));
    }
}

/// The latest interaction supersedes any unfinished one, including zoom bursts.
pub fn start(epoch: u64, action: &'static str) {
    if let Some(log) = LOG.get()
        && let Ok(mut trace) = log.lock()
    {
        trace.start(epoch, action, Instant::now());
    }
}

/// Only count exact visible tiles drawn in this pass. Previews, placeholders,
/// offscreen prefetches and thumbnails are excluded by the caller.
pub fn drawn(epoch: u64, page: usize, zoom: f32, drawn: usize, visible: usize) {
    if let Some(log) = LOG.get()
        && let Ok(mut trace) = log.lock()
        && trace.pending.is_some()
    {
        trace.observe(epoch, page, zoom, drawn, visible, Instant::now());
    }
}

struct Action {
    epoch: u64,
    name: &'static str,
    start: Instant,
    first: bool,
}

struct Trace<W> {
    #[cfg(feature = "bench-stages")]
    first_frame: Option<u64>,
    main: Instant,
    out: W,
    seq: u64,
    pending: Option<Action>,
}

impl<W: Write> Trace<W> {
    fn new(main: Instant, out: W) -> Self {
        Self {
            #[cfg(feature = "bench-stages")]
            first_frame: None,
            main,
            out,
            seq: 0,
            pending: None,
        }
    }

    fn start(&mut self, epoch: u64, name: &'static str, start: Instant) {
        self.seq += 1;
        self.pending = Some(Action {
            epoch,
            name,
            start,
            first: true,
        });
    }

    fn observe(
        &mut self,
        epoch: u64,
        page: usize,
        zoom: f32,
        drawn: usize,
        visible: usize,
        now: Instant,
    ) {
        let Some(action) = &mut self.pending else {
            return;
        };
        if action.epoch != epoch || drawn == 0 || drawn > visible {
            return;
        }
        let complete = drawn == visible;
        if !action.first && !complete {
            return;
        }
        // One timestamp and one write if the first frame is already complete.
        let mut lines = Vec::with_capacity(384);
        for (event, report) in [("first_tile", action.first), ("complete", complete)] {
            if report {
                let record = serde_json::json!({
                    "event": event, "seq": self.seq, "epoch": epoch, "action": action.name,
                    "page": page + 1, "zoom": zoom, "drawn": drawn, "visible": visible,
                    "main_ms": now.duration_since(self.main).as_micros() as f64 / 1000.,
                    "elapsed_ms": now.duration_since(action.start).as_micros() as f64 / 1000.,
                });
                if serde_json::to_writer(&mut lines, &record).is_err() {
                    return;
                }
                lines.push(b'\n');
            }
        }
        action.first = false;
        if self.out.write_all(&lines).is_err() || complete {
            self.pending = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn only_visible_pixels_of_the_latest_action_complete_a_frame() {
        let main = Instant::now();
        let at = |ms| main + Duration::from_millis(ms);
        let mut log = Trace::new(main, Vec::new());
        log.start(1, "open", at(20));
        log.observe(1, 0, 100., 0, 0, at(21));
        log.observe(1, 0, 100., 0, 2, at(22));
        log.observe(1, 0, 100., 1, 2, at(25));
        log.observe(1, 0, 100., 1, 2, at(26));
        log.observe(1, 0, 100., 2, 2, at(30));
        log.observe(1, 0, 100., 2, 2, at(31));
        log.start(2, "open", at(40));
        log.start(2, "zoom", at(50));
        log.observe(1, 0, 100., 1, 1, at(55));
        log.observe(2, 131, 120., 1, 1, at(60));
        let events: Vec<serde_json::Value> = serde_json::Deserializer::from_slice(&log.out)
            .into_iter()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(events.len(), 4);
        assert_eq!(events[0]["event"], "first_tile");
        assert_eq!(events[0]["main_ms"], 25.0);
        assert_eq!(events[1]["event"], "complete");
        assert_eq!(events[1]["elapsed_ms"], 10.0);
        for event in &events[2..] {
            assert_eq!(event["seq"], 3);
            assert_eq!(event["page"], 132);
            assert_eq!(event["action"], "zoom");
            assert_eq!(event["elapsed_ms"], 10.0);
        }
    }
}
