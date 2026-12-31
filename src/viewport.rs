//! Single native reading surface. Only the UI thread touches native drawing
//! objects. All document and text handles live on the worker thread.
mod document_panel;
mod draw;
#[cfg(feature = "pro")]
mod frames;
mod glide;
mod image_copy;
mod input;
#[cfg(target_os = "linux")]
pub(crate) mod linux;
#[cfg(target_os = "macos")]
pub(crate) mod macos;
mod marks;
mod navigation;
mod panels;
#[cfg(feature = "pro")]
mod parallel;
#[cfg(feature = "pro")]
mod passages;
#[cfg(feature = "pro")]
mod region;
mod results;
mod scroll;
mod selection;
mod switching;
mod thumbnails;
#[cfg(feature = "pro")]
mod translation;
pub(crate) mod words;
pub(crate) use input::alt_pan;
use marks::Marks;
use panels::{DEFAULT_PANEL, MAX_PANEL, MIN_PANEL, RESULT_ROW, Side};
use scroll::Bar;
use selection::Selection;
#[cfg(feature = "pro")]
pub(crate) use selection::{OCR_INDEX, TextMap};
use thumbnails::ThumbSlot;

use crate::{
    i18n::TRANSLATIONS,
    layout::{Layout, Place, Scale},
    paint::{Cache, Canvas, Dc, TextFormats, contains},
    protocol::{
        Event, Outline, PageLink, PdfError, Point, Position, ReadRange, Rect, Reply, Request,
        SelectionAction, Startup, State, Tile,
    },
    renderer,
};
#[cfg(target_os = "linux")]
use linux::{ComponentContext, Pointer, PointerKind, Wheel};
#[cfg(target_os = "macos")]
use macos::{ComponentContext, Pointer, PointerKind, Wheel};
use nsh_core::{Cursor, platform::Locale};
#[cfg(windows)]
use nsh_platform_windows::{ComponentContext, NativeComponent, Pointer, PointerKind, Wheel};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender},
    },
    time::{Duration, Instant},
};

const DEFAULT_RAIL: f32 = 202.;
const MIN_RAIL: f32 = 160.;
const MAX_RAIL: f32 = 480.;
pub(crate) const SCROLL_TRACK: f32 = 14.;
const SCROLL_INSET: f32 = 3.;
const RAIL_TRACK: f32 = 5. + 2. * SCROLL_INSET;
// Keep the eight-point resize target on the document side of the thumb.
const SPLITTER_OUTER: f32 = 8. - SCROLL_INSET;
pub(crate) const HEAD: f32 = 45.;
pub(crate) const FILTER_HEIGHT: f32 = 46.;
// The sidebar and Reading settings use the same visual order. The stored
// boolean identifies the content, not its position in the tab strip.
pub(crate) const SIDEBAR_VIEWS: [(bool, &str); 2] = [
    (true, "settings.sidebar.outline"),
    (false, "settings.sidebar.thumbnails"),
];
pub(crate) const DEFAULT_CHAPTERS: bool = SIDEBAR_VIEWS[0].0;
const ENTRY: f32 = 36.;
const MAX_MATCHES: usize = 100_000;

// Keep the user's preferred width independent of temporary window constraints.
fn rail_width(preferred: f32, viewport: f32) -> f32 {
    preferred
        .round()
        .clamp(MIN_RAIL, MAX_RAIL)
        .min((viewport.max(0.) * 0.4).floor())
}

fn splitter_hit(rail: f32, x: f32) -> bool {
    rail > 0. && (rail - SCROLL_INSET..=rail + SPLITTER_OUTER).contains(&x)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Sidebar {
    open: bool,
    chapters: bool,
}

impl Default for Sidebar {
    fn default() -> Self {
        Self {
            open: true,
            chapters: DEFAULT_CHAPTERS,
        }
    }
}

#[derive(Default)]
struct Tab {
    path: PathBuf,
    fingerprint: Option<[u8; 32]>,
    right: Option<document_panel::SavedPanel>,
    // A password prompt for a previously unlocked, reactivated tab must
    // not reorder history. Keep an explicit open pending until it succeeds.
    requested_epoch: Option<u64>,
    place: Place,
    scale: Scale,
    // Temporary view transform. Never written to the PDF or to the session.
    rotation: u8,
    recovered_at: Option<Instant>,
    sidebar: Option<Sidebar>,
    folded: Vec<usize>,
    back: Vec<Place>,
    forward: Vec<Place>,
}

enum Load {
    User,
    Restore,
    Password(String),
}

// An empty strip shows the shell's implicit Home. With documents open,
// one None can occupy a normal, draggable slot without owning a document.
#[derive(Default)]
struct Tabs {
    slots: Vec<Option<Tab>>,
    active: usize,
    closed: Vec<Tab>,
    default_zoom: Option<Scale>,
    // The opener can move while Home is visible, so remember its path.
    return_to: Option<PathBuf>,
}

impl Tabs {
    fn set_default_zoom(&mut self, mode: &str) {
        let scale = match mode {
            "width" => Scale::Width,
            "page" => Scale::Page,
            "100" => Scale::Custom(1.),
            _ => Scale::Default,
        };
        // Command-line documents start loading before NSH applies its first
        // props. Only that initial property may seed already-created tabs.
        if self.default_zoom.replace(scale).is_none() {
            for tab in self.slots.iter_mut().flatten() {
                tab.scale = scale;
            }
        }
    }

    fn new_file(&self, path: PathBuf) -> Tab {
        Tab {
            path,
            scale: self.default_zoom.unwrap_or_default(),
            ..Tab::default()
        }
    }

    fn saved_file(&self, path: PathBuf, position: Option<Position>) -> Tab {
        let mut tab = self.new_file(path);
        if let Some(p) = position {
            tab.place = p.place;
            tab.scale = p.scale;
        }
        tab
    }

    fn restore(&mut self, start: Startup) -> Vec<(PathBuf, Option<Position>)> {
        self.set_default_zoom(&start.zoom);
        self.slots = start
            .tabs
            .into_iter()
            .map(|slot| slot.map(|(path, pos)| self.saved_file(path, pos)))
            .collect();
        self.active = start.active.min(self.slots.len().saturating_sub(1));
        start.files
    }

    fn current(&self) -> Option<&Tab> {
        self.slots.get(self.active)?.as_ref()
    }

    fn current_mut(&mut self) -> Option<&mut Tab> {
        self.slots.get_mut(self.active)?.as_mut()
    }

    fn paths(&self) -> Vec<Option<PathBuf>> {
        self.slots
            .iter()
            .map(|slot| slot.as_ref().map(|t| t.path.clone()))
            .collect()
    }

    fn index(&self, path: &Path) -> Option<usize> {
        self.slots.iter().position(|slot| {
            slot.as_ref()
                .is_some_and(|t| crate::protocol::same_path(&t.path, path))
        })
    }

    fn home_index(&self) -> Option<usize> {
        self.slots.iter().position(Option::is_none)
    }

    fn home(&mut self) -> bool {
        if self.current().is_none() {
            return false;
        }
        let i = self.home_index().unwrap_or_else(|| {
            self.slots.push(None);
            self.slots.len() - 1
        });
        self.activate(i)
    }

    fn activate(&mut self, i: usize) -> bool {
        if i >= self.slots.len() || i == self.active {
            return false;
        }
        self.return_to = if self.slots[i].is_none() {
            self.current().map(|t| t.path.clone())
        } else {
            None
        };
        self.active = i;
        true
    }

    fn open(&mut self, tab: Tab) {
        self.return_to = None;
        let replace = self.slots.get(self.active).is_some_and(Option::is_none);
        if let Some(i) = self.index(&tab.path) {
            // Keep the document's existing position, zoom and navigation history.
            if replace {
                self.slots.remove(self.active);
            }
            self.active = i - usize::from(replace && self.active < i);
        } else if replace {
            self.slots[self.active] = Some(tab);
        } else {
            self.active = self.slots.len();
            self.slots.push(Some(tab));
        }
    }

    fn close(&mut self, i: usize) {
        if let Some(mut tab) = self.slots.remove(i) {
            // Closing a tab also discards the shell's tool list. Reopen
            // retains reading history, never a search or private citation.
            tab.right = None;
            self.closed.push(tab);
            if self.closed.len() > 12 {
                self.closed.remove(0);
            }
        }
        if self.slots.len() == 1 && self.slots[0].is_none() {
            self.slots.clear();
            self.return_to = None;
            self.active = 0;
        } else if i == self.active {
            self.active = self
                .return_to
                .take()
                .and_then(|p| self.index(&p))
                .unwrap_or_else(|| i.min(self.slots.len().saturating_sub(1)));
        } else if i < self.active {
            self.active -= 1;
        }
    }

    // Keep the surviving document active throughout the batch. Drop tabs in
    // reverse order so Ctrl+Shift+T reopens them in their original order.
    // Return whether the reader needs to load a different document.
    fn close_group(&mut self, target: usize, right_only: bool) -> bool {
        let count = self.slots.len();
        if target >= count {
            return false;
        }
        let changed = (!right_only || self.active > target) && self.activate(target);
        for i in (target + 1..count).rev() {
            self.close(i);
        }
        if !right_only {
            for i in (0..target).rev() {
                self.close(i);
            }
        }
        if self
            .return_to
            .as_ref()
            .is_some_and(|p| self.index(p).is_none())
        {
            self.return_to = None;
        }
        changed
    }

    /// Move a whole tab to its final index, keeping the same document active.
    fn move_to(&mut self, from: usize, to: usize) -> bool {
        if from == to || from >= self.slots.len() || to >= self.slots.len() {
            return false;
        }
        if from < to {
            self.slots[from..=to].rotate_left(1);
        } else {
            self.slots[to..=from].rotate_right(1);
        }
        self.active = crate::protocol::moved_tab_index(self.active, from, to);
        true
    }
}

impl Tab {
    fn record_jump(&mut self, from: Place) {
        self.back.push(from);
        if self.back.len() > 100 {
            self.back.remove(0);
        }
        self.forward.clear();
    }

    fn retry_allowed(&mut self, now: Instant, manual: bool) -> bool {
        if !manual
            && self
                .recovered_at
                .is_some_and(|then| now.duration_since(then) < Duration::from_secs(60))
        {
            return false;
        }
        self.recovered_at = Some(now);
        true
    }

    fn request(&mut self, epoch: u64, load: Load) -> Request {
        let (password, recent) = match load {
            Load::User => (None, true),
            Load::Restore => (None, false),
            Load::Password(password) => (Some(password), self.requested_epoch.is_some()),
        };
        if recent {
            self.requested_epoch = Some(epoch);
        }
        Request::Open {
            epoch,
            path: self.path.clone(),
            password,
            page: self.place.page,
            recent,
        }
    }
}

fn recent_open<'a>(tabs: &mut Tabs, reply: &'a Reply) -> Option<&'a Path> {
    let Event::Ready {
        recent: Some(path), ..
    } = &reply.event
    else {
        return None;
    };
    let tab = tabs
        .slots
        .iter_mut()
        .flatten()
        .find(|t| t.requested_epoch == Some(reply.epoch))?;
    tab.requested_epoch = None;
    Some(path)
}

