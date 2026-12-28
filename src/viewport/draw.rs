use super::*;
use crate::typography::{BODY, CONTROL};
use std::borrow::Cow;

fn label(locale: Locale, key: &'static str) -> Cow<'static, str> {
    TRANSLATIONS
        .lookup(locale.language(), key)
        .unwrap_or(Cow::Borrowed(key))
}

fn error_text(locale: Locale, error: &PdfError) -> Cow<'static, str> {
    TRANSLATIONS
        .translate(
            locale.as_str(),
            error.key(),
            &[("detail", error.detail().into())],
        )
        .into()
}

fn paper(c: &Canvas, (x, y, w, h): Rect) {
    c.tint((x - 1., y, w + 2., h + 3.), 0x0c1426, 0.07);
    c.tint((x - 2., y + 2., w + 4., h + 2.), 0x0c1426, 0.04);
    c.fill((x, y, w, h), 0xffffff);
}

impl Reader {
    fn tone(&self, light: u32, dark: u32) -> u32 {
        if self.dark { dark } else { light }
    }
    pub(super) fn open_button(&self) -> Rect {
        let columns = self.columns();
        (
            (columns.left + columns.document_end()) * 0.5 - 78.,
            self.size.1 * 0.48 + 20.,
            156.,
            42.,
        )
    }
    fn thumb_slot(&self) -> ThumbSlot {
        ThumbSlot::new(
            self.rail(),
            self.layout.as_ref().map_or(1., |l| l.max_aspect),
        )
    }
    pub(super) fn row_height(&self) -> f32 {
        if self.sidebar.chapters {
            ENTRY
        } else {
            self.thumb_slot().row()
        }
    }
    pub(super) fn rail_max(&self) -> f32 {
        let n = if self.sidebar.chapters {
            self.outline.visible.len()
        } else {
            self.layout.as_ref().map_or(0, |l| l.pages.len())
        };
        (n as f32 * self.row_height() + self.list_top() - self.size.1).max(0.)
    }
    pub(super) fn draw(&mut self, c: &mut Canvas) {
        self.switching.dpi = c.dpi;
        // Bound UI work even if a search produces a result for every page.
        for n in 0..16 {
            let Some((_, rx)) = &self.worker else { break };
            let Ok(reply) = rx.try_recv() else { break };
            if n == 15 {
                self.cx.redraw();
            }
            // Batch opens may succeed after another tab becomes active.
            // Only their history notification may cross the epoch boundary.
            if let Some(path) = recent_open(&mut self.tabs, &reply) {
                self.cx.emit("recentOpen", json!(path));
            }
            if reply.epoch == self.epoch {
                self.receive(reply.event, c)
            }
        }
        let (w, h) = self.size;
        let rail = self.rail();
        #[cfg(feature = "pro")]
        if self.region.is_some() && self.columns().right == 0. {
            self.cancel_region();
        }
        let area = self.area();
        c.fill((0., 0., w, h), self.tone(0xe9ecf1, 0x17191e));
        self.resize_document(area);
        let Some(l) = self.layout.as_ref() else {
            self.draw_rail(c, &mut Vec::new(), 0);
            if self.columns().right > 0. {
                self.draw_panel(c);
            }
            if self.show_open_status() {
                self.document_status(c);
            }
            return;
        };
        let mut needed = l.tiles(c.dpi);
        let current = l.current();
        let mut drawn = 0;
        let mut previews = true;
        c.clip((rail, 0., area.0, area.1));
        for group in needed.chunk_by(|a, b| a.page == b.page) {
            let t = &group[0];
            let (mut x, y, w, h) = l.rect(t.page);
            x += rail;
            let bounds = (x, y, w, h);
            paper(c, bounds);
            if group.iter().any(|tile| !self.cache.has(tile)) {
                previews &=
                    self.cache
                        .preview(c, t.page, t.full, bounds, (rail, 0., area.0, area.1));
            }
            for tile in group {
                let target = tile.destination(bounds);
                if let Some(bmp) = self.cache.get(tile) {
                    c.image(target, bmp);
                    drawn += 1;
                } else if let Some(err) = self.errors.get(tile) {
                    c.text(
                        &error_text(self.locale, err),
                        (target.0, target.1, target.2, 54.),
                        0x9f3533,
                        14,
                        true,
                    );
                }
            }
        }
        let visible = needed.len();
        for request in self.selection.visible_middle(&needed) {
            if let Some((tx, _)) = &self.worker {
                let _ = tx.send(request);
            }
        }
        #[cfg(feature = "bench-stages")]
        crate::perf::first_frame(self.epoch, visible, drawn, previews);
        crate::perf::drawn(self.epoch, current, l.factor * 75., drawn, visible);
        let mut last = None;
        for t in &needed {
            if last == Some(t.page) {
                continue;
            }
            last = Some(t.page);
            let (x, y, w, h) = l.rect(t.page);
            let map = |r| {
                let (u, v, a, b) = l.display_rect(r);
                (rail + x + w * u, y + h * v, a * w, b * h)
            };
            let highlight = |r, color| {
                let bounds @ (left, top, width, height) = map(r);
                if top < area.1 && top + height > 0. && left < rail + area.0 && left + width > rail
                {
                    c.tint(bounds, color, 0.43);
                }
            };
            for i in self.search.page_hits(t.page) {
                let color = if i == self.search.index {
                    0xff8200
                } else {
                    0xffdb13
                };
                highlight(self.search.hits[i].1, color);
                if let Some(rest) = self.search.tails.get(&i) {
                    for &r in rest {
                        highlight(r, color);
                    }
                }
            }
            #[cfg(feature = "pro")]
            if let Some((page, rects)) = &self.selection.passage
                && *page == t.page
            {
                for &r in rects {
                    highlight(r, 0xff8200);
                }
            }
            #[cfg(feature = "pro")]
            match self.parallel_marks(t.page, l) {
                parallel::Overlay::Marker(r) => c.fill(map(r), 0xf59e0b),
                parallel::Overlay::Text(rects) => {
                    for &r in rects {
                        c.tint(map(r), 0x4285fa, 0.34);
                    }
                }
            }
            for &r in self.selection.highlights(t.page) {
                c.tint(map(r), 0x4285fa, 0.34)
            }
            #[cfg(feature = "pro")]
            if let Drag::Region { page, start } = self.drag
                && page == t.page
                && let Some(rect) =
                    region::bounds(l, page, start, (self.mouse.0 - rail, self.mouse.1))
            {
                let (x, y, w, h) = map(rect);
                c.tint((x, y, w, h), 0x4285fa, 0.16);
                for edge in [
                    (x, y, w, 1.5),
                    (x, y + h - 1.5, w, 1.5),
                    (x, y, 1.5, h),
                    (x + w - 1.5, y, 1.5, h),
                ] {
                    c.fill(edge, 0x2672d9);
                }
            }
        }
        c.end_clip();
        #[cfg(feature = "pro")]
        if self.parallel_split {
            let origin = self.columns().document_end();
            c.clip((origin, 0., area.0, area.1));
            for &(_, (x, y, w, h)) in self.parallel_frames.collect(l, &needed) {
                paper(c, (origin + x, y, w, h));
            }
            c.end_clip();
        }
        let next = needed.last().map(|t| t.page + 1);
        self.draw_rail(c, &mut needed, current);
        if self.columns().right > 0. {
            self.draw_panel(c);
        }
        // Queue at most one cheap, ordinary page after every visible item.
        // No prefetch on posters, or while searching a large document.
        if let Some(i) = next
            && let Some(layout) = self.layout.as_ref()
            && let Some(&(w, h)) = layout.pages.get(i)
            && (self.search.query.is_empty() || self.search.done)
            && layout.near_next_page(i)
        {
            let full = (
                (w * layout.factor * c.dpi).round().max(1.) as u32,
                (h * layout.factor * c.dpi).round().max(1.) as u32,
            );
            if u64::from(full.0) * u64::from(full.1) <= 1_048_576 && full.0.max(full.1) <= 8192 {
                let t = Tile {
                    page: i,
                    rotation: layout.rotation,
                    full,
                    region: (0, 0, full.0, full.1),
                    thumb: false,
                };
                self.cache.get(&t);
                needed.push(t);
            }
        }
        self.draw_scrollbars(c);
        if let Some(url) = &self.hover_url {
            // Keep the target visible without covering the link under the mouse.
            let width = (url.as_str().len() as f32 * 6.6 + 18.).min(area.0 - 12.);
            let x = rail + 6.;
            let y = if self.mouse.1 >= area.1 - 36. {
                6.
            } else {
                area.1 - 30.
            };
            if width > 32. && area.1 >= 72. {
                c.round((x, y, width, 24.), 6., self.tone(0xc4c8d0, 0x494e58));
                c.round(
                    (x + 1., y + 1., width - 2., 22.),
                    5.,
                    self.tone(0xf3f4f6, 0x292c32),
                );
                c.text(
                    url.as_str(),
                    (x + 8., y, width - 16., 24.),
                    self.tone(0x252932, 0xe5e7eb),
                    CONTROL as u32,
                    false,
                );
            }
        }
        if let Some(layout) = &self.layout
            && self.cache.trim(
                layout,
                c.dpi,
                &needed[..visible],
                rail > 0. && !self.sidebar.chapters,
                drawn == visible,
            )
        {
            self.plan_trim();
        }
        // Never hold back a page that has no preview. Only one timer is
        // outstanding, even during high-frequency wheel/pinch input.
        let wait_body = previews && drawn < visible;
        let wait_thumbs = matches!(self.drag, Drag::Resize { .. }) && !self.sidebar.chapters;
        if (wait_body || wait_thumbs)
            && let Some(wait) = self.zoom_burst.remaining(Instant::now())
        {
            if !self.zoom_burst.timer_pending {
                self.zoom_burst.timer_pending = true;
                self.cx.emit("zoomTimer", json!(wait.as_millis() + 1));
            }
            if wait_body {
                self.cancel_all();
                return;
            }
            // Fixed zoom can leave the body fully rendered during a drag.
            // Coalesce thumbnail work independently until a pause or release.
            needed.retain(|tile| !tile.thumb);
        }
        self.schedule(&needed);
    }

