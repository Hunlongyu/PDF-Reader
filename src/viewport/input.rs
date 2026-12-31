use super::*;
use serde::Deserialize;
#[cfg(windows)]
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_MENU};

pub(crate) fn alt_pan(alt: bool, ctrl: bool) -> bool {
    // Windows can report AltGr as Ctrl+Alt.
    alt && !ctrl
}

#[cfg(target_os = "macos")]
fn alt_still_down() -> bool {
    use nsh_platform_macos::objc2_app_kit::{NSEvent, NSEventModifierFlags as Flags};
    let flags = NSEvent::modifierFlags_class();
    alt_pan(
        flags.contains(Flags::Option),
        flags.contains(Flags::Control),
    )
}

#[cfg(windows)]
fn alt_still_down() -> bool {
    // NSH's captured pointer uses the modifiers from the original press.
    // Query this UI thread's state only during an actual Alt drag.
    unsafe {
        alt_pan(
            GetKeyState(VK_MENU.0 as i32) < 0,
            GetKeyState(VK_CONTROL.0 as i32) < 0,
        )
    }
}

fn link_at(links: &[PageLink], at: Point, web_links: bool) -> Option<&PageLink> {
    links
        .iter()
        .find(|link| (web_links || link.url.is_none()) && contains(link.bounds, at))
}

fn page_cursor(links: &[PageLink], at: Point, selecting: bool, web_links: bool) -> Cursor {
    if !selecting && link_at(links, at, web_links).is_some() {
        Cursor::Pointer
    } else {
        Cursor::Text
    }
}

fn wheel_zooms(
    enabled: bool,
    ctrl: bool,
    shift_or_alt: bool,
    precise: bool,
    vertical: f32,
) -> bool {
    ctrl || (enabled && !shift_or_alt && !precise && vertical != 0.)
}

fn wheel_scale(factor: f32, notches: f32) -> Scale {
    Scale::Custom(factor * 0.75 * 1.15f32.powf(-notches))
}

fn scroll_pixels(l: &mut Layout, dx: f32, dy: f64) {
    l.x += dx;
    l.scroll_to(l.y + dy);
}

#[cfg(feature = "pro")]
fn parallel_delta(command: &str, arg: &Value) -> Option<(f32, f64)> {
    let (dx, dy) = if let Some(delta) = arg.as_f64() {
        (0., delta)
    } else if command == "parallelPan" {
        <(f32, f64)>::deserialize(arg).ok()?
    } else {
        return None;
    };
    (dx.is_finite() && dy.is_finite() && (dx != 0. || dy != 0.)).then_some((dx, dy))
}

impl Drag {
    fn document(pos: Point, page: Option<(usize, Point)>, hand: bool) -> Self {
        if !hand && let Some((page, start)) = page {
            Self::Select {
                page,
                start,
                origin: pos,
            }
        } else {
            Self::Pan {
                previous: pos,
                until_alt_up: hand,
            }
        }
    }

    fn pan_to(&mut self, layout: &mut Layout, pos: Point, alt_down: impl FnOnce() -> bool) {
        let Self::Pan {
            previous,
            until_alt_up,
        } = self
        else {
            return;
        };
        if *until_alt_up && !alt_down() {
            *self = Self::None;
            return;
        }
        scroll_pixels(layout, previous.0 - pos.0, f64::from(previous.1 - pos.1));
        *previous = pos;
    }
}

impl Reader {
    #[cfg(feature = "pro")]
    pub(super) fn send_ocr_settings(&self) {
        self.send(Request::OcrSettings {
            tier: self.ocr_tier,
            cache: self.ocr_cache,
        });
    }