#[derive(Default)]
struct Search {
    token: u64,
    query: String,
    options: crate::protocol::FindOptions,
    origin: usize,
    resume: Option<results::ResultsPosition>,
    hits: Vec<(usize, Rect)>,
    first_in_document: usize,
    scroll: f32,
    selected_row: Option<usize>,
    starts: Vec<i32>,
    tails: HashMap<usize, Box<[Rect]>>,
    geometry: usize,
    truncated: bool,
    loading: Option<usize>,
    lines: HashMap<usize, crate::protocol::Preview>,
    highlight_len: u32,
    marks: Marks,
    index: usize,
    preserve_position: bool,
    no_text: bool,
    #[cfg(feature = "pro")]
    ocr_progress: Option<(usize, usize)>,
    #[cfg(feature = "pro")]
    ocr_failed: bool,
    done: bool,
}
impl Search {
    // The worker starts at the current page, then wraps once to page zero.
    // Look up just the visible page without reordering the Find Next sequence.
    fn page_hits(&self, page: usize) -> std::ops::Range<usize> {
        let Some(&(start, _)) = self.hits.first() else {
            return 0..0;
        };
        let key = |p| (p < start, p);
        let from = self.hits.partition_point(|&(p, _)| key(p) < key(page));
        let count = self.hits[from..].partition_point(|&(p, _)| p == page);
        from..from + count
    }

    fn status(&self, locale: Locale) -> String {
        if self.query.is_empty() {
            return String::new();
        }
        let Some(row) = self.order().row(self.index) else {
            #[cfg(feature = "pro")]
            if !self.done
                && let Some((n, total)) = self.ocr_progress
            {
                return format!("{n}/{total}");
            }
            #[cfg(feature = "pro")]
            if self.ocr_failed && self.done {
                return TRANSLATIONS.translate(locale.as_str(), "pro.ocr.incomplete", &[]);
            }
            let key = if self.no_text {
                "find.no_text"
            } else if self.done {
                "find.none"
            } else {
                "find.searching"
            };
            return TRANSLATIONS.translate(locale.as_str(), key, &[]);
        };
        format!(
            "{} / {}{}",
            row + 1,
            self.hits.len(),
            if !self.done || self.truncated {
                "+"
            } else {
                ""
            }
        )
    }
}

#[derive(Default, Clone, Copy)]
enum Drag {
    #[default]
    None,
    Scroll(f32),
    Mark {
        token: u64,
        index: usize,
        origin: Point,
        grab: f32,
    },
    Horizontal(f32),
    Rail(f32),
    Results(f32),
    Resize {
        side: Side,
        grab: f32,
        width: f32,
    },
    Pan {
        previous: Point,
        until_alt_up: bool,
    },
    Select {
        page: usize,
        start: Point,
        origin: Point,
    },
    #[cfg(feature = "pro")]
    Region {
        page: usize,
        start: Point,
    },
}

pub struct Viewport {
    reader: RefCell<Reader>,
    fonts: RefCell<TextFormats>,
}

#[derive(Default)]
struct Identity {
    id: Option<[u8; 32]>,
    pending: bool,
    awaiting_position: bool,
    resume: Option<Position>,
}

impl Identity {
    fn accept_position(&mut self, id: [u8; 32], current: Position) -> bool {
        if self.id != Some(id) || !self.awaiting_position {
            return false;
        }
        self.awaiting_position = false;
        self.resume.take() == Some(current)
    }
}

#[derive(Default)]
struct ZoomBurst {
    last: Option<Instant>,
    wait_until: Option<Instant>,
    timer_pending: bool,
}