    fn draw_thumb(&self, c: &Canvas, bar: &Bar, dragging: bool, sidebar: bool) {
        let color = if dragging {
            self.tone(0x697284, 0xb7bdc8)
        } else if matches!(self.drag, Drag::None)
            && contains(bar.track, self.mouse)
            && self.active_divider(self.mouse.0).is_none()
        {
            self.tone(0x858d9c, 0xa0a7b3)
        } else if sidebar {
            self.tone(0xc3cad5, 0x555b68)
        } else {
            self.tone(0xabb2bd, 0x858b96)
        };
        c.round(bar.thumb, bar.thumb.2.min(bar.thumb.3) * 0.5, color);
    }

    fn draw_scrollbars(&mut self, c: &Canvas) {
        let track = self.tone(0xf3f4f6, 0x292c32);
        let vertical = self.scroll_bar();
        let horizontal = self.horizontal_bar();
        if let Some(bar) = vertical {
            c.fill(bar.track, track);
            let current = self
                .layout
                .as_ref()
                .and_then(|layout| self.search.draw_marks(c, layout, &bar, self.dark));
            if current.is_some() {
                // Keep the thumb legible over a long band, even at rest.
                let (x, y, w, h) = bar.thumb;
                let edge = 1. / c.dpi;
                c.round(
                    (x - edge, y - edge, w + 2. * edge, h + 2. * edge),
                    w * 0.5 + edge,
                    track,
                );
            }
            self.draw_thumb(c, &bar, matches!(self.drag, Drag::Scroll(_)), false);
            if let Some(line) = current {
                c.fill(line, self.tone(0xd64e00, 0xff802e));
            }
        }
        if let Some(bar) = horizontal {
            c.fill(bar.track, track);
            self.draw_thumb(c, &bar, matches!(self.drag, Drag::Horizontal(_)), false);
            if let Some(v) = vertical {
                c.fill((v.track.0, bar.track.1, SCROLL_TRACK, SCROLL_TRACK), track);
            }
        }
    }
    fn schedule(&mut self, needed: &[Tile]) {
        self.pending.retain(|tile, cancel| {
            let keep = needed.contains(tile);
            if !keep {
                cancel.store(true, Ordering::Relaxed)
            }
            keep
        });
        self.errors.retain(|k, _| needed.contains(k));
        for &tile in needed {
            if self.pending.len() >= 2 {
                break;
            }
            if self.cache.has(&tile)
                || self.errors.contains_key(&tile)
                || self.pending.contains_key(&tile)
            {
                continue;
            }
            let cancel = Arc::new(AtomicBool::new(false));
            self.pending.insert(tile, cancel.clone());
            self.send(Request::Render {
                tile,
                cancel,
                read_links: self.cache.needs_links(&tile),
            })
        }
    }
    fn document_status(&self, c: &mut Canvas) {
        let columns = self.columns();
        let (x, w, h) = (columns.left, columns.document_width(), self.size.1);
        let center = h * 0.48;
        let (title, message) = match &self.open_error {
            Some(error) => ("reader.failed", error_text(self.locale, error)),
            None => ("reader.loading", label(self.locale, "reader.opening")),
        };
        let ink = self.tone(0x22304a, 0xe5eaf7);
        let dim = self.tone(0x59647a, 0xb6c0d4);
        c.text(
            &label(self.locale, title),
            (x + 12., center - 84., w - 24., 48.),
            ink,
            27,
            true,
        );
        c.text(
            &message,
            (x + 12., center - 33., w - 24., 32.),
            dim,
            14,
            true,
        );
        let button = self.open_button();
        c.round(
            button,
            21.,
            if contains(button, self.mouse) {
                0x3246af
            } else {
                0x4056c5
            },
        );
        c.text(
            &label(
                self.locale,
                if self.can_retry_renderer() {
                    "reader.retry"
                } else {
                    "common.open_pdf"
                },
            ),
            button,
            0xffffff,
            14,
            true,
        );
    }
    fn draw_divider(&self, c: &Canvas, side: Side, x: f32) {
        let h = self.size.1;
        if self.active_divider(self.mouse.0) == Some(side) {
            let grip = 34_f32.min(h);
            let accent = self.tone(0x4056c5, 0xb5c1ff);
            c.fill((x - 1., 0., 2., h), accent);
            c.round((x - 2., (h - grip) * 0.5, 4., grip), 2., accent);
        } else {
            let edge = if side == Side::Left { x - 1. } else { x };
            c.fill((edge, 0., 1., h), self.tone(0xdce1ea, 0x414652));
        }
    }