    pub(super) fn command(&mut self, name: &str, arg: &Value) {
        if name == "wheelTick" {
            self.wheel_frame = false;
            self.advance_wheel();
            return;
        }
        if !matches!(name, "zoomWake" | "tabWake" | "selectionTick") {
            self.glide = None;
        }
        let active = self.tabs.active;
        let index = arg.as_u64().map(|n| n as usize).unwrap_or(active);
        let count = self.tabs.slots.len();
        match name {
            "commitTab" => {
                if let Some(ticket) = arg.as_u64() {
                    self.finish_switch(ticket);
                }
            }
            "tabWake" => {
                if let Some(ticket) = arg.as_u64() {
                    self.switch_timeout(ticket);
                }
            }
            "restorePosition" => {
                if let Ok((id, pos)) = <([u8; 32], Option<Position>)>::deserialize(arg) {
                    self.restore_position(id, pos);
                }
            }
            "forgetPending" => {
                for tab in self.tabs.slots.iter_mut().flatten() {
                    tab.requested_epoch = None;
                }
            }
            "zoomWake" => self.zoom_burst.timer_pending = false,
            "selectionTick" => {
                self.selection.scroll_timer = false;
                if let Drag::Select { start, .. } = self.drag
                    && self.selection.started()
                {
                    let dy = self.edge_speed(self.mouse.1);
                    if dy != 0.
                        && let Some(l) = &mut self.layout
                    {
                        l.scroll_to(l.y + f64::from(dy));
                        self.select_to(start, self.mouse);
                        self.schedule_selection_scroll();
                    }
                }
            }
            "open" => {
                if let Ok((path, pos)) = <(PathBuf, Option<Position>)>::deserialize(arg)
                    && path.is_absolute()
                    && path
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
                {
                    self.open(self.tabs.saved_file(path, pos))
                }
            }
            "password" => {
                if let Some(password) = arg.as_str() {
                    if self.layout.is_some() {
                        self.request_refresh(Some(password.to_owned()));
                    } else {
                        self.reload_current(Load::Password(password.to_owned()))
                    }
                }
            }
            "cancelPassword" => {
                if self.layout.is_none() {
                    self.close(active)
                }
            }
            "home" => self.home(),
            "closeHome" => {
                if let Some(i) = self.tabs.home_index() {
                    self.close(i);
                }
            }
            "tab" => self.activate(index),
            "moveTab" => {
                if let Ok([from, to]) = <[usize; 2]>::deserialize(arg)
                    && self.tabs.move_to(from, to)
                {
                    // Republish paths even if only background tabs changed order.
                    self.last_state = None;
                }
            }
            "close" => self.close(index),
            "closeOthers" | "closeRight" => self.close_group(arg, name == "closeRight"),
            "closePath" => {
                if let Some(path) = arg.as_str().map(Path::new)
                    && path.is_absolute()
                    && let Some(i) = self.tabs.index(path)
                {
                    self.close(i);
                }
            }
            "nextTab" if count > 1 => self.activate((self.requested_tab() + 1) % count),
            "prevTab" if count > 1 => self.activate((self.requested_tab() + count - 1) % count),
            "reopen" => {
                if let Some(t) = self.tabs.closed.pop() {
                    self.open(t)
                }
            }
            #[cfg(feature = "pro")]
            "retrieve" => self.retrieve(arg),
            #[cfg(feature = "pro")]
            "translationPage" => self.read_translation_page(arg),
            #[cfg(feature = "pro")]
            "cancelTranslationPage" => {
                if let Some(id) = arg.as_u64() {
                    self.cancel_translation_page(id);
                }
            }
            #[cfg(feature = "pro")]
            "translationChapters" => {
                if let Some(id) = arg.as_u64() {
                    self.request_translation_chapters(id);
                }
            }
            #[cfg(feature = "pro")]
            "ocrRegion" => self.arm_region(arg),
            #[cfg(feature = "pro")]
            "cancelOcrRegion" | "selectionMenu" | "escape" if self.region.is_some() => {
                self.cancel_region()
            }
            #[cfg(feature = "pro")]
            "cancelRetrieve" => {
                if let Some(id) = arg.as_u64() {
                    self.cancel_retrieval(id);
                }
            }
            #[cfg(feature = "pro")]
            "parallelSplit" => self.set_parallel_split(arg.as_bool().unwrap_or(false)),
            #[cfg(feature = "pro")]
            "parallelZoom" | "parallelPan" => {
                if self.parallel_split
                    && !matches!(self.drag, Drag::Resize { .. })
                    && let Some((dx, dy)) = parallel_delta(name, arg)
                    && let Some(l) = &mut self.layout
                {
                    self.identity.resume = None;
                    self.image_copy.dismiss();
                    if name == "parallelPan" {
                        crate::perf::start(self.epoch, "scroll");
                        scroll_pixels(l, dx, dy);
                    } else {
                        crate::perf::start(self.epoch, "zoom");
                        self.zoom_burst.input(Instant::now());
                        let pivot = (l.view.0 * 0.5, l.view.1 * 0.5);
                        l.zoom(wheel_scale(l.factor, dy as f32), pivot);
                    }
                }
            }
            #[cfg(feature = "pro")]
            "parallelMark" => self.mark_parallel(arg),
            #[cfg(feature = "pro")]
            "parallelWatch" => self.watch_parallel(arg),
            #[cfg(feature = "pro")]
            "parallelScroll" => self.scroll_parallel(arg),
            #[cfg(feature = "pro")]
            "showPassage" => {
                self.show_passage(arg);
                self.sync_parallel_jump();
            }
            #[cfg(feature = "pro")]
            "clearPassage" => self.clear_chat_passages(arg.as_bool().unwrap_or(false)),
            #[cfg(feature = "pro")]
            "disableSavedOcr" => {
                self.cancel_region();
                self.tabs.disable_saved_ocr();
                self.search.options.ocr = false;
            }
            #[cfg(feature = "pro")]
            "ocrCache" => {
                self.ocr_cache = arg.as_bool().unwrap_or(false);
                if self.ocr_cache {
                    self.selection.forget_idle_map();
                }
                self.send_ocr_settings();
            }
            #[cfg(feature = "pro")]
            "ocrTier" => {
                self.ocr_layer_changed(None);
                let tier = crate::ocr::Tier::from_key(arg.as_str());
                if tier != self.ocr_tier {
                    self.fail_translation_page("pdf.cancelled");
                }
                self.ocr_tier = tier;
                self.send_ocr_settings();
            }
            _ if self.tabs.current().is_none() => {}
            "print" => {
                if self.printing {
                    return;
                }
                let Ok((path, mut job)) =
                    <(std::path::PathBuf, crate::printing::Job)>::deserialize(arg)
                else {
                    self.cx
                        .emit("printStatus", json!(["print.invalid_range", 0, 0]));
                    return;
                };
                if !self
                    .tabs
                    .current()
                    .is_some_and(|tab| crate::protocol::same_path(&path, &tab.path))
                {
                    self.cx.emit("printStatus", json!(["print.changed", 0, 0]));
                    return;
                }
                if !self
                    .layout
                    .as_ref()
                    .is_some_and(|l| job.valid(l.pages.len()))
                {
                    self.cx
                        .emit("printStatus", json!(["print.invalid_range", 0, 0]));
                    return;
                }
                job.title = self
                    .tabs
                    .current()
                    .and_then(|tab| tab.path.file_name())
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                #[cfg(windows)]
                {
                    // Only use our own UI thread's window as native dialog owner.
                    job.owner =
                        unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow() }.0
                            as usize;
                }
                self.printing = true;
                self.send(Request::Print {
                    job,
                    revision: self.revision,
                });
            }
            "cancelPrint" if self.printing => self.send(Request::CancelPrint),
            "properties" => {
                if let Ok((token, page)) = <(u64, usize)>::deserialize(arg)
                    && self
                        .layout
                        .as_ref()
                        .is_some_and(|layout| page < layout.pages.len())
                {
                    self.send(Request::Properties { token, page });
                }
            }
            "sidebar" => {
                self.cancel_resize();
                self.sidebar.open = self.rail() == 0.;
                if self.sidebar.open {
                    self.compact_side = Side::Left;
                }
                self.reset_rail()
            }
            "filterOutline" => {
                self.outline.set_filter(arg.as_str().unwrap_or_default());
                self.reset_rail();
            }
            "foldOutline" => {
                self.outline.toggle_all();
                self.reset_rail();
            }
            "openMatch" => {
                if let Some(page) = self.outline.first_match() {
                    self.jump(page)
                }
            }
            "showResults" => {
                #[cfg(feature = "pro")]
                {
                    self.cancel_region();
                    self.clear_passage();
                }
                self.cancel_resize();
                self.panel = if arg.as_bool().unwrap_or(false) {
                    self.compact_side = Side::Right;
                    Panel::Search
                } else {
                    Panel::Closed
                };
            }
            "closeHiddenResults" => {
                if self.panel == Panel::Search {
                    self.panel = Panel::Closed;
                }
            }
            "showTool" => {
                #[cfg(feature = "pro")]
                {
                    self.cancel_region();
                    self.clear_passage();
                }
                self.cancel_resize();
                self.panel = Panel::Tool;
                self.compact_side = Side::Right;
            }
            "back" | "forward" => self.history(name == "back"),
            "search" => {
                let query = arg.get("query").and_then(Value::as_str).unwrap_or_default();
                let options = crate::protocol::FindOptions::deserialize(arg).unwrap_or_default();
                self.find(query, options, None)
            }
            "prevHit" => self.show_hit(-1),
            "nextHit" => self.show_hit(1),
            "selectionMenu" => {
                // Hit-test the local point, then anchor the overlay in window coordinates.
                self.image_copy.dismiss();
                if let Ok([x, y, page_x, page_y]) = <[f32; 4]>::deserialize(arg)
                    && matches!(self.drag, Drag::None)
                    && x >= self.rail()
                    && self.columns().divider(x).is_none()
                    && x < self.columns().document_end()
                    && !self.in_gutter((x, y))
                    && let Some((page, at)) = self.page_point((x, y))
                {
                    if self.selection.hit(page, at) {
                        self.cx.emit("selectionMenu", json!([page_x, page_y]));
                    } else {
                        self.probe_image(page, at, (page_x, page_y));
                    }
                }
            }
            "copyImage" => self.copy_image(),
            #[cfg(feature = "pro")]
            "proText" => self.pro_text(arg),
            "findSelection" => {
                if let Some(id) = arg.as_u64() {
                    self.selection_action(SelectionAction::Find(id));
                }
            }
            "copy" => self.selection_action(SelectionAction::Copy),
            "smartCopy" => self.selection_action(SelectionAction::SmartCopy),
            "searchSelection" => self.selection_action(SelectionAction::Search),
            "escape" if matches!(self.drag, Drag::Resize { .. }) => self.cancel_resize(),
            "escape" => {
                self.image_copy.dismiss();
                self.clear_selection();
            }
            _ => {
                let Some(l) = self.layout.as_mut() else {
                    return;
                };
                let i = l.current();
                let last = l.pages.len() - 1;
                let pivot = (l.view.0 * 0.5, l.view.1 * 0.5);
                match name {
                    "first" => self.jump(0),
                    "last" => {
                        self.jump(last);
                        if let Some(l) = self.layout.as_mut() {
                            l.y = l.max_y()
                        }
                    }
                    "page" => self.jump(index.saturating_sub(1).min(last)),
                    "scroll" => {
                        crate::perf::start(self.epoch, "scroll");
                        l.scroll_to(l.y + l.view.1 as f64 * arg.as_f64().unwrap_or_default());
                    }
                    "toggleFit" => {
                        crate::perf::start(self.epoch, "zoom");
                        self.zoom_burst.wait_until = None;
                        l.toggle_fit(i)
                    }
                    "rotateRight" | "rotateLeft" => {
                        l.rotate(name == "rotateRight");
                        if let Some(tab) = self.tabs.current_mut() {
                            tab.rotation = l.rotation;
                        }
                        self.cancel_all();
                        self.cache.clear_pixels();
                        self.errors.clear();
                        self.search.marks = Marks::default();
                        self.zoom_burst = ZoomBurst::default();
                        self.drag = Drag::None;
                        self.rail_current = None;
                    }
                    "zoomIn" | "zoomOut" | "zoomReset" => {
                        crate::perf::start(self.epoch, "zoom");
                        if matches!(name, "zoomIn" | "zoomOut") {
                            self.zoom_burst.input(Instant::now());
                        } else {
                            self.zoom_burst.wait_until = None;
                        }
                        let scale = match name {
                            "zoomIn" => Scale::Custom(l.factor * 0.75 * 1.2),
                            "zoomOut" => Scale::Custom(l.factor * 0.75 / 1.2),
                            _ => Scale::Custom(1.),
                        };
                        l.zoom(scale, pivot)
                    }
                    _ => {}
                }
            }
        }
    }
    pub(super) fn wheel(&mut self, e: &Wheel) -> bool {
        let columns = self.columns();
        if columns.translation_at(e.x) {
            return false;
        }
        self.identity.resume = None;
        self.image_copy.dismiss();
        if matches!(self.drag, Drag::Resize { .. }) {
            return true;
        }
        let rail = columns.left;
        if self.smooth_wheel
            && !e.precise
            && e.dx == 0.
            && e.dy.is_finite()
            && e.dy != 0.
            && !e.shift
            && !e.ctrl
            && matches!(self.drag, Drag::None)
        {
            let area = if e.x < rail {
                Some(glide::Area::Rail)
            } else if columns.right > 0. && e.x >= columns.end() {
                (self.panel == Panel::Search).then_some(glide::Area::Results)
            } else if self.layout.is_some()
                && !wheel_zooms(self.wheel_zoom, e.ctrl, e.alt, e.precise, e.notches_y)
            {
                Some(glide::Area::Page)
            } else {
                None
            };
            if let Some(area) = area {
                self.start_wheel(area, e.dy, e.notches_y.abs());
                return true;
            }
        }
        self.glide = None;
        if e.x < rail {
            self.rail_scroll = (self.rail_scroll + e.dy).clamp(0., self.rail_max());
        } else if columns.right > 0. && e.x >= columns.end() {
            if self.panel == Panel::Search {
                let scroll = (self.search.scroll + e.dy).clamp(0., self.results_max());
                self.search.scroll_to(scroll);
            }
        } else if let Some(l) = &mut self.layout {
            if wheel_zooms(
                self.wheel_zoom,
                e.ctrl,
                e.shift || e.alt,
                e.precise,
                e.notches_y,
            ) {
                crate::perf::start(self.epoch, "zoom");
                self.zoom_burst.input(Instant::now());
                l.zoom(wheel_scale(l.factor, e.notches_y), (e.x - rail, e.y))
            } else {
                crate::perf::start(self.epoch, "scroll");
                if e.shift {
                    scroll_pixels(l, e.dy + e.dx, 0.)
                } else {
                    scroll_pixels(l, e.dx, f64::from(e.dy))
                }
            }
        }
        if let Drag::Select { start, .. } = self.drag {
            self.select_to(start, self.mouse);
        }
        true
    }
    fn edge_speed(&self, y: f32) -> f32 {
        let Some(l) = &self.layout else { return 0. };
        if y < 26. && l.y > 0. {
            -(26. - y).min(48.)
        } else if y > l.view.1 - 26. && l.y < l.max_y() {
            (y - l.view.1 + 26.).min(48.)
        } else {
            0.
        }
    }
    fn schedule_selection_scroll(&mut self) {
        if !self.selection.scroll_timer && self.edge_speed(self.mouse.1) != 0. {
            self.selection.scroll_timer = true;
            self.cx.emit("selectionTimer", Value::Null);
        }
    }
    pub(super) fn cursor(&self, p: Point) -> Cursor {
        if self.layout.is_none() {
            return if self.show_open_status() && contains(self.open_button(), p) {
                Cursor::Pointer
            } else {
                Cursor::Default
            };
        }
        if self.active_divider(p.0).is_some() {
            return Cursor::EwResize;
        }
        if let Drag::Pan { until_alt_up, .. } = self.drag {
            return if until_alt_up {
                Cursor::Grab
            } else {
                Cursor::Grabbing
            };
        }
        if matches!(
            self.drag,
            Drag::Scroll(_) | Drag::Horizontal(_) | Drag::Rail(_) | Drag::Results(_)
        ) {
            return Cursor::Default;
        }
        if matches!(self.drag, Drag::Mark { .. }) {
            return Cursor::Pointer;
        }
        if p.0 < self.rail() {
            if p.0 >= self.rail() - RAIL_TRACK
                && self.rail_bar().is_some_and(|bar| contains(bar.track, p))
            {
                return Cursor::Default;
            }
            return Cursor::Pointer;
        }
        let columns = self.columns();
        if columns.right > 0. && p.0 >= columns.end() {
            return if self.result_at(p.1).is_some()
                && !self.results_bar().is_some_and(|bar| contains(bar.track, p))
            {
                Cursor::Pointer
            } else {
                Cursor::Default
            };
        }
        if self.in_gutter(p) {
            if matches!(self.drag, Drag::None)
                && self
                    .scroll_bar()
                    .is_some_and(|bar| self.search.marks.hit(&bar, p).is_some())
            {
                return Cursor::Pointer;
            }
            return Cursor::Default;
        }
        if self.alt_held && !matches!(self.drag, Drag::Select { .. }) {
            // The native view's reactive cursor supplies the hand.
            return Cursor::Auto;
        }
        if let Some((page, at)) = self.page_point(p) {
            #[cfg(feature = "pro")]
            if self.region.is_some() {
                return Cursor::Crosshair;
            }
            let selecting = matches!(self.drag, Drag::Select { .. }) && self.selection.started();
            page_cursor(self.cache.links(page), at, selecting, self.web_links)
        } else {
            Cursor::Default
        }
    }
    // Mouse movement uses the synchronous native cursor above. A style
    // change also makes NSH re-check a stationary pointer when the document
    // scrolls beneath it or the worker delivers the first image.
    pub(super) fn sync_link_hover(&mut self) {
        let hover = self.layout.is_some()
            && self.mouse.0 >= self.rail()
            && self.mouse.0 < self.columns().document_end()
            && matches!(self.cursor(self.mouse), Cursor::Pointer);
        if self.link_hover != hover {
            self.link_hover = hover;
            self.cx.emit("linkHover", json!(hover));
        }
        let url = if hover
            && self.show_link_preview
            && !self.in_gutter(self.mouse)
            && let Some((page, at)) = self.page_point(self.mouse)
        {
            link_at(self.cache.links(page), at, self.web_links).and_then(|link| link.url.as_ref())
        } else {
            None
        };
        if self.hover_url.as_ref() != url {
            self.hover_url = url.cloned();
            self.cx.redraw();
        }
    }
    fn page_point(&self, p: Point) -> Option<(usize, Point)> {
        let l = self.layout.as_ref()?;
        let local = (p.0 - self.rail(), p.1);
        if !(0.0..l.view.0).contains(&local.0) || !(0.0..l.view.1).contains(&local.1) {
            return None;
        }
        let page = l.page_at(l.y + p.1 as f64);
        contains(l.rect(page), local).then(|| (page, l.at(page, local)))
    }
    fn cancel_resize(&mut self) {
        if matches!(self.drag, Drag::Resize { .. }) {
            self.drag = Drag::None;
            self.zoom_burst.wait_until = None;
        }
    }
    fn save_width(&mut self, side: Side, width: f32) {
        let (preference, event) = match side {
            Side::Left => (&mut self.preferred_rail, "sidebarWidth"),
            Side::Right => (&mut self.preferred_panel, "panelWidth"),
        };
        if *preference != width {
            *preference = width;
            if side == Side::Right {
                self.default_panel = width;
            }
            self.cx.emit(event, json!(width as u32));
        }
    }
    pub(super) fn pointer(&mut self, e: &Pointer) -> bool {
        if matches!(e.kind, PointerKind::Down) {
            self.glide = None;
        }
        let pos = (e.x, e.y);
        let old = self.mouse;
        self.mouse = pos;
        self.outline_hover = matches!(e.kind, PointerKind::Move);
        let columns = self.columns();
        let rail = columns.left;
        match e.kind {
            PointerKind::Leave => {
                // Leave carries a sentinel. Captured moves keep reporting the
                // real drag position even outside the viewport.
                #[cfg(feature = "pro")]
                if matches!(self.drag, Drag::Region { .. }) {
                    self.mouse = old;
                    return true;
                }
                self.mouse = if matches!(self.drag, Drag::Select { .. }) {
                    old
                } else {
                    (-1., -1.)
                };
                return true;
            }
            PointerKind::Cancel => {
                #[cfg(feature = "pro")]
                self.cancel_region();
                self.cancel_resize();
                self.drag = Drag::None;
                self.mouse = (-1., -1.);
            }
            PointerKind::Down => {
                if columns.translation_at(e.x) {
                    return false;
                }
                self.identity.resume = None;
                self.image_copy.dismiss();
                self.drag = Drag::None;
                if self.layout.is_none() {
                    if self.show_open_status() && contains(self.open_button(), pos) {
                        if self.can_retry_renderer() {
                            self.restart_renderer(true);
                        } else {
                            self.cx.emit("pick", Value::Null)
                        }
                    }
                    return true;
                }
                if let Some(side) = columns.divider(e.x) {
                    if e.clicks == 2 {
                        self.save_width(side, side.default_width());
                    } else {
                        self.drag = Drag::Resize {
                            side,
                            grab: side.distance(e.x, self.size.0) - columns.width(side),
                            width: columns.width(side),
                        };
                    }
                    return true;
                }
                if e.x < rail {
                    if let Some(bar) = self.rail_bar()
                        && contains(bar.track, pos)
                    {
                        self.drag = Drag::Rail(bar.grab(e.y));
                        self.drag_to(pos);
                    } else {
                        self.rail_click(e.x, e.y);
                    }
                    return true;
                }
                if columns.right > 0. && e.x >= columns.end() {
                    if self.panel != Panel::Search {
                        return true;
                    }
                    if let Some(bar) = self.results_bar()
                        && contains(bar.track, pos)
                    {
                        self.drag = Drag::Results(bar.grab(e.y));
                        self.drag_to(pos);
                    } else if let Some(hit) = self.result_at(e.y) {
                        self.search.index = hit;
                        self.show_hit(0);
                    }
                    return true;
                }
                if let Some(bar) = self.scroll_bar()
                    && contains(bar.track, pos)
                {
                    let grab = bar.grab(e.y);
                    if let Some(index) = self.search.marks.hit(&bar, pos) {
                        // The active mark can run across the thumb. A click
                        // commits on release, a drag keeps the original grab.
                        self.drag = Drag::Mark {
                            token: self.search.token,
                            index,
                            origin: pos,
                            grab,
                        };
                    } else {
                        self.drag = Drag::Scroll(grab);
                        self.drag_to(pos);
                    }
                } else if let Some(bar) = self.horizontal_bar()
                    && contains(bar.track, pos)
                {
                    self.drag = Drag::Horizontal(bar.grab(e.x));
                    self.drag_to(pos);
                } else if !self.in_gutter(pos) {
                    let hand = alt_pan(e.alt, e.ctrl);
                    if !hand {
                        #[cfg(feature = "pro")]
                        if self.region.is_some()
                            && let Some((page, start)) = self.page_point(pos)
                        {
                            self.drag = Drag::Region { page, start };
                            return true;
                        }
                        self.clear_selection();
                        if matches!(e.clicks, 2 | 3)
                            && let Some((page, at)) = self.page_point(pos)
                        {
                            self.select_text_at(page, at, e.clicks == 3);
                            return true;
                        }
                    }
                    self.drag = Drag::document(pos, self.page_point(pos), hand);
                    if let Drag::Select { page, .. } = self.drag {
                        self.prepare_selection(page);
                    }
                }
            }
            PointerKind::Move => {
                if let Drag::Mark { origin, grab, .. } = self.drag {
                    if (e.y - origin.1).abs() < 3. {
                        return false;
                    }
                    self.drag = Drag::Scroll(grab);
                }
                if matches!(self.drag, Drag::None) {
                    return self.layout.is_none()
                        || (rail > 0.
                            && (old.0 <= rail + SPLITTER_OUTER || e.x <= rail + SPLITTER_OUTER))
                        || (columns.right > 0. && old.0.max(e.x) >= columns.end() - SCROLL_INSET)
                        || self.gutter_axes(old) != self.gutter_axes(pos);
                }
                if let Drag::Select { start, origin, .. } = self.drag {
                    if !self.selection.started()
                        && (origin.0 - e.x).abs() + (origin.1 - e.y).abs() < 3.
                    {
                        return false;
                    }
                    self.schedule_selection_scroll();
                    return self.select_to(start, pos);
                }
                self.drag_to(pos);
                // No redraw while the pointer keeps travelling past a width limit.
                return !matches!(self.drag, Drag::Resize { .. }) || self.columns() != columns;
            }
            PointerKind::Up => {
                #[cfg(feature = "pro")]
                if let Drag::Region { page, start } = self.drag {
                    self.finish_region(page, start, (e.x - rail, e.y));
                    return true;
                }
                if let Drag::Mark {
                    token,
                    index,
                    origin,
                    ..
                } = self.drag
                {
                    self.drag = Drag::None;
                    if (e.y - origin.1).abs() < 3.
                        && self
                            .scroll_bar()
                            .is_some_and(|bar| contains(bar.track, pos))
                    {
                        self.jump_to_mark(token, index);
                    }
                    return true;
                }
                if let Drag::Resize { side, grab, .. } = self.drag {
                    let width = self.resize_width(side, e.x, grab);
                    self.cancel_resize();
                    // Clicking a clamped divider must not replace the saved wider setting.
                    if width != self.columns().width(side) {
                        self.save_width(side, width);
                    }
                    return true;
                }
                if let Drag::Select {
                    page,
                    start,
                    origin,
                } = self.drag
                {
                    if !self.selection.started()
                        && (origin.0 - e.x).abs() + (origin.1 - e.y).abs() < 3.
                    {
                        if columns.translation_at(e.x) {
                            self.drag = Drag::None;
                            return true;
                        }
                        self.clear_selection();
                        let links = self.cache.links(page);
                        if let Some(url) =
                            link_at(links, start, self.web_links).and_then(|l| l.url.as_ref())
                        {
                            if let Some((end_page, end)) = self.page_point(pos)
                                && page == end_page
                                && !self.in_gutter(pos)
                                && link_at(links, end, self.web_links).and_then(|l| l.url.as_ref())
                                    == Some(url)
                            {
                                self.cx.emit("openWebLink", json!(url.as_str()));
                            }
                        } else {
                            self.send(Request::Link { page, at: start })
                        }
                    } else {
                        self.select_to(start, pos);
                    }
                }
                self.drag = Drag::None;
            }
            #[cfg(windows)]
            _ => {}
        }
        true
    }
    fn drag_to(&mut self, (x, y): Point) {
        match self.drag {
            Drag::Resize { side, grab, .. } => {
                let width = self.resize_width(side, x, grab);
                if width != self.columns().width(side) {
                    self.drag = Drag::Resize { side, grab, width };
                    // Reuse the scaled preview during a drag and render sharply
                    // on a pause or immediately on release.
                    self.zoom_burst.wait_until = Some(Instant::now() + Duration::from_millis(65));
                }
            }
            Drag::Results(grab) => {
                if let Some(bar) = self.results_bar() {
                    self.search
                        .scroll_to(bar.fraction(y, grab) * self.results_max());
                }
            }
            Drag::Rail(grab) => {
                if let Some(bar) = self.rail_bar() {
                    self.rail_scroll = bar.fraction(y, grab) * self.rail_max();
                }
            }
            Drag::Scroll(grab) => {
                if let Some(bar) = self.scroll_bar()
                    && let Some(l) = &mut self.layout
                {
                    l.scroll_to(f64::from(bar.fraction(y, grab)) * l.max_y());
                }
            }
            Drag::Horizontal(grab) => {
                if let Some(bar) = self.horizontal_bar()
                    && let Some(l) = &mut self.layout
                {
                    l.x = (bar.fraction(x, grab) * 2. - 1.) * l.max_x()
                }
            }
            Drag::Pan { .. } => {
                if let Some(l) = &mut self.layout {
                    #[cfg(target_os = "linux")]
                    let alt_still_down = || self.alt_held;
                    self.drag.pan_to(l, (x, y), alt_still_down);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(feature = "pro")]
    fn translation_gestures_accept_both_axes_and_legacy_vertical_pixels() {
        let pan = |arg| parallel_delta("parallelPan", &arg);
        assert_eq!(pan(json!(-1.25)), Some((0., -1.25)));
        assert_eq!(pan(json!([3.5, -0.25])), Some((3.5, -0.25)));
        assert_eq!(pan(json!([-20., 0.])), Some((-20., 0.)));
        for invalid in [
            json!(null),
            json!([2]),
            json!([0, 0]),
            json!([1, 2, 3]),
            json!(["x", 2]),
        ] {
            assert_eq!(pan(invalid), None);
        }
        assert_eq!(parallel_delta("parallelZoom", &json!([0, 2])), None);
    }

    #[test]
    fn forwarded_vertical_pixels_cross_pages_without_horizontal_drift() {
        let mut l = Layout::new(3, (600., 900.));
        l.scale = Scale::Custom(0.75);
        l.resize((420., 700.));
        l.x = 42.;
        l.y = l.top(1) - f64::from(l.view.1 * 0.32) - 1.;
        let start = l.y;
        assert_eq!(l.current(), 0);
        scroll_pixels(&mut l, 0., 1.25);
        assert_eq!(l.current(), 1);
        assert_eq!(l.y, start + 1.25);
        scroll_pixels(&mut l, 0., -2.);
        assert_eq!(l.current(), 0);
        scroll_pixels(&mut l, 0., 1e7);
        assert_eq!(l.y, l.max_y());
        scroll_pixels(&mut l, 0., -1e7);
        assert_eq!((l.x, l.y), (42., 0.));
    }

    #[test]
    fn wheel_zoom_accepts_fractional_steps_and_reverses_the_same_delta() {
        let mut l = Layout::new(4, (600., 900.));
        l.scale = Scale::Custom(1.);
        l.resize((420., 700.));
        l.y = l.top(2);
        let pivot = (l.view.0 * 0.5, l.view.1 * 0.5);
        let point = l.at(2, pivot);
        let original = l.factor;
        l.zoom(wheel_scale(l.factor, -0.5), pivot);
        assert!((l.factor - original * 1.15f32.sqrt()).abs() < 1e-5);
        l.zoom(wheel_scale(l.factor, 0.5), pivot);
        assert!((l.factor - original).abs() < 1e-5);
        assert!((point.1 - l.at(2, pivot).1).abs() < 1e-5);
    }

    #[test]
    fn wheel_setting_only_changes_plain_vertical_mouse_input() {
        assert!(wheel_zooms(true, false, false, false, -1.));
        assert!(wheel_zooms(true, false, false, false, 1.));
        assert!(!wheel_zooms(false, false, false, false, 1.));
        assert!(!wheel_zooms(true, false, false, true, 0.2));
        assert!(!wheel_zooms(true, false, true, false, 1.));
        assert!(!wheel_zooms(true, false, false, false, 0.));
        for enabled in [false, true] {
            assert!(wheel_zooms(enabled, true, false, true, 0.3));
            assert!(wheel_zooms(enabled, true, false, false, -1.));
        }
    }

    #[test]
    fn disabling_web_links_keeps_internal_links_and_cached_targets() {
        let links = [
            PageLink {
                bounds: (0.1, 0.2, 0.8, 0.04),
                url: crate::web_url::WebUrl::parse("https://example.org/"),
            },
            PageLink {
                bounds: (0.1, 0.3, 0.8, 0.04),
                url: None,
            },
        ];
        let web = (0.5, 0.22);
        let internal = (0.5, 0.32);
        assert_eq!(web_target(&links, web), Some("https://example.org/"));
        assert!(link_at(&links, web, false).is_none());
        assert!(matches!(
            page_cursor(&links, web, false, false),
            Cursor::Text
        ));
        assert!(matches!(
            page_cursor(&links, internal, false, false),
            Cursor::Pointer
        ));
        assert_eq!(web_target(&links, web), Some("https://example.org/"));
    }

    #[test]
    fn link_hover_leaves_gaps_and_text_selection_alone() {
        let links = [(0.1, 0.2, 0.8, 0.04), (0.1, 0.25, 0.8, 0.04)]
            .map(|bounds| PageLink { bounds, url: None });
        for x in [0.15, 0.5, 0.85] {
            assert!(matches!(
                page_cursor(&links, (x, 0.22), false, true),
                Cursor::Pointer
            ));
            assert!(matches!(
                page_cursor(&links, (x, 0.22), true, true),
                Cursor::Text
            ));
            assert!(matches!(
                page_cursor(&links, (x, 0.245), false, true),
                Cursor::Text
            ));
        }
        assert!(matches!(
            page_cursor(&[], (0.5, 0.22), false, true),
            Cursor::Text
        ));
    }

    fn web_target(links: &[PageLink], at: Point) -> Option<&str> {
        let url = link_at(links, at, true).and_then(|l| l.url.as_ref());
        assert_eq!(
            matches!(page_cursor(links, at, false, true), Cursor::Pointer),
            url.is_some()
        );
        assert!(matches!(page_cursor(links, at, true, true), Cursor::Text));
        url.map(|u| u.as_str())
    }

    #[test]
    #[ignore = "Local PDFium and scripts/make-sample.py"]
    fn rotation_maps_pdfium_tiles_and_link_hits_even_on_pre_rotated_pages() {
        let _exclusive = crate::pdfium::ENGINE_TEST.lock().unwrap();
        let engine = crate::pdfium::Engine::new().unwrap();
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/samples/web-links.pdf");
        let doc = engine.open(&path, None).unwrap();
        for page in [0, 1] {
            let links = doc.text_links(page);
            let link = links.iter().find(|l| l.url.is_some()).unwrap();
            for rotation in 0..4 {
                let mut layout = Layout::oriented(1, doc.size(page).unwrap(), rotation);
                layout.resize((1200., 1200.));
                let (w, h) = layout.pages[0];
                let (x, y, a, b) = layout.display_rect(link.bounds);
                let tile = (
                    (x * w) as u32,
                    (y * h) as u32,
                    (a * w) as u32,
                    (b * h) as u32,
                );
                let pixels = doc
                    .render_cancellable(
                        page,
                        (w as u32, h as u32),
                        tile,
                        rotation,
                        &AtomicBool::new(false),
                        None,
                    )
                    .unwrap();
                let ink = pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|p| p[2] < 220)
                    .count();
                assert!(
                    ink > 30,
                    "page {page} rotation {rotation} tile {tile:?} ink {ink}"
                );
                let (left, top, width, height) = layout.rect(0);
                let xy = (left + width * (x + a * 0.5), top + height * (y + b * 0.5));
                assert_eq!(
                    web_target(&links, layout.at(0, xy)),
                    link.url.as_ref().map(|u| u.as_str())
                );
            }
        }
    }

    #[test]
    #[ignore = "Local PDFium and scripts/make-sample.py"]
    fn explicit_web_links_take_priority_over_detected_text() {
        let _exclusive = crate::pdfium::ENGINE_TEST.lock().unwrap();
        let engine = crate::pdfium::Engine::new().unwrap();
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/samples/web-links.pdf");
        let doc = engine.open(&path, None).unwrap();
        let mut links = vec![];
        doc.render_cancellable(
            0,
            (612, 792),
            (0, 0, 612, 792),
            0,
            &AtomicBool::new(false),
            Some(&mut links),
        )
        .unwrap();
        assert_eq!(links.len(), 1);
        assert_eq!(
            web_target(&links, (0.22, 0.137)),
            Some("https://example.com/target?q=leaf&lang=zh#section")
        );
        links.extend(doc.text_links(0));
        assert_eq!(links.len(), 4);
        assert_eq!(
            web_target(&links, (0.22, 0.238)),
            Some("https://example.org/plain")
        );
        assert_eq!(
            web_target(&links, (0.22, 0.339)),
            Some("http://www.example.net/help")
        );
        assert_eq!(
            web_target(&links, (0.22, 0.541)),
            Some("https://example.org/guide")
        );
        // Blocked annotation, gap between lines, and text after a Chinese comma.
        for at in [(0.22, 0.440), (0.22, 0.18), (0.51, 0.541)] {
            assert_eq!(web_target(&links, at), None);
        }
        assert_eq!(
            web_target(&doc.text_links(1), (0.725, 0.212)),
            Some("https://example.org/rotated")
        );
    }

    #[test]
    #[ignore = "Local PDFium and scripts/make-sample.py"]
    fn mail_links_use_exact_source_rectangles_and_obey_privacy() {
        let _exclusive = crate::pdfium::ENGINE_TEST.lock().unwrap();
        let engine = crate::pdfium::Engine::new().unwrap();
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/samples/web-links.pdf");
        let doc = engine.open(&path, None).unwrap();
        let mut links = vec![];
        doc.render_cancellable(
            2,
            (612, 792),
            (0, 0, 612, 792),
            0,
            &AtomicBool::new(false),
            Some(&mut links),
        )
        .unwrap();
        links.extend(doc.text_links(2));
        assert_eq!(
            web_target(&links, (0.22, 0.137)),
            Some("mailto:help@example.org?subject=PDF")
        );
        assert_eq!(
            web_target(&links, (0.22, 0.238)),
            Some("mailto:team+docs@example.org")
        );
        assert_eq!(web_target(&links, (0.13, 0.238)), None);
        assert_eq!(web_target(&links, (0.22, 0.339)), None);
        assert!(link_at(&links, (0.22, 0.238), false).is_none());
    }

    #[test]
    #[ignore = "Optional local Santak G7 manual, page 5"]
    fn santak_manual_uri_works_across_the_entire_line() {
        let Some(path) = std::env::var_os("LEAF_TEST_SANTAK") else {
            return;
        };
        let _exclusive = crate::pdfium::ENGINE_TEST.lock().unwrap();
        let engine = crate::pdfium::Engine::new().unwrap();
        let doc = engine.open(Path::new(&path), None).unwrap();
        let mut links = vec![];
        doc.render_cancellable(
            4,
            (1488, 2112),
            (200, 250, 400, 200),
            0,
            &AtomicBool::new(false),
            Some(&mut links),
        )
        .unwrap();
        assert_eq!(links.len(), 1);
        assert!(doc.text_links(4).is_empty());
        for x in [0.175, 0.456, 0.738] {
            assert_eq!(
                web_target(&links, (x, 0.15)),
                Some("https://www.santak.com.cn/page/santak-downloads.html")
            );
        }
        for at in [(0.155, 0.15), (0.755, 0.15), (0.456, 0.17)] {
            assert_eq!(web_target(&links, at), None);
        }
    }

    #[test]
    #[ignore = "Optional local WinpowerG2 manual, page 4"]
    fn winpower_contents_cursor_matches_pdfium_clicks() {
        let Some(path) = std::env::var_os("LEAF_TEST_WINPOWER") else {
            return;
        };
        let _exclusive = crate::pdfium::ENGINE_TEST.lock().unwrap();
        let engine = crate::pdfium::Engine::new().unwrap();
        let doc = engine.open(Path::new(&path), None).unwrap();
        let mut links = Vec::new();
        // A partial tile must still provide the entire page in normalized coordinates.
        doc.render_cancellable(
            3,
            (1119, 1583),
            (30, 600, 400, 256),
            0,
            &AtomicBool::new(false),
            Some(&mut links),
        )
        .unwrap();
        assert_eq!(links.len(), 29);
        for link in &links {
            assert!(link.url.is_none());
            let (x, y, w, h) = link.bounds;
            let at = (x + w * 0.5, y + h * 0.5);
            assert!(matches!(
                page_cursor(&links, at, false, true),
                Cursor::Pointer
            ));
            assert!(doc.link(3, at).is_some());
        }
        // License 管理, its leader dots and the page number all jump to 110.
        for x in [0.21, 0.31, 0.64, 0.885] {
            let at = (x, 0.5385);
            assert!(matches!(
                page_cursor(&links, at, false, true),
                Cursor::Pointer
            ));
            assert_eq!(doc.link(3, at), Some(109));
        }
        for at in [(0.1, 0.5385), (0.31, 0.5513), (0.95, 0.5385)] {
            assert!(matches!(page_cursor(&links, at, false, true), Cursor::Text));
            assert_eq!(doc.link(3, at), None);
        }
    }

    #[test]
    fn only_alt_overrides_page_selection() {
        let page = Some((2, (0.2, 0.3)));
        for (alt, ctrl) in [(false, false), (false, true), (true, true)] {
            let drag = Drag::document((60., 50.), page, alt_pan(alt, ctrl));
            assert!(matches!(drag, Drag::Select { page: 2, .. }));
        }
        let drag = Drag::document((60., 50.), page, alt_pan(true, false));
        assert!(matches!(
            drag,
            Drag::Pan {
                until_alt_up: true,
                ..
            }
        ));
    }

    #[test]
    fn releasing_alt_stops_both_axes_without_starting_a_selection() {
        let mut layout = Layout::new(2, (600., 800.));
        layout.view = (400., 400.);
        let mut drag = Drag::document((180., 100.), Some((0, (0.2, 0.1))), true);
        drag.pan_to(&mut layout, (120., 60.), || true);
        drag.pan_to(&mut layout, (130., 40.), || true);
        assert_eq!((layout.x, layout.y), (50., 60.));
        drag.pan_to(&mut layout, (100., 10.), || false);
        assert!(matches!(drag, Drag::None));
        drag.pan_to(&mut layout, (90., 0.), || true);
        assert_eq!((layout.x, layout.y), (50., 60.));
    }

    #[test]
    fn dragging_the_margin_without_alt_still_pans_and_clamps() {
        let mut layout = Layout::new(2, (600., 800.));
        layout.view = (400., 400.);
        let mut drag = Drag::document((10., 20.), None, false);
        drag.pan_to(&mut layout, (500., 0.), || panic!("unexpected key query"));
        assert_eq!((layout.x, layout.y), (-layout.max_x(), 20.));
    }
}
