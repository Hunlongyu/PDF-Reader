use super::*;
use crate::typography::{BODY, CONTROL};
use std::borrow::Cow;

fn label(locale: Locale, key: &'static str) -> Cow<'static, str> {
    TRANSLATIONS
        .lookup(locale.language(), key)
        .unwrap_or(Cow::Borrowed(key))
}

fn error_text(locale: Locale, error: &PdfError) -> Cow<'static, str> {
    if error.detail().is_empty() {
        return label(locale, error.key());
    }
    TRANSLATIONS
        .translate(
            locale.as_str(),
            error.key(),
            &[("detail", error.detail().into())],
        )
        .into()
}

impl Reader {
    fn tone(&self, light: u32, dark: u32) -> u32 {
        if self.dark { dark } else { light }
    }
    pub(super) fn open_button(&self) -> Rect {
        (self.size.0 * 0.5 - 78., self.size.1 * 0.48 + 20., 156., 42.)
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
            self.outline.len()
        } else {
            self.layout.as_ref().map_or(0, |l| l.pages.len())
        };
        (n as f32 * self.row_height() + HEAD - self.size.1).max(0.)
    }
    pub(super) fn draw(&mut self, c: &mut Canvas) {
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
        let area = self.area();
        c.fill((0., 0., w, h), self.tone(0xe9ecf1, 0x17191e));
        let Some(l) = self.layout.as_mut() else {
            if self.tabs.current().is_some() {
                self.document_status(c);
            }
            return;
        };
        l.resize(area);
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
            c.tint((x - 1., y, w + 2., h + 3.), 0x0c1426, 0.07);
            c.tint((x - 2., y + 2., w + 4., h + 2.), 0x0c1426, 0.04);
            c.fill(bounds, 0xffffff);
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
        crate::perf::drawn(self.epoch, current, l.factor * 75., drawn, visible);
        let mut last = None;
        for t in &needed {
            if last == Some(t.page) {
                continue;
            }
            last = Some(t.page);
            let (x, y, w, h) = l.rect(t.page);
            let map = |(u, v, a, b): Rect| (rail + x + w * u, y + h * v, a * w, b * h);
            for i in self.search.page_hits(t.page) {
                c.tint(
                    map(self.search.hits[i].1),
                    if i == self.search.index {
                        0xff8200
                    } else {
                        0xffdb13
                    },
                    0.43,
                )
            }
            if t.page == self.selection.page {
                for &r in &self.selection.rects {
                    c.tint(map(r), 0x4285fa, 0.34)
                }
            }
        }
        c.end_clip();
        let next = needed.last().map(|t| t.page + 1);
        if rail > 0. {
            self.draw_rail(c, &mut needed, current)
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
            && !self.splitter_active(self.mouse.0)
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
            self.draw_thumb(c, &bar, matches!(self.drag, Drag::Scroll(_)), false);
            if let Some(layout) = &self.layout {
                self.search.draw_marks(c, layout, &bar, self.dark);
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
        let (w, h) = self.size;
        let center = h * 0.48;
        let (title, message) = match &self.open_error {
            Some(error) => ("reader.failed", error_text(self.locale, error)),
            None => ("reader.loading", label(self.locale, "reader.opening")),
        };
        let ink = self.tone(0x22304a, 0xe5eaf7);
        let dim = self.tone(0x59647a, 0xb6c0d4);
        c.text(
            &label(self.locale, title),
            (12., center - 84., w - 24., 48.),
            ink,
            27,
            true,
        );
        c.text(&message, (12., center - 33., w - 24., 32.), dim, 14, true);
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
            &label(self.locale, "common.open_pdf"),
            button,
            0xffffff,
            14,
            true,
        );
    }
    fn draw_rail(&mut self, c: &mut Canvas, list: &mut Vec<Tile>, current: usize) {
        let rail = self.rail();
        let h = self.size.1;
        let slot = self.thumb_slot();
        let row = self.row_height();
        let view = (h - HEAD).max(1.);
        let pixel_scale = slot.pixel_scale(view, c.dpi);
        let max = self.rail_max();
        let tab_width = rail / 2.;
        let accent = self.tone(0x4056c5, 0xb5c1ff);
        let muted = self.tone(0x58647a, 0xb2bcd0);
        let border = self.tone(0xdce1ea, 0x414652);
        let panel = self.tone(0xf9fafc, 0x21242c);
        let hover = self.tone(0xeef1f6, 0x303641);
        let tint = self.tone(0xe9eeff, 0x363e63);
        let Some(l) = self.layout.as_ref() else {
            return;
        };
        let selected = if self.sidebar.chapters {
            self.outline
                .iter()
                .rposition(|(p, _, _)| *p <= current)
                .unwrap_or(0)
        } else {
            current
        };
        self.rail_scroll = thumbnails::scroll_offset(
            self.rail_scroll,
            self.rail_row,
            row,
            view,
            self.rail_current,
            selected,
        )
        .clamp(0., max);
        self.rail_row = row;
        self.rail_current = Some(selected);
        c.fill((0., 0., rail, h), panel);
        c.fill((0., HEAD - 1., rail, 1.), border);
        if self.splitter_active(self.mouse.0) {
            let grip = 34_f32.min(h);
            c.fill((rail - 1., 0., 2., h), accent);
            c.round((rail - 2., (h - grip) * 0.5, 4., grip), 2., accent);
        } else {
            c.fill((rail - 1., 0., 1., h), border);
        }
        for (idx, key) in ["settings.sidebar.thumbnails", "settings.sidebar.outline"]
            .into_iter()
            .enumerate()
        {
            let selected = idx == self.sidebar.chapters as usize;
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
        if h <= HEAD {
            return;
        }
        c.clip((0., HEAD, rail - SCROLL_INSET, h - HEAD));
        if self.sidebar.chapters && self.outline.is_empty() {
            c.text(
                &label(self.locale, "reader.no_outline"),
                (0., HEAD + 20., rail, 28.),
                muted,
                CONTROL as u32,
                true,
            )
        }
        let len = if self.sidebar.chapters {
            self.outline.len()
        } else {
            l.pages.len()
        };
        let first = (self.rail_scroll / row) as usize;
        let end = (((h - HEAD + self.rail_scroll) / row).ceil() as usize).min(len);
        let right = if max > 0. {
            rail - RAIL_TRACK
        } else {
            rail - 8.
        };
        for i in first..end {
            let top = HEAD + row * i as f32 - self.rail_scroll;
            let focus = selected == i;
            let r = (8., top + 3., right - 8., row - 6.);
            let hovered = matches!(self.drag, Drag::None) && contains(r, self.mouse);
            if self.sidebar.chapters {
                let (p, title, depth) = &self.outline[i];
                let offset = 16. + 12. * (*depth).min(5) as f32;
                if focus || hovered {
                    c.round(r, 6., if focus { tint } else { hover })
                }
                c.text(
                    title,
                    (offset, top, (right - offset - 38.).max(1.), row),
                    if focus { accent } else { muted },
                    BODY as u32,
                    false,
                );
                c.text(
                    &(p + 1).to_string(),
                    (right - 38., top, 38., row),
                    muted,
                    CONTROL as u32,
                    true,
                );
            } else {
                let bounds @ (x, y, w, height) = slot.bounds(rail, top, l.pages[i]);
                let full = (
                    (w * pixel_scale).floor().max(1.) as u32,
                    (height * pixel_scale).floor().max(1.) as u32,
                );
                let t = Tile {
                    page: i,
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
    }
}