    fn draw_panel(&mut self, c: &mut Canvas) {
        let columns = self.columns();
        let (x, w, h) = (columns.end(), columns.right, self.size.1);
        c.fill((x, 0., w, h), self.tone(0xf9fafc, 0x21242c));
        c.fill((x, HEAD - 1., w, 1.), self.tone(0xdce1ea, 0x414652));
        self.draw_divider(c, Side::Right, x);
        if self.panel != Panel::Search
            || h <= HEAD
            || w <= RAIL_TRACK
            || self.layout.is_none()
            || (self.identity.pending && self.search.query.is_empty())
        {
            return;
        }
        let muted = self.tone(0x58647a, 0xb2bcd0);
        let len = self.search.hits.len();
        let view = h - HEAD;
        if len == 0 {
            let key = if self.search.query.is_empty() {
                "find.enter"
            } else if !self.search.done {
                "find.searching"
            } else if self.search.no_text {
                "find.no_layer"
            } else {
                "find.none"
            };
            #[cfg(feature = "pro")]
            let key = if self.search.ocr_failed && self.search.done {
                "pro.ocr.incomplete"
            } else if self.search.no_text {
                "pro.ocr.suggest"
            } else if !self.search.done && self.search.ocr_progress.is_some() {
                "pro.ocr.running"
            } else {
                key
            };
            c.text(
                &label(self.locale, key),
                (x + 6., HEAD + 16., w - 12., 28.),
                muted,
                CONTROL as u32,
                true,
            );
            return;
        }
        let order = self.search.order();
        let selected = order.row(self.search.index);
        if let Some(row) = selected {
            self.search.scroll = thumbnails::scroll_offset(
                self.search.scroll,
                RESULT_ROW,
                RESULT_ROW,
                view,
                self.search.selected_row,
                row,
            );
        }
        self.search.selected_row = selected;
        self.search.scroll = self.search.scroll.clamp(0., self.results_max());
        let scroll = self.search.scroll;
        let first = (scroll / RESULT_ROW) as usize;
        let end = (((view + scroll) / RESULT_ROW).ceil() as usize).min(len);
        if let Some(request) = self.search.previews(first, end) {
            self.send(request);
        }
        let bar = self.results_bar();
        let width = w - if bar.is_some() { RAIL_TRACK } else { 8. };
        c.clip((x, HEAD, w, view));
        for row in first..end {
            let top = HEAD + RESULT_ROW * row as f32 - scroll;
            let focus = selected == Some(row);
            let r = (x + 8., top + 3., width - 8., RESULT_ROW - 6.);
            let hovered = matches!(self.drag, Drag::None) && contains(r, self.mouse);
            if focus || hovered {
                c.round(
                    r,
                    7.,
                    if focus {
                        self.tone(0xe9eeff, 0x363e63)
                    } else {
                        self.tone(0xeef1f6, 0x303641)
                    },
                );
            }
            let Some(hit) = order.hit(row) else { continue };
            let title = TRANSLATIONS.translate(
                self.locale.as_str(),
                "find.page",
                &[("page", (self.search.hits[hit].0 + 1).to_string())],
            );
            c.text(
                &title,
                (x + 18., top + 5., width - 28., 21.),
                if focus {
                    self.tone(0x4056c5, 0xb5c1ff)
                } else {
                    muted
                },
                CONTROL as u32,
                false,
            );
            let line = self.search.lines.get(&hit).filter(|s| !s.text.is_empty());
            c.excerpt(
                line.map_or(&self.search.query, |s| &s.text),
                (x + 18., top + 24., width - 28., 26.),
                self.tone(0x252d41, 0xebeef5),
                line.map_or(0, |s| s.offset),
                self.search.highlight_len,
            );
        }
        if let Some(bar) = bar {
            self.draw_thumb(c, &bar, matches!(self.drag, Drag::Results(_)), true);
        }
        c.end_clip();
    }