impl ZoomBurst {
    fn input(&mut self, now: Instant) {
        // A single click renders immediately. Coalesce only a burst, keeping
        // the viewport transform in sync with every input event.
        self.wait_until = self
            .last
            .replace(now)
            .filter(|last| now.duration_since(*last) < Duration::from_millis(85))
            .map(|_| now + Duration::from_millis(42));
    }
    fn remaining(&self, now: Instant) -> Option<Duration> {
        self.wait_until
            .and_then(|until| until.checked_duration_since(now))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Panel {
    Closed,
    Search,
    Tool,
}

struct Reader {
    cx: ComponentContext,
    worker: Option<(Sender<Request>, Receiver<Reply>)>,
    zoom_burst: ZoomBurst,
    trim_after: Option<Instant>,
    printing: bool,
    tabs: Tabs,
    switching: switching::Switching,
    epoch: u64,
    last_state: Option<State>,
    last_position: Option<Position>,
    identity: Identity,
    started: bool,
    layout: Option<Layout>,
    revision: Option<[u8; 32]>,
    outline: navigation::Tree,
    outline_hover: bool,
    outline_hint: Option<(usize, f32)>,
    panel: Panel,
    compact_side: Side,
    search: Search,
    #[cfg(feature = "pro")]
    retrieval: Option<u64>,
    #[cfg(feature = "pro")]
    translation: translation::Pending,
    #[cfg(feature = "pro")]
    parallel: Option<parallel::Watch>,
    #[cfg(feature = "pro")]
    parallel_split: bool,
    #[cfg(feature = "pro")]
    parallel_frames: frames::Frames,
    #[cfg(feature = "pro")]
    ocr_cache: bool,
    #[cfg(feature = "pro")]
    ocr_tier: crate::ocr::Tier,
    #[cfg(feature = "pro")]
    region: Option<region::Region>,
    selection: Selection,
    image_copy: image_copy::ImageCopy,
    cache: Cache,
    pending: HashMap<Tile, Arc<AtomicBool>>,
    errors: HashMap<Tile, PdfError>,
    open_error: Option<PdfError>,
    locale: Locale,
    size: Point,
    mouse: Point,
    link_hover: bool,
    hover_url: Option<crate::web_url::WebUrl>,
    web_links: bool,
    show_link_preview: bool,
    wheel_zoom: bool,
    smooth_wheel: bool,
    glide: Option<glide::Motion>,
    wheel_frame: bool,
    drag: Drag,
    dark: bool,
    alt_held: bool,
    sidebar: Sidebar,
    default_sidebar: Sidebar,
    preferred_rail: f32,
    preferred_panel: f32,
    default_panel: f32,
    rail_scroll: f32,
    rail_current: Option<usize>,
    rail_row: f32,
}

impl Viewport {
    pub fn new(cx: ComponentContext) -> Self {
        let reader = Reader {
            cx,
            worker: None,
            zoom_burst: ZoomBurst::default(),
            trim_after: None,
            printing: false,
            tabs: Tabs::default(),
            switching: switching::Switching::default(),
            epoch: 0,
            last_state: None,
            last_position: None,
            identity: Identity::default(),
            started: false,
            layout: None,
            revision: None,
            outline: navigation::Tree::default(),
            outline_hover: false,
            outline_hint: None,
            panel: Panel::Closed,
            compact_side: Side::Right,
            search: Search::default(),
            #[cfg(feature = "pro")]
            retrieval: None,
            #[cfg(feature = "pro")]
            translation: translation::Pending::default(),
            #[cfg(feature = "pro")]
            parallel: None,
            #[cfg(feature = "pro")]
            parallel_split: false,
            #[cfg(feature = "pro")]
            parallel_frames: frames::Frames::default(),
            #[cfg(feature = "pro")]
            ocr_cache: false,
            #[cfg(feature = "pro")]
            ocr_tier: Default::default(),
            #[cfg(feature = "pro")]
            region: None,
            selection: Selection::default(),
            image_copy: image_copy::ImageCopy::default(),
            cache: Cache::default(),
            pending: HashMap::new(),
            errors: HashMap::new(),
            open_error: None,
            locale: Locale::default(),
            size: (0., 0.),
            mouse: (-1., -1.),
            link_hover: false,
            hover_url: None,
            web_links: true,
            show_link_preview: true,
            wheel_zoom: false,
            smooth_wheel: false,
            glide: None,
            wheel_frame: false,
            drag: Drag::None,
            dark: false,
            alt_held: false,
            sidebar: Sidebar::default(),
            default_sidebar: Sidebar::default(),
            preferred_rail: DEFAULT_RAIL,
            preferred_panel: DEFAULT_PANEL,
            default_panel: DEFAULT_PANEL,
            rail_scroll: 0.,
            rail_current: None,
            rail_row: 0.,
        };
        Self {
            reader: RefCell::new(reader),
            fonts: RefCell::default(),
        }
    }
}

impl Viewport {
    fn apply_prop(&self, name: &str, value: Option<&Value>) {
        let s = &mut *self.reader.borrow_mut();
        if name == "startup" {
            if !s.started
                && let Some(start) = value.and_then(|v| Startup::deserialize(v).ok())
            {
                s.started = true;
                #[cfg(feature = "pro")]
                {
                    s.ocr_cache = start.ocr_cache;
                    s.ocr_tier = start.ocr_tier;
                }
                let files = s.tabs.restore(start);
                // An explicit launch takes focus without opening the previous
                // active PDF first. Background tabs only hold a path and anchor.
                if files.is_empty() && s.tabs.current().is_some() {
                    s.switch_document(Load::Restore);
                }
                for (path, pos) in files {
                    s.open(s.tabs.saved_file(path, pos));
                }
                s.cx.redraw();
            }
            return;
        }
        if name == "locale" {
            s.locale = value
                .and_then(Value::as_str)
                .and_then(Locale::parse)
                .unwrap_or_default();
            s.cx.redraw();
            return;
        }
        if name == "defaultZoom" {
            s.tabs
                .set_default_zoom(value.and_then(Value::as_str).unwrap_or("auto"));
            return;
        }
        if name == "panelWidth" {
            if let Some(width) = value.and_then(Value::as_u64) {
                s.default_panel = (width as f32).clamp(MIN_PANEL, MAX_PANEL);
                if s.tabs.current().is_none_or(|tab| tab.right.is_none()) {
                    s.preferred_panel = s.default_panel;
                }
                s.cx.redraw();
            }
            return;
        }
        if name == "sidebarWidth" {
            if let Some(width) = value.and_then(Value::as_u64) {
                s.preferred_rail = (width as f32).clamp(MIN_RAIL, MAX_RAIL);
                s.cx.redraw();
            }
            return;
        }
        let Some(v) = value.and_then(Value::as_bool) else {
            return;
        };
        match name {
            "dark" => s.dark = v,
            "altPan" => {
                s.alt_held = v;
                return;
            }
            "defaultSidebar" => {
                s.default_sidebar.open = v;
                s.sidebar.open = v;
                s.rail_current = None;
            }
            "defaultChapters" => {
                s.default_sidebar.chapters = v;
                s.sidebar.chapters = v;
                s.rail_current = None;
                s.rail_scroll = 0.;
                s.rail_row = 0.;
            }
            "webLinks" => {
                s.web_links = v;
                s.sync_link_hover();
            }
            "showLinkPreview" => {
                s.show_link_preview = v;
                s.sync_link_hover();
            }
            "smoothWheel" => {
                s.smooth_wheel = v;
                if !v {
                    s.glide = None;
                }
                return;
            }
            "wheelZoom" => {
                s.wheel_zoom = v;
                return;
            }
            _ => return,
        }
        s.cx.redraw();
    }
    fn run_command(&self, name: &str, args: &Value) {
        let mut s = self.reader.borrow_mut();
        if name == "trimIdle" {
            s.trim_idle();
            return;
        }
        if name == "tabWake"
            && args.as_u64().map_or_else(
                || s.switching.loading.is_none(),
                |ticket| !s.switching.pending(ticket),
            )
        {
            return;
        }
        s.command(name, args);
        s.cx.redraw();
    }
    fn render(&self, dc: &Dc, size: Point) {
        if size.0 < 1. || size.1 < 1. {
            return;
        }
        let mut s = self.reader.borrow_mut();
        if let Ok(mut c) = Canvas::new(dc, &mut self.fonts.borrow_mut()) {
            s.size = size;
            s.cache.check(dc);
            s.draw(&mut c);
            s.sync_link_hover();
            s.publish();
            #[cfg(feature = "pro")]
            {
                s.publish_frames();
                s.publish_selection();
                s.publish_parallel();
            }
            s.publish_position();
        }
    }
    fn handle_wheel(&self, e: &Wheel) -> bool {
        let mut s = self.reader.borrow_mut();
        if !s.wheel(e) {
            return false;
        }
        // For a rotated page the saved reading position may carry only a
        // page number, so scrolling within it need not emit "position".
        #[cfg(feature = "pro")]
        if s.layout.as_ref().is_some_and(|l| l.rotation != 0) {
            s.cx.emit("readingActivity", Value::Null);
        }
        s.cx.redraw();
        true
    }
    fn handle_pointer(&self, e: &Pointer) {
        let mut s = self.reader.borrow_mut();
        #[cfg(feature = "pro")]
        if matches!(e.kind, PointerKind::Down) {
            s.cx.emit("readingActivity", Value::Null);
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            // AppKit and GTK deliver current modifiers with each move.
            s.alt_held = alt_pan(e.alt, e.ctrl);
        }
        if s.pointer(e) {
            s.cx.redraw()
        }
        #[cfg(feature = "pro")]
        s.selection.track_release(&e.kind);
        s.sync_link_hover();
    }
}

#[cfg(windows)]
impl NativeComponent for Viewport {
    fn set_prop(&mut self, name: &str, value: Option<&Value>) {
        self.apply_prop(name, value);
    }
    fn command(&mut self, name: &str, args: &Value) {
        self.run_command(name, args);
    }
    fn draw(&self, dc: &Dc, size: Point) {
        self.render(dc, size);
    }
    fn hit(&self, x: f32, _y: f32, _size: Point) -> bool {
        let s = self.reader.borrow();
        s.tabs.current().is_some() && !s.columns().translation_at(x)
    }
    fn cursor(&self, x: f32, y: f32) -> Option<Cursor> {
        Some(self.reader.borrow().cursor((x, y)))
    }
    fn wheel(&mut self, e: &Wheel) -> bool {
        self.handle_wheel(e)
    }
    fn pointer(&mut self, e: &Pointer) -> bool {
        self.handle_pointer(e);
        true
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.cancel_all()
    }
}
impl Reader {
    fn plan_trim(&mut self) {
        let deadline = Instant::now() + Duration::from_millis(2500);
        if self.trim_after.replace(deadline).is_none() {
            self.cx.emit("trimTimer", json!(2500));
        }
    }

    fn trim_idle(&mut self) {
        let Some(until) = self.trim_after else { return };
        if let Some(delay) = until.checked_duration_since(Instant::now()) {
            self.cx.emit("trimTimer", json!(delay.as_millis() + 1));
        } else {
            self.trim_after = None;
            if self.pending.is_empty() && matches!(self.drag, Drag::None) {
                self.cache.release_idle();
                #[cfg(windows)]
                {
                    if self.layout.is_some() {
                        self.send(Request::ReleaseIdleHeap);
                    }
                    crate::release_idle_heap();
                }
            } else {
                self.plan_trim();
            }
        }
    }

    fn cancel_all(&mut self) {
        for (_, flag) in self.pending.drain() {
            flag.store(true, Ordering::Relaxed)
        }
    }
    fn send(&self, r: Request) {
        if let Some((tx, _)) = &self.worker {
            let _ = tx.send(r);
        }
    }
    fn area(&self) -> Point {
        let columns = self.columns();
        let outer = (columns.document_width().max(1.), self.size.1.max(1.));
        self.layout
            .as_ref()
            .map_or(outer, |l| l.reading_area(outer, SCROLL_TRACK))
    }
    fn publish(&mut self) {
        let active = self.tabs.current();
        let (page, count, zoom, next_fit_page) = self
            .layout
            .as_ref()
            .map(|l| {
                let current = l.current();
                (
                    current + 1,
                    l.pages.len(),
                    (l.factor * 75.).round() as u32,
                    l.next_fit(current) == Scale::Page,
                )
            })
            .unwrap_or((0, 0, 100, false));
        let columns = self.columns();
        let mut state = State {
            fingerprint: self.identity.id,
            identifying: self.identity.pending,
            tabs: None,
            active: self.tabs.active,
            #[cfg(feature = "pro")]
            revision: self.layout.as_ref().and(self.revision),
            page,
            count,
            zoom,
            next_fit_page,
            sidebar: columns.left > 0.,
            rail_width: columns.left as u32,
            panel_width: columns.right as u32,
            outline_open: columns.left > 0. && self.sidebar.chapters,
            outline_folding: self.outline.folding(),
            results_open: columns.right > 0. && self.panel == Panel::Search,
            search: self.search.status(self.locale),
            has_matches: !self.search.hits.is_empty(),
            can_back: active.is_some_and(|t| !t.back.is_empty()),
            can_forward: active.is_some_and(|t| !t.forward.is_empty()),
        };
        if self.last_state.as_ref() == Some(&state) {
            return;
        }
        if self
            .last_state
            .as_ref()
            .is_none_or(|last| last.active != self.tabs.active)
        {
            state.tabs = Some(self.tabs.paths());
        }
        self.cx.emit("state", json!(&state));
        state.tabs = None;
        self.last_state = Some(state);
    }
    fn remember(&mut self) {
        self.remember_panel();
        if let (Some(l), Some(tab)) = (&self.layout, self.tabs.current_mut()) {
            tab.place = l.place();
            tab.scale = l.scale;
            tab.sidebar = Some(self.sidebar);
            tab.folded = self.outline.folded.iter().copied().collect();
        }
    }
    fn publish_position(&mut self) {
        if self.identity.awaiting_position {
            return;
        }
        if let Some(l) = &self.layout {
            let next = Position {
                place: l.session_place(),
                scale: l.scale,
            };
            if self.last_position != Some(next) {
                self.last_position = Some(next);
                self.cx.emit("position", json!(next));
            }
        }
    }

    fn restore_position(&mut self, id: [u8; 32], saved: Option<Position>) {
        if self.identity.id != Some(id) || !self.identity.awaiting_position {
            return;
        }
        let (Some(l), Some(tab)) = (&mut self.layout, self.tabs.current_mut()) else {
            return;
        };
        self.last_position = None;
        let current = Position {
            place: l.session_place(),
            scale: l.scale,
        };
        let prior = tab.fingerprint.replace(id);
        if !self.identity.accept_position(id, current) {
            return;
        }
        if prior == Some(id) {
            // An existing tab keeps its independent viewport. Simply switching
            // back must not overwrite a more recent position from another copy.
            self.last_position = Some(current);
            return;
        }
        // An already open tab may have been replaced while it was inactive.
        let target = saved.or_else(|| {
            prior.map(|_| Position {
                scale: self.tabs.default_zoom.unwrap_or_default(),
                ..Position::default()
            })
        });
        if let Some(pos) = target.filter(|p| p.place.page < l.pages.len()) {
            l.zoom(pos.scale, (0., 0.));
            l.restore(pos.place);
            self.rail_current = None;
        }
    }
    fn finish_print(&mut self, phase: &str) {
        if std::mem::take(&mut self.printing) {
            self.cx.emit("printStatus", json!([phase, 0, 0]));
        }
    }
    fn reset_document(&mut self) {
        self.finish_print("print.cancelled");
        #[cfg(feature = "pro")]
        self.cancel_region();
        self.cancel_switch();
        self.last_position = None;
        self.identity = Identity::default();
        self.epoch += 1;
        self.cancel_all();
        self.glide = None;
        self.zoom_burst = ZoomBurst::default();
        self.layout = None;
        self.revision = None;
        #[cfg(feature = "pro")]
        {
            self.retrieval = None;
            self.translation = Default::default();
            self.parallel = None;
            self.parallel_frames = Default::default();
        }
        self.rail_scroll = 0.;
        self.rail_current = None;
        self.rail_row = 0.;
        self.outline = navigation::Tree::default();
        self.outline_hover = false;
        self.restore_panel();
        self.errors.clear();
        self.selection = Selection::default();
        self.search = Search::default();
        self.drag = Drag::None;
        self.open_error = None;
        self.switching.loading = None;
        if let Some(tab) = self.tabs.current() {
            self.sidebar = tab.sidebar.unwrap_or(self.default_sidebar);
            self.outline.folded.extend(&tab.folded);
        }
    }
    fn load(&mut self, load: Load) {
        self.reset_document();
        self.switching.password = matches!(&load, Load::Password(_));
        self.cache = Cache::default();
        self.switching.retain_open(&self.tabs);
        if let Some(tab) = self.tabs.current_mut() {
            self.switching.loading = Some(Instant::now());
            self.cx.emit("tabTimer", Value::Null);
            crate::perf::start(self.epoch, "open");
            self.worker.get_or_insert_with(|| {
                let notify = self.cx.clone();
                renderer::start(move || notify.redraw())
            });
            let request = tab.request(self.epoch, load);
            self.send(request);
        } else {
            self.send(Request::Close);
            self.plan_trim();
        }
    }
    fn switch_document(&mut self, load: Load) {
        self.load(load);
        // Even two commands in the same frame must suspend the outgoing
        // shell workspace and its requests before returning to that tab.
        self.publish();
    }
    fn activate(&mut self, i: usize) {
        self.cancel_switch();
        if i != self.tabs.active && i < self.tabs.slots.len() && !self.prepare_switch(i) {
            self.activate_now(i);
        }
    }
    fn home(&mut self) {
        self.cancel_switch();
        self.remember();
        self.park_frame();
        if self.tabs.home() {
            // Another command can switch back before this frame is drawn.
            self.last_state = None;
            self.switch_document(Load::Restore);
        }
    }
    fn open(&mut self, tab: Tab) {
        self.cancel_switch();
        if self.layout.is_some()
            && let Some(current) = self.tabs.current()
            && crate::protocol::same_path(&current.path, &tab.path)
        {
            self.cx.emit("recentOpen", json!(current.path));
            return;
        }
        self.remember();
        self.park_frame();
        self.tabs.open(tab);
        self.last_state = None;
        self.switch_document(Load::User);
    }
    fn close(&mut self, i: usize) {
        if i >= self.tabs.slots.len() {
            return;
        }
        self.cancel_switch();
        self.remember();
        let was_active = i == self.tabs.active;
        self.tabs.close(i);
        self.switching.retain_open(&self.tabs);
        self.last_state = None;
        if was_active {
            self.switch_document(Load::Restore);
        } else {
            self.publish();
        }
    }
    fn close_group(&mut self, target: &Value, right_only: bool) {
        // The strip can be reordered before a command gets to the viewport.
        // A missing target must never be interpreted as the active document.
        let index = if target.is_null() {
            self.tabs.home_index()
        } else {
            target.as_str().and_then(|p| self.tabs.index(Path::new(p)))
        };
        if let Some(i) = index {
            self.cancel_switch();
            self.remember();
            self.last_state = None;
            let changed = self.tabs.close_group(i, right_only);
            self.switching.retain_open(&self.tabs);
            if changed {
                self.switch_document(Load::Restore);
            } else {
                self.publish();
            }
        }
    }
    fn jump(&mut self, page: usize) {
        #[cfg(feature = "pro")]
        self.clear_passage();
        let Some(l) = self.layout.as_mut() else {
            return;
        };
        if page >= l.pages.len() {
            return;
        }
        crate::perf::start(self.epoch, "jump");
        self.zoom_burst.wait_until = None;
        let Some(t) = self.tabs.current_mut() else {
            return;
        };
        t.record_jump(l.place());
        l.restore(Place {
            page,
            ..Place::default()
        });
        self.rail_current = None;
    }
    fn history(&mut self, backwards: bool) {
        #[cfg(feature = "pro")]
        self.clear_passage();
        let Some(l) = self.layout.as_mut() else {
            return;
        };
        let Some(t) = self.tabs.current_mut() else {
            return;
        };
        let (from, to) = if backwards {
            (&mut t.back, &mut t.forward)
        } else {
            (&mut t.forward, &mut t.back)
        };
        if let Some(place) = from.pop() {
            crate::perf::start(self.epoch, "jump");
            self.zoom_burst.wait_until = None;
            to.push(l.place());
            l.restore(place)
        }
    }
    fn find(&mut self, query: &str, options: crate::protocol::FindOptions, origin: Option<usize>) {
        self.forget_panel_content();
        #[cfg(feature = "pro")]
        self.selection.passage.take();
        let Some(layout) = &self.layout else {
            // The user can keep typing or close Find while recovering.
            self.search.query = query.to_owned();
            self.search.options = options;
            return;
        };
        let start = origin
            .filter(|&page| page < layout.pages.len())
            .unwrap_or_else(|| layout.current());
        self.search = Search {
            token: self.search.token + 1,
            query: query.to_string(),
            origin: start,
            preserve_position: origin.is_some(),
            highlight_len: query
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .encode_utf16()
                .count() as u32,
            options,
            ..Default::default()
        };
        self.send(Request::Find {
            query: query.to_string(),
            options,
            token: self.search.token,
            start,
        });
    }
    fn show_hit(&mut self, delta: isize) {
        let n = self.search.hits.len();
        if n == 0 {
            return;
        }
        #[cfg(feature = "pro")]
        self.clear_passage();
        self.search.resume = None;
        // Advancing in the circular hit array also advances in document order.
        self.search.index = (self.search.index as isize + delta).rem_euclid(n as isize) as usize;
        if let Some(l) = self.layout.as_mut() {
            self.search.reveal(l, false);
        }
    }
    fn jump_to_mark(&mut self, token: u64, index: usize) {
        if self.search.token != token || index >= self.search.hits.len() {
            return;
        }
        #[cfg(feature = "pro")]
        self.clear_passage();
        self.search.resume = None;
        self.search.index = index;
        let (page, rect) = self.search.hits[index];
        self.jump_to_rect(page, rect);
    }
    fn jump_to_rect(&mut self, page: usize, rect: Rect) {
        let (Some(l), Some(tab)) = (&mut self.layout, self.tabs.current_mut()) else {
            return;
        };
        if tab.reveal_rect(l, page, rect) {
            self.zoom_burst.wait_until = None;
            crate::perf::start(self.epoch, "jump");
        }
        self.rail_current = None;
    }
    fn request_refresh(&mut self, password: Option<String>) {
        self.cancel_switch();
        self.switching.password |= password.is_some();
        if let Some(l) = &self.layout {
            self.send(Request::Refresh {
                page: l.place().page,
                password,
            });
        }
    }

    fn install_layout(
        &mut self,
        count: usize,
        size: Point,
        scale: Scale,
        place: Place,
        fingerprint: Option<[u8; 32]>,
    ) {
        let rotation = self.tabs.current().map_or(0, |t| t.rotation);
        let mut l = Layout::oriented(count, size, rotation);
        l.scale = scale;
        self.layout = Some(l);
        let area = self.area();
        let l = self.layout.as_mut().unwrap();
        l.resize(area);
        l.restore(place);
        self.identify_layout(fingerprint);
    }

    fn identify_layout(&mut self, verified: Option<[u8; 32]>) {
        let Some(l) = &self.layout else { return };
        #[cfg(feature = "pro")]
        self.send_ocr_settings();
        self.switching.loading = None;
        self.open_error = None;
        self.identity = Identity {
            pending: true,
            resume: Some(Position {
                place: l.session_place(),
                scale: l.scale,
            }),
            ..Default::default()
        };
        if verified.is_some() {
            self.identified(verified);
        } else {
            self.send(Request::Identify);
        }
    }

    fn refreshed(&mut self, count: usize, size: Point) {
        self.finish_print("print.changed");
        self.cancel_switch();
        // Use the live anchor, not the position when the save was first detected.
        let Some(l) = &self.layout else { return };
        let (place, scale) = (l.place(), l.scale);
        self.remember_panel();
        self.epoch += 1;
        #[cfg(feature = "pro")]
        {
            // The refreshed notification cancels the shell's matching job.
            self.retrieval = None;
            self.translation = Default::default();
            self.parallel = None;
            self.parallel_frames = Default::default();
            self.cancel_region();
        }
        self.cancel_all();
        self.send(Request::Resume { epoch: self.epoch });
        self.cache.invalidate();
        self.errors.clear();
        self.outline.rows.clear();
        self.outline.loaded = false;
        self.outline.visible.clear();
        self.rail_current = None;
        self.selection = Selection::default();
        self.search = Search::default();
        self.drag = Drag::None;
        self.glide = None;
        self.zoom_burst = ZoomBurst::default();
        self.install_layout(count, size, scale, place, None);
        // A live refresh keeps the reader's anchor.
        self.identity.resume = None;
        self.cx.emit("refreshed", Value::Bool(true));
    }

    fn can_retry_renderer(&self) -> bool {
        self.open_error
            .as_ref()
            .is_some_and(|e| e.key() == "pdf.renderer_lost")
    }

    fn reload_current(&mut self, load: Load) {
        let filter = self.outline.take_filter();
        self.load(load);
        self.outline.set_filter(&filter);
    }

    fn restart_renderer(&mut self, manual: bool) {
        self.finish_print("print.failed");
        #[cfg(feature = "pro")]
        self.cancel_region();
        self.cancel_switch();
        #[cfg(feature = "pro")]
        if let Some(id) = self.retrieval {
            self.retrieved(id, Err("pdf.renderer_lost".into()), 0);
        }
        #[cfg(feature = "pro")]
        {
            self.parallel = None;
            self.parallel_frames = Default::default();
            self.fail_translation_page("pdf.renderer_lost");
        }
        self.remember();
        let Some(tab) = self.tabs.current_mut() else {
            return;
        };
        let retry = tab.retry_allowed(Instant::now(), manual);
        let load = if manual || tab.requested_epoch.is_some() {
            Load::User
        } else {
            Load::Restore
        };
        // Drop all stale geometry and selection tokens, but keep the search
        // and live reading anchor. An encrypted document must be unlocked again.
        self.cx.emit("refreshed", Value::Null);
        if retry {
            self.reload_current(load);
        } else {
            self.cx.emit("openFailed", json!(tab.path));
            self.epoch += 1;
            self.cancel_all();
            self.layout = None;
            self.identity = Identity::default();
            self.revision = None;
            self.cache = Cache::default();
            self.selection = Selection::default();
            self.search = Search::default();
            self.open_error = Some(PdfError::new("pdf.renderer_lost"));
        }
    }

    fn identified(&mut self, id: Option<[u8; 32]>) {
        if !self.identity.pending || self.layout.is_none() {
            return;
        }
        // A refresh and its fingerprint may arrive in a single draw.
        // The shell still needs to acknowledge this new identity.
        if id.is_some()
            && self
                .last_state
                .as_ref()
                .is_some_and(|s| s.fingerprint == id)
        {
            self.last_state = None;
        }
        self.identity.pending = false;
        #[cfg(feature = "pro")]
        if self.ocr_cache && id.is_some() {
            self.selection.forget_idle_map();
        }
        self.identity.id = id;
        self.identity.awaiting_position = id.is_some();
        self.restore_panel_content(id);
    }

    fn receive(&mut self, event: Event, c: &Canvas) {
        if let Event::Ready { revision, .. } | Event::Refreshed { revision, .. } = &event {
            self.revision = *revision;
        }
        match event {
            Event::Fingerprint(id) => self.identified(id),
            #[cfg(feature = "pro")]
            Event::OcrLayerChanged(page) => self.ocr_layer_changed(page),
            Event::TabPrepared { .. } => self.stage_switch(event, c),
            Event::RendererLost => self.restart_renderer(false),
            Event::SourceChanged => {
                self.finish_print("print.changed");
                self.request_refresh(None);
            }
            Event::PrintStatus { phase, done, total } => {
                if self.printing {
                    self.printing = matches!(phase.as_str(), "print.waiting" | "print.progress");
                    self.cx.emit("printStatus", json!([phase, done, total]));
                }
            }
            Event::Refreshed { count, size, .. } => self.refreshed(count, size),
            Event::Ready {
                count, page, size, ..
            } => {
                let Some(tab) = self.tabs.current() else {
                    return;
                };
                self.install_layout(count, size, tab.scale, Place { page, ..tab.place }, None);
                #[cfg(windows)]
                self.plan_trim();
                if !self.search.query.is_empty() {
                    let query = std::mem::take(&mut self.search.query);
                    self.find(&query, self.search.options, None);
                    self.search.preserve_position = true;
                }
            }
            Event::Failed(error) => {
                if error.is_password() {
                    self.cx.emit("password", json!(error.key()))
                } else if let Some(tab) = self.tabs.current() {
                    self.cx.emit("openFailed", json!(tab.path));
                }
                self.open_error = Some(error);
                #[cfg(feature = "pro")]
                self.send_translation_chapters();
            }
            Event::Sizes(sizes) => {
                if let Some(l) = &mut self.layout {
                    self.search.marks = Marks::default();
                    l.update(sizes)
                }
            }
            Event::Outline(o) => {
                self.outline.install(o);
                #[cfg(feature = "pro")]
                self.send_translation_chapters();
            }
            Event::Properties { token, data } => self.cx.emit("properties", json!([token, data])),
            Event::ImageAt { token, result } => self.image_reply(token, result),
            Event::Image {
                tile,
                cancel,
                pixels,
                links,
            } => {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                if self.trim_after.is_some() {
                    self.plan_trim();
                }
                self.pending.remove(&tile);
                match pixels.and_then(|data| {
                    c.upload_owned(tile, data)
                        .ok_or_else(|| PdfError::new("reader.bitmap_error"))
                }) {
                    Ok(img) => {
                        if links.is_some() && self.cache.needs_links(&tile) {
                            self.send(Request::TextLinks(tile.page));
                        }
                        self.cache.store(tile, img, links);
                    }
                    Err(error) => {
                        self.errors.insert(tile, error);
                    }
                }
            }
            Event::TextLinks { page, links } => self.cache.append_text_links(page, links),
            Event::Previews {
                token,
                first,
                lines,
            } if token == self.search.token => self.search.ready(first, lines),
            Event::Found { token, pages }
                if token == self.search.token && !self.search.truncated =>
            {
                let first = self.search.hits.is_empty();
                let old = self.search.order();
                for (page, matches) in pages {
                    self.search.append(page, &matches.rects, matches.groups);
                    if self.search.truncated {
                        break;
                    }
                }
                // A collapsed list may still receive earlier pages. Keep its
                // scroll anchor independent of outline and thumbnail navigation.
                self.search.order().anchor(
                    old,
                    &mut self.search.scroll,
                    &mut self.search.selected_row,
                    RESULT_ROW,
                    (self.size.1 - HEAD).max(1.),
                );
                self.search.restore_results((self.size.1 - HEAD).max(1.));
                if first && !self.search.preserve_position {
                    self.show_hit(0)
                }
                if self.search.truncated {
                    self.send(Request::Find {
                        token,
                        query: String::new(),
                        options: Default::default(),
                        start: 0,
                    })
                }
            }
            #[cfg(feature = "pro")]
            Event::OcrProgress {
                token,
                processed,
                total,
            } if token == self.search.token => {
                self.search.ocr_progress = Some((processed, total));
            }
            #[cfg(feature = "pro")]
            Event::OcrError { token, error } if token == self.search.token => {
                self.search.ocr_failed = true;
                self.cx.emit("ocrError", json!(error.key()));
            }
            Event::NoText(token) if token == self.search.token => {
                self.search.done = true;
                self.search.resume = None;
                self.search.no_text = true;
                #[cfg(feature = "pro")]
                if self.search.options.ocr {
                    self.search.no_text = false;
                }
            }
            Event::SearchDone(token) if token == self.search.token => {
                self.search.done = true;
                self.search.resume = None;
            }
            Event::SelectionBoxes {
                page,
                result,
                #[cfg(feature = "pro")]
                ocr,
            } => self.selection_boxes(
                page,
                result,
                #[cfg(feature = "pro")]
                ocr,
            ),
            Event::EndBoxes {
                page,
                result,
                #[cfg(feature = "pro")]
                ocr,
            } => self.end_boxes(
                page,
                result,
                #[cfg(feature = "pro")]
                ocr,
            ),
            Event::Part {
                token,
                page,
                part,
                result,
            } if token == self.selection.token => self.selected_part(page, part, result),
            Event::Word {
                token,
                page,
                result,
            } if token == self.selection.token => self.word_reply(page, result),
            Event::Selection {
                token,
                page,
                result,
            } => self.selection_reply(token, page, result),
            #[cfg(feature = "pro")]
            Event::IndexProgress {
                id,
                processed,
                total,
            } if self.retrieval == Some(id) => {
                self.cx.emit("indexProgress", json!([id, processed, total]));
            }
            #[cfg(feature = "pro")]
            Event::Retrieved {
                id,
                result,
                skipped,
            } => self.retrieved(id, result, skipped),
            #[cfg(feature = "pro")]
            Event::ProText { id, page, result } => self.pro_text_reply(id, page, result.as_deref()),
            #[cfg(feature = "pro")]
            Event::TranslationPage { id, page, result } => self.translation_reply(id, page, result),
            #[cfg(feature = "pro")]
            Event::ParallelLookup {
                ticket,
                page,
                result,
            } => self.parallel_reply(ticket, page, result),
            Event::RangeText {
                token,
                action,
                result: Ok(text),
            } if self.selection.token == token && !text.is_empty() => {
                self.cx.emit(action.event(), action.payload(&text));
            }
            Event::RangeText {
                token,
                result: Err(err),
                ..
            } if self.selection.token == token => {
                self.cx.emit("selectionError", json!(err.key()));
            }
            Event::Jump(page) => self.jump(page),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delayed_restore_only_applies_once_to_the_unmoved_matching_document() {
        let id = [1; 32];
        let start = Position::default();
        let pending = || Identity {
            id: Some(id),
            awaiting_position: true,
            resume: Some(start),
            ..Default::default()
        };
        let mut state = pending();
        assert!(!state.accept_position([7; 32], start));
        assert!(state.awaiting_position);
        assert!(state.accept_position(id, start));
        assert!(!state.accept_position(id, start));
        let mut moved = start;
        moved.place.page += 1;
        let mut state = pending();
        assert!(!state.accept_position(id, moved));
        assert!(!state.awaiting_position);
        let mut state = pending();
        state.resume = None;
        assert!(!state.accept_position(id, start));
    }

    #[test]
    fn renderer_retries_are_per_tab_and_never_spin_on_one_bad_file() {
        let now = Instant::now();
        let mut a = Tab::default();
        let mut b = Tab::default();
        assert!(a.retry_allowed(now, false));
        assert!(!a.retry_allowed(now + Duration::from_secs(5), false));
        assert!(b.retry_allowed(now + Duration::from_secs(6), false));
        assert!(a.retry_allowed(now + Duration::from_secs(7), true));
        assert!(!a.retry_allowed(now + Duration::from_secs(8), false));
        assert!(a.retry_allowed(now + Duration::from_secs(70), false));
    }

    #[test]
    fn selection_lookup_is_distinct_from_external_search() {
        let action = SelectionAction::Find(7);
        assert_eq!(action.event(), "findSelection");
        assert_eq!(action.payload(" 章节\r\nA 界 "), json!([7, "章节 A 界"]));
        assert_eq!(SelectionAction::Copy.payload("a\nb"), json!("a\nb"));
        assert!(action.payload(&"a".repeat(16385)).is_null());
    }

    #[test]
    fn no_text_layer_and_no_matches_are_distinct() {
        let mut search = Search {
            query: "word".into(),
            done: true,
            ..Default::default()
        };
        assert_eq!(search.status(Locale::EN_US), "No matches");
        search.no_text = true;
        assert_eq!(search.status(Locale::EN_US), "No text layer");
    }

    #[test]
    fn startup_tabs_take_the_first_zoom_setting_but_keep_their_own_view_afterwards() {
        let mut tabs = Tabs::default();
        tabs.open(tabs.new_file("first.pdf".into()));
        tabs.open(tabs.new_file("second.pdf".into()));
        tabs.set_default_zoom("page");
        assert!(tabs.slots.iter().flatten().all(|t| t.scale == Scale::Page));
        let second = tabs.current_mut().unwrap();
        second.scale = Scale::Custom(1.6);
        second.place.page = 4;
        second.sidebar = Some(Sidebar {
            open: false,
            chapters: true,
        });
        tabs.set_default_zoom("width");
        tabs.open(tabs.new_file("third.pdf".into()));
        assert_eq!(tabs.current().unwrap().scale, Scale::Width);
        assert!(tabs.current().unwrap().sidebar.is_none());
        tabs.open(tabs.new_file("second.pdf".into()));
        let second = tabs.current().unwrap();
        assert_eq!(second.scale, Scale::Custom(1.6));
        assert_eq!(second.place.page, 4);
        assert_eq!(
            second.sidebar,
            Some(Sidebar {
                open: false,
                chapters: true
            })
        );
        assert!(tabs.activate(0));
        assert_eq!(tabs.current().unwrap().scale, Scale::Page);
    }

    #[test]
    fn automatic_zoom_differs_from_fixed_hundred_on_narrow_windows() {
        for (key, expected) in [
            ("100", Scale::Custom(1.)),
            ("auto", Scale::Default),
            ("unknown", Scale::Default),
        ] {
            let mut tabs = Tabs::default();
            tabs.set_default_zoom(key);
            let mut layout = Layout::new(5, (600., 800.));
            layout.scale = tabs.new_file("file.pdf".into()).scale;
            assert_eq!(layout.scale, expected);
            layout.resize((400., 700.));
            assert_eq!(layout.factor >= 1., key == "100");
        }
    }

    #[test]
    fn sidebar_respects_absolute_and_window_limits_without_losing_preference() {
        assert_eq!(rail_width(DEFAULT_RAIL, 1200.), 202.);
        assert_eq!(rail_width(-300., 1200.), 160.);
        assert_eq!(rail_width(1000., 2000.), 480.);
        assert_eq!(rail_width(362.3, 820.), 328.);
        assert_eq!(rail_width(362.3, 1200.), 362.);
        assert_eq!(rail_width(480., 580.), 232.);
        for w in [0., 100., 381., 579.5, 600., 1300.] {
            assert!(rail_width(480., w) <= 0.4 * w);
        }
    }

    #[test]
    fn sidebar_divider_does_not_steal_scrollbar_or_hidden_sidebar_clicks() {
        assert!(!splitter_hit(0., 0.));
        for w in [MIN_RAIL, DEFAULT_RAIL, MAX_RAIL] {
            assert!(splitter_hit(w, w - 3.));
            assert!(splitter_hit(w, w + 5.));
            assert!(!splitter_hit(w, w + 6.));
            assert!(!splitter_hit(w, w - 4.));
            assert!(!splitter_hit(w, w - 7.));
        }
    }

    #[test]
    fn visible_hits_keep_the_search_order_across_page_zero() {
        let search = Search {
            hits: [4, 4, 6, 0, 1, 1, 1, 3]
                .map(|p| (p, Rect::default()))
                .to_vec(),
            ..Search::default()
        };
        for page in 0..=7 {
            let expected = search
                .hits
                .iter()
                .enumerate()
                .filter_map(|(i, &(p, _))| (p == page).then_some(i))
                .collect::<Vec<_>>();
            assert_eq!(search.page_hits(page).collect::<Vec<_>>(), expected);
        }
        assert!(Search::default().page_hits(0).is_empty());
    }

    #[test]
    fn sidebar_resize_preserves_anchor_in_fit_width_and_fixed_zoom() {
        for scale in [Scale::Width, Scale::Page, Scale::Custom(1.2)] {
            let mut l = Layout::new(139, (595., 842.));
            l.scale = scale;
            l.resize((1200. - DEFAULT_RAIL, 710.));
            l.restore(Place {
                page: 73,
                fraction: 0.22,
                x: 0.,
            });
            let factor = l.factor;
            for width in [274., 335., MAX_RAIL, 412., MIN_RAIL, DEFAULT_RAIL] {
                l.resize((1200. - width, 710.));
                let p = l.place();
                assert_eq!(p.page, 73);
                assert!((p.fraction - 0.22).abs() < 1e-8);
                if let Scale::Custom(_) = scale {
                    assert_eq!(l.factor, factor);
                }
            }
            assert_eq!(l.factor, factor);
        }
    }

    #[test]
    fn moving_tabs_keeps_the_document_and_its_reading_state_together() {
        for (from, to, order) in [
            (0, 3, [1, 2, 3, 0]),
            (3, 1, [0, 3, 1, 2]),
            (1, 2, [0, 2, 1, 3]),
        ] {
            for active in 0..4 {
                let mut tabs = Tabs::default();
                for page in 0..4 {
                    tabs.open(Tab {
                        path: PathBuf::from(format!("{page}.pdf")),
                        place: Place {
                            page,
                            ..Place::default()
                        },
                        scale: Scale::Custom(1. + page as f32),
                        ..Tab::default()
                    });
                }
                tabs.activate(active);
                assert!(tabs.move_to(from, to));
                assert!(tabs.slots.iter().flatten().map(|t| t.place.page).eq(order));
                let current = tabs.current().unwrap();
                assert_eq!(current.path, PathBuf::from(format!("{active}.pdf")));
                assert_eq!(current.scale, Scale::Custom(1. + active as f32));
            }
        }
    }

    #[test]
    fn invalid_or_unchanged_tab_moves_are_ignored() {
        let mut tabs = Tabs::default();
        tabs.open(file("first.pdf"));
        tabs.home();
        for (from, to) in [(0, 0), (2, 1), (0, usize::MAX)] {
            assert!(!tabs.move_to(from, to));
            assert_eq!(tabs.index(Path::new("first.pdf")), Some(0));
        }
        assert!(!Tabs::default().move_to(0, 1));
    }

    fn file(path: &str) -> Tab {
        Tab {
            path: PathBuf::from(path),
            ..Tab::default()
        }
    }

    #[test]
    fn close_group_targets_the_clicked_document_and_retains_its_history() {
        for active in 0..4 {
            for right_only in [true, false] {
                let mut tabs = Tabs::default();
                for name in ["a.pdf", "b.pdf", "c.pdf", "d.pdf"] {
                    tabs.open(file(name));
                }
                tabs.slots[1].as_mut().unwrap().place.page = 131;
                tabs.activate(active);
                let changed = tabs.close_group(1, right_only);
                assert_eq!(changed, if right_only { active > 1 } else { active != 1 });
                if right_only {
                    assert_eq!(json!(tabs.paths()), json!(["a.pdf", "b.pdf"]));
                    assert_eq!(tabs.active, active.min(1));
                } else {
                    assert_eq!(json!(tabs.paths()), json!(["b.pdf"]));
                    assert_eq!(tabs.active, 0);
                    assert_eq!(tabs.closed.pop().unwrap().path, Path::new("a.pdf"));
                }
                assert_eq!(tabs.slots.last().unwrap().as_ref().unwrap().place.page, 131);
                assert_eq!(tabs.closed.pop().unwrap().path, Path::new("c.pdf"));
                assert_eq!(tabs.closed.pop().unwrap().path, Path::new("d.pdf"));
            }
        }
    }

    #[test]
    fn group_close_on_home_handles_the_last_document_and_limits_reopen_history() {
        let mut tabs = Tabs::default();
        for i in 0..20 {
            tabs.open(file(&format!("{i}.pdf")));
        }
        tabs.home();
        tabs.move_to(20, 5);
        tabs.activate(18);
        assert!(!tabs.close_group(99, false));
        assert!(!tabs.close_group(20, true));
        assert_eq!(tabs.slots.len(), 21);
        assert!(tabs.close_group(5, true));
        assert_eq!(tabs.home_index(), Some(5));
        assert_eq!(tabs.active, 5);
        assert!(tabs.return_to.is_none());
        assert!(!tabs.close_group(5, false));
        assert!(tabs.slots.is_empty());
        assert_eq!(tabs.active, 0);
        assert_eq!(tabs.closed.len(), 12);
        assert_eq!(tabs.closed.pop().unwrap().path, Path::new("0.pdf"));
    }

    #[test]
    fn home_is_unique_and_closing_it_returns_to_the_opener_after_reordering() {
        let mut tabs = Tabs::default();
        assert!(!tabs.home());
        assert!(tabs.slots.is_empty());
        tabs.open(file("a.pdf"));
        tabs.open(file("b.pdf"));
        assert!(tabs.home());
        assert!(!tabs.home());
        assert!(tabs.activate(0));
        assert!(tabs.home());
        assert!(tabs.current().is_none());
        assert_eq!(json!(tabs.paths()), json!(["a.pdf", "b.pdf", null]));
        assert!(tabs.move_to(0, 1));
        assert!(tabs.move_to(2, 0));
        tabs.close(tabs.active);
        assert_eq!(tabs.current().unwrap().path, Path::new("a.pdf"));
        assert!(tabs.closed.is_empty());
    }

    #[test]
    fn opening_from_home_replaces_its_slot_or_reuses_a_document() {
        let mut tabs = Tabs::default();
        tabs.open(file("a.pdf"));
        tabs.open(file("b.pdf"));
        let doc = tabs.current_mut().unwrap();
        doc.place.page = 41;
        doc.scale = Scale::Custom(1.2);
        tabs.home();
        tabs.move_to(2, 1);
        tabs.open(file("c.pdf"));
        assert_eq!(tabs.active, 1);
        assert_eq!(json!(tabs.paths()), json!(["a.pdf", "c.pdf", "b.pdf"]));
        for i in [0, 3] {
            tabs.home();
            tabs.move_to(3, i);
            tabs.open(file(if cfg!(windows) { "B.PDF" } else { "b.pdf" }));
            assert_eq!(tabs.active, 2);
            assert_eq!(tabs.slots.len(), 3);
            let doc = tabs.current().unwrap();
            assert_eq!(doc.place.page, 41);
            assert_eq!(doc.scale, Scale::Custom(1.2));
        }
        assert!(tabs.closed.is_empty());
    }

    #[test]
    fn closing_last_document_keeps_implicit_home_and_reopens_only_the_pdf() {
        for active in [0, 1] {
            let mut tabs = Tabs::default();
            tabs.open(file("a.pdf"));
            tabs.home();
            tabs.activate(active);
            tabs.close(0);
            assert!(tabs.slots.is_empty());
            assert_eq!(tabs.active, 0);
            let document = tabs.closed.pop().unwrap();
            tabs.open(document);
            assert_eq!(tabs.current().unwrap().path, Path::new("a.pdf"));
            assert!(tabs.closed.is_empty());
        }
    }

    #[test]
    fn tab_paths_disambiguate_equal_names_and_are_omitted_on_scroll() {
        let paths = [
            PathBuf::from(r"C:\a\手册.pdf"),
            PathBuf::from(r"C:\b\手册.pdf"),
        ];
        let mut tabs = Tabs::default();
        for path in paths.clone() {
            tabs.open(Tab {
                path,
                ..Tab::default()
            });
        }
        assert_eq!(tabs.index(&paths[1]), Some(1));
        assert_eq!(
            tabs.index(Path::new(r"c:\B\手册.PDF")),
            cfg!(windows).then_some(1)
        );
        assert_eq!(tabs.index(Path::new(r"C:\missing\手册.pdf")), None);
        let mut state = State::default();
        assert!(json!(state).get("tabs").is_none());
        state.tabs = Some(tabs.paths());
        assert_eq!(json!(state)["tabs"], json!(paths));
    }

    #[test]
    fn success_reports_the_requested_path_even_if_another_tab_is_active() {
        let mut tabs = Tabs::default();
        let ready = |epoch, path| Reply {
            epoch,
            event: Event::Ready {
                count: 1,
                page: 0,
                size: (100., 100.),
                recent: Some(path),
                revision: None,
            },
        };
        tabs.open(file(r"C:\a.pdf"));
        let _ = tabs.current_mut().unwrap().request(1, Load::User);
        let a = ready(1, tabs.current().unwrap().path.clone());
        tabs.open(file(r"C:\b.pdf"));
        let _ = tabs.current_mut().unwrap().request(2, Load::User);
        let b = ready(2, tabs.current().unwrap().path.clone());
        tabs.home();
        assert_eq!(recent_open(&mut tabs, &a), Some(Path::new(r"C:\a.pdf")));
        assert_eq!(tabs.slots[1].as_ref().unwrap().requested_epoch, Some(2));
        assert_eq!(recent_open(&mut tabs, &b), Some(Path::new(r"C:\b.pdf")));
        assert!(
            tabs.slots
                .iter()
                .flatten()
                .all(|tab| tab.requested_epoch.is_none())
        );
    }

    #[test]
    fn only_password_retries_for_unconfirmed_user_opens_update_history() {
        let mut tabs = Tabs::default();
        tabs.open(file("file.pdf"));
        let tab = tabs.current_mut().unwrap();
        let mut wants_history =
            |epoch, load| matches!(tab.request(epoch, load), Request::Open { recent: true, .. });
        assert!(wants_history(1, Load::User));
        assert!(!wants_history(2, Load::Restore));
        assert!(wants_history(3, Load::Password("retry".into())));
        let failure = Reply {
            epoch: 3,
            event: Event::Failed(PdfError::new(PdfError::PASSWORD)),
        };
        assert!(recent_open(&mut tabs, &failure).is_none());
        assert!(matches!(
            tabs.current_mut()
                .unwrap()
                .request(4, Load::Password("ok".into())),
            Request::Open { recent: true, .. }
        ));
        let success = Reply {
            epoch: 4,
            event: Event::Ready {
                count: 1,
                page: 0,
                size: (100., 100.),
                recent: Some(PathBuf::from("file.pdf")),
                revision: None,
            },
        };
        assert!(recent_open(&mut tabs, &success).is_some());
        for (epoch, load) in [(5, Load::Restore), (6, Load::Password("ok".into()))] {
            assert!(matches!(
                tabs.current_mut().unwrap().request(epoch, load),
                Request::Open { recent: false, .. }
            ));
        }
    }

    #[test]
    fn restored_tabs_keep_independent_zoom_and_have_no_pending_open() {
        let pos = Position {
            place: Place {
                page: 43,
                fraction: 0.45,
                x: 0.,
            },
            scale: Scale::Custom(1.7),
        };
        let mut tabs = Tabs::default();
        let incoming = tabs.restore(Startup {
            zoom: "width".into(),
            tabs: vec![
                Some(("a.pdf".into(), None)),
                None,
                Some(("b.pdf".into(), Some(pos))),
            ],
            active: 2,
            files: vec![("a.pdf".into(), None)],
            #[cfg(feature = "pro")]
            ocr_tier: Default::default(),
            #[cfg(feature = "pro")]
            ocr_cache: false,
        });
        tabs.set_default_zoom("width");
        assert_eq!(tabs.current().unwrap().scale, pos.scale);
        assert_eq!(tabs.current().unwrap().place, pos.place);
        assert!(
            tabs.slots
                .iter()
                .flatten()
                .all(|t| t.requested_epoch.is_none())
        );
        let (path, p) = incoming.into_iter().next().unwrap();
        tabs.open(tabs.saved_file(path, p));
        assert_eq!(tabs.active, 0);
        assert_eq!(tabs.slots.len(), 3);
        assert_eq!(tabs.current().unwrap().scale, Scale::Width);
    }

    #[test]
    fn only_rapid_zoom_events_defer_sharp_rendering() {
        let mut burst = ZoomBurst::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        burst.input(start);
        assert_eq!(burst.remaining(at(0)), None);
        burst.input(at(18));
        burst.input(at(42));
        assert_eq!(burst.remaining(at(60)), Some(Duration::from_millis(24)));
        assert_eq!(burst.remaining(at(85)), None);
        burst.input(at(240));
        assert_eq!(burst.remaining(at(240)), None);
    }
}