    fn draw_rail(&mut self, c: &mut Canvas, list: &mut Vec<Tile>, current: usize) {
        let hint = if self.rail() > 0. {
            self.paint_rail(c, list, current)
        } else {
            None
        };
        // Changes of scroll position, filter or folding also change the row
        // under a stationary pointer. Send only transitions to the shell.
        if hint != self.outline_hint {
            self.outline_hint = hint;
            self.cx.emit(
                "outlineHint",
                json!(hint.map(|(index, y)| (&self.outline.rows[index].1, y))),
            );
        }
    }

    fn paint_rail(
        &mut self,
        c: &mut Canvas,
        list: &mut Vec<Tile>,
        current: usize,
    ) -> Option<(usize, f32)> {
        let rail = self.rail();
        let h = self.size.1;
        let slot = self.thumb_slot();
        let row = self.row_height();
        let list_top = self.list_top();
        let view = (h - list_top).max(1.);
        let pixel_scale = slot.pixel_scale(view, c.dpi);
        let max = self.rail_max();
        let tab_width = rail / 2.;
        let accent = self.tone(0x4056c5, 0xb5c1ff);
        let muted = self.tone(0x58647a, 0xb2bcd0);
        let border = self.tone(0xdce1ea, 0x414652);
        let panel = self.tone(0xf9fafc, 0x21242c);
        let hover = self.tone(0xeef1f6, 0x303641);
        let tint = self.tone(0xe9eeff, 0x363e63);
        c.fill((0., 0., rail, h), panel);
        c.fill((0., HEAD - 1., rail, 1.), border);
        self.draw_divider(c, Side::Left, rail);
        for (idx, (chapters, key)) in SIDEBAR_VIEWS.into_iter().enumerate() {
            let selected = chapters == self.sidebar.chapters;
            let x = idx as f32 * tab_width;
            if selected {
                c.fill((x, HEAD - 2., tab_width, 2.), accent);
            }
            c.text(
                &label(self.locale, key),
                (x, 0., tab_width, HEAD),
                if selected { accent } else { muted },
                CONTROL as u32,
                true,
            );
        }
        let l = self.layout.as_ref()?;
        let selected = if self.sidebar.chapters {
            self.outline.selected(current)
        } else {
            Some(current)
        };
        if let Some(selected) = selected
            && (!self.sidebar.chapters || !self.outline.filtering())
        {
            self.rail_scroll = thumbnails::scroll_offset(
                self.rail_scroll,
                self.rail_row,
                row,
                view,
                self.rail_current,
                selected,
            );
        }
        self.rail_scroll = self.rail_scroll.clamp(0., max);
        self.rail_row = row;
        self.rail_current = selected;
        if h <= list_top || (self.sidebar.chapters && !self.outline.loaded) {
            return None;
        }
        c.clip((0., list_top, rail - SCROLL_INSET, h - list_top));
        let len = if self.sidebar.chapters {
            self.outline.visible.len()
        } else {
            l.pages.len()
        };
        if len == 0 {
            let key = if self.outline.filtering() {
                "find.none"
            } else {
                "reader.no_outline"
            };
            c.text(
                &label(self.locale, key),
                (0., list_top + 16., rail, 28.),
                muted,
                CONTROL as u32,
                true,
            )
        }
        let first = (self.rail_scroll / row) as usize;
        let mut hint = None;
        let end = (((view + self.rail_scroll) / row).ceil() as usize).min(len);
        let right = if max > 0. {
            rail - RAIL_TRACK
        } else {
            rail - 8.
        };
        for i in first..end {
            let top = list_top + row * i as f32 - self.rail_scroll;
            let focus = selected == Some(i);
            let r = (8., top + 3., right - 8., row - 6.);
            let hovered = matches!(self.drag, Drag::None) && contains(r, self.mouse);
            if self.sidebar.chapters {
                let index = self.outline.visible[i];
                let (p, title, _) = &self.outline.rows[index];
                let base = self.outline.inset(index, rail);
                let offset = base
                    + if self.outline.filtering() || self.outline.folding().is_none() {
                        6.
                    } else {
                        22.
                    };
                if focus || hovered {
                    c.round(r, 6., if focus { tint } else { hover })
                }
                if !self.outline.filtering() && self.outline.branch(index) {
                    let over = hovered && self.mouse.0 < base + 22.;
                    if over {
                        c.round(
                            (base, top + 7., 22., 22.),
                            11.,
                            self.tone(0xdbe0ed, 0x484f5d),
                        );
                    }
                    c.chevron(
                        (base + 11., top + row * 0.5),
                        self.outline.folded.contains(&index),
                        if over { accent } else { muted },
                    );
                }
                let number_width = match p {
                    None => 6.,
                    Some(0..=998) => 36.,
                    Some(_) => 52.,
                };
                let bounds = (offset, top, (right - offset - number_width).max(1.), row);
                let color = if focus || self.outline.matched(index) {
                    accent
                } else {
                    muted
                };
                if hovered
                    && self.outline_hover
                    && self.mouse.1 >= list_top
                    && contains(bounds, self.mouse)
                {
                    if c.hovered_title(title, bounds, color) {
                        hint = Some((index, top + row * 0.5));
                    }
                } else {
                    c.text(title, bounds, color, BODY as u32, false);
                }
                if let Some(p) = p {
                    c.text(
                        &(p + 1).to_string(),
                        (right - number_width, top, number_width, row),
                        muted,
                        CONTROL as u32,
                        true,
                    );
                }
            } else {
                let bounds @ (x, y, w, height) = slot.bounds(rail, top, l.pages[i]);
                let full = (
                    (w * pixel_scale).floor().max(1.) as u32,
                    (height * pixel_scale).floor().max(1.) as u32,
                );
                let t = Tile {
                    page: i,
                    rotation: l.rotation,
                    full,
                    region: (0, 0, full.0, full.1),
                    thumb: true,
                };
                if hovered && !focus {
                    c.round(r, 7., hover)
                }
                if focus {
                    c.round((x - 4., y - 4., w + 8., height + 8.), 5., accent);
                    c.round((x - 2., y - 2., w + 4., height + 4.), 3., panel);
                } else {
                    c.tint((x - 1., y, w + 2., height + 2.), 0x1d2943, 0.13);
                }
                c.fill(bounds, 0xffffff);
                if let Some(img) = self.cache.get(&t) {
                    c.image(bounds, img)
                } else if let Some(img) = self.cache.thumbnail_preview(i) {
                    c.image(bounds, img)
                }
                list.push(t);
                c.text(
                    &(i + 1).to_string(),
                    (0., top + row - 26., rail, 23.),
                    if focus { accent } else { muted },
                    CONTROL as u32,
                    true,
                );
            }
        }
        if let Some(bar) = self.rail_bar() {
            self.draw_thumb(c, &bar, matches!(self.drag, Drag::Rail(_)), true);
        }
        c.end_clip();
        hint
    }
}
