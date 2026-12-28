use crate::{
    layout::Layout,
    protocol::{PageLink, Point, Rect, Tile},
};
use std::collections::HashMap;
#[cfg(target_os = "linux")]
#[path = "paint_linux.rs"]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{Canvas, Dc, Image, TextFormats};
#[cfg(target_os = "macos")]
#[path = "paint_macos.rs"]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{Canvas, Dc, Image, TextFormats};
#[cfg(windows)]
use windows::{
    Win32::Graphics::{
        Direct2D::{Common::*, *},
        DirectWrite::*,
        Dxgi::{Common::DXGI_FORMAT_B8G8R8A8_UNORM, IDXGIDevice3},
    },
    core::{Interface, Result, w},
};

#[cfg(windows)]
pub type Dc = ID2D1DeviceContext;
#[cfg(windows)]
pub type Image = ID2D1Bitmap1;

pub fn contains((x, y, w, h): Rect, (u, v): Point) -> bool {
    u >= x && u < x + w && v >= y && v < y + h
}

enum Label {
    Plain,
    Excerpt { start: u32, len: u32 },
    HoveredTitle,
}

impl Canvas<'_> {
    pub fn text(&mut self, s: &str, r: Rect, c: u32, size: u32, center: bool) {
        self.draw_label(s, r, c, size, center, Label::Plain);
    }

    pub fn excerpt(&mut self, s: &str, r: Rect, c: u32, start: u32, len: u32) {
        self.draw_label(
            s,
            r,
            c,
            crate::typography::BODY as u32,
            false,
            Label::Excerpt { start, len },
        );
    }

    /// Use the actual line's trimming result, including fallback fonts and DPI.
    pub fn hovered_title(&mut self, s: &str, r: Rect, c: u32) -> bool {
        self.draw_label(
            s,
            r,
            c,
            crate::typography::BODY as u32,
            false,
            Label::HoveredTitle,
        )
    }
}

#[cfg(windows)]
fn rect((x, y, w, h): Rect) -> D2D_RECT_F {
    D2D_RECT_F {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}
#[cfg(windows)]
fn color(c: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((c >> 16) & 255) as f32 / 255.,
        g: ((c >> 8) & 255) as f32 / 255.,
        b: (c & 255) as f32 / 255.,
        a,
    }
}

// Only a small fixed set of font sizes and alignments is requested by the
// reader. DirectWrite formats are independent of the D2D target and DPI.
#[cfg(windows)]
#[derive(Default)]
pub struct TextFormats {
    factory: Option<IDWriteFactory>,
    formats: HashMap<u32, IDWriteTextFormat>,
}

#[cfg(windows)]
impl TextFormats {
    fn format(&mut self, size: u32, center: bool) -> (&IDWriteFactory, &IDWriteTextFormat) {
        let key = size * 2 + center as u32;
        let factory = self.factory.get_or_insert_with(|| unsafe {
            DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).expect("DirectWrite")
        });
        let f = self.formats.entry(key).or_insert_with(|| {
            // DirectWrite and these fonts are available on the Windows NSH backend.
            unsafe {
                let f = factory
                    .CreateTextFormat(
                        &*crate::typography::MESSAGE_FONT,
                        None,
                        if size >= 18 {
                            DWRITE_FONT_WEIGHT_SEMI_BOLD
                        } else {
                            DWRITE_FONT_WEIGHT_NORMAL
                        },
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        size as f32,
                        w!("zh-CN"),
                    )
                    .expect("text format");
                if center {
                    let _ = f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                }
                let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                // Outline titles share one cached text format at every rail width.
                if !center && let Ok(sign) = factory.CreateEllipsisTrimmingSign(&f) {
                    let trimming = DWRITE_TRIMMING {
                        granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                        ..Default::default()
                    };
                    let _ = f.SetTrimming(&trimming, &sign);
                }
                f
            }
        });
        (factory, f)
    }
}

#[cfg(windows)]
fn title_trimmed(layout: &IDWriteTextLayout) -> bool {
    let mut line = [DWRITE_LINE_METRICS::default()];
    let mut count = 0;
    // The title slot is one line. For embedded newlines DirectWrite
    // reports the required count even when our buffer is too small.
    unsafe {
        let _ = layout.GetLineMetrics(Some(&mut line), &mut count);
    }
    count > 1 || line[0].isTrimmed.as_bool()
}

#[cfg(windows)]
pub struct Canvas<'a> {
    dc: Dc,
    brush: ID2D1SolidColorBrush,
    types: &'a mut TextFormats,
    label: Vec<u16>,
    pub dpi: f32,
}
#[cfg(windows)]
impl<'a> Canvas<'a> {
    pub fn new(dc: &Dc, types: &'a mut TextFormats) -> Result<Self> {
        // NSH owns the draw pass, its transform and clip. Do not call BeginDraw
        // or EndDraw on this context or retain it past the current frame.
        unsafe {
            let mut x = 96.;
            let mut y = 96.;
            dc.GetDpi(&mut x, &mut y);
            let brush = dc.CreateSolidColorBrush(&color(0, 1.), None)?;
            Ok(Self {
                dc: dc.clone(),
                brush,
                types,
                label: Vec::new(),
                dpi: (x / 96.).clamp(0.5, 8.),
            })
        }
    }
    pub fn fill(&self, r: Rect, c: u32) {
        self.tint(r, c, 1.)
    }
    pub fn chevron(&self, (x, y): Point, folded: bool, ink: u32) {
        let point = windows_numerics::Vector2::new;
        let (a, b, c) = if folded {
            (
                point(x - 2., y - 4.),
                point(x + 2., y),
                point(x - 2., y + 4.),
            )
        } else {
            (
                point(x - 4., y - 2.),
                point(x, y + 2.),
                point(x + 4., y - 2.),
            )
        };
        unsafe {
            self.brush.SetColor(&color(ink, 1.));
            self.dc.DrawLine(a, b, &self.brush, 1.6, None);
            self.dc.DrawLine(b, c, &self.brush, 1.6, None);
        }
    }
    pub fn tint(&self, r: Rect, c: u32, a: f32) {
        unsafe {
            self.brush.SetColor(&color(c, a));
            self.dc.FillRectangle(&rect(r), &self.brush)
        }
    }
    pub fn round(&self, r: Rect, radius: f32, c: u32) {
        unsafe {
            self.brush.SetColor(&color(c, 1.));
            self.dc.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: rect(r),
                    radiusX: radius,
                    radiusY: radius,
                },
                &self.brush,
            )
        }
    }
    pub fn clip(&self, r: Rect) {
        unsafe {
            self.dc
                .PushAxisAlignedClip(&rect(r), D2D1_ANTIALIAS_MODE_ALIASED)
        }
    }
    pub fn end_clip(&self) {
        unsafe { self.dc.PopAxisAlignedClip() }
    }
    fn draw_label(
        &mut self,
        s: &str,
        r: Rect,
        c: u32,
        size: u32,
        center: bool,
        label: Label,
    ) -> bool {
        let (factory, f) = self.types.format(size, center);
        self.label.clear();
        self.label.extend(s.encode_utf16());
        unsafe {
            self.brush.SetColor(&color(c, 1.));
            if !matches!(label, Label::Plain)
                && let Ok(layout) = factory.CreateTextLayout(&self.label, f, r.2, r.3)
            {
                if let Label::Excerpt { start, len } = label
                    && start < self.label.len() as u32
                {
                    let span = DWRITE_TEXT_RANGE {
                        startPosition: start,
                        length: len.min(self.label.len() as u32 - start),
                    };
                    let _ = layout.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, span);
                }
                self.dc.DrawTextLayout(
                    windows_numerics::Vector2::new(r.0, r.1),
                    &layout,
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                );
                return matches!(label, Label::HoveredTitle) && title_trimmed(&layout);
            }
            self.dc.DrawText(
                &self.label,
                f,
                &rect(r),
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            false
        }
    }
    pub fn upload(&self, t: Tile, bytes: &[u8]) -> Option<Image> {
        let (_, _, width, height) = t.region;
        if width == 0
            || height == 0
            || bytes.len() as u64 != u64::from(width) * u64::from(height) * 4
        {
            return None;
        }
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: 96.,
            dpiY: 96.,
            ..Default::default()
        };
        // The worker always returns compact BGRA rows. CreateBitmap copies
        // the data synchronously so the CPU buffer can be dropped immediately.
        unsafe {
            self.dc
                .CreateBitmap(
                    D2D_SIZE_U { width, height },
                    Some(bytes.as_ptr().cast()),
                    width * 4,
                    &props,
                )
                .ok()
        }
    }
    pub fn image(&self, r: Rect, bitmap: &Image) {
        let mut bounds = rect(r);
        for v in [
            &mut bounds.left,
            &mut bounds.top,
            &mut bounds.right,
            &mut bounds.bottom,
        ] {
            *v = (*v * self.dpi).round() / self.dpi
        }
        unsafe {
            self.dc.DrawBitmap(
                bitmap,
                Some(&bounds),
                1.,
                D2D1_INTERPOLATION_MODE_LINEAR,
                None,
                None,
            )
        }
    }
}

// Cairo takes ownership of the worker buffer. D2D and Core Graphics copy
// its contents into their own image storage during upload.
#[cfg(any(windows, target_os = "macos"))]
impl Canvas<'_> {
    pub fn upload_owned(&self, tile: Tile, bytes: Vec<u8>) -> Option<Image> {
        self.upload(tile, &bytes)
    }
}

#[derive(Default)]
pub struct Cache {
    #[cfg(windows)]
    device: Option<ID2D1Device>,
    items: HashMap<Tile, (u64, Image)>,
    // Empty lists also count as a hit on subsequent zooms and tiles.
    links: HashMap<usize, Vec<PageLink>>,
    stamp: u64,
    retired: u64,
}
impl Cache {
    // Move the last visible tiles into the tab cache without a GPU readback or
    // a second pixel allocation. Never retain prefetches or distant pages.
    pub fn keep_visible(&mut self, visible: &[Tile]) -> u64 {
        self.items.retain(|tile, (used, _)| {
            if tile.thumb {
                *used == self.stamp
            } else {
                visible.contains(tile)
            }
        });
        self.links
            .retain(|page, _| visible.iter().any(|t| t.page == *page));
        self.items.keys().map(Tile::bytes).sum()
    }

    // The active cache was checked against the drawing device at frame start.
    // A metadata match alone permits previews, never cached links or hits.
    pub fn resume(&mut self, _active: &Self, verified: bool) {
        #[cfg(windows)]
        if self.device != _active.device {
            self.device.clone_from(&_active.device);
            self.items.clear();
            self.links.clear();
        }
        self.stamp += 1;
        if !verified {
            self.links.clear();
            self.items.values_mut().for_each(|(used, _)| *used = 0);
        }
    }

    /// Outside the draw pass, after a substantial eviction and a quiet
    /// period, let the driver retire deferred allocations. Never change
    /// NSH's render targets, flush its context, or evict the working set.
    #[cfg(windows)]
    pub fn release_idle(&self) {
        let Some(device) = &self.device else { return };
        // SAFETY: native commands run on this device's owning UI thread.
        // Only unreferenced resources are eligible. Older DXGI is optional.
        unsafe {
            device.ClearResources(1500);
            if let Ok(d2d) = device.cast::<ID2D1Device2>()
                && let Ok(dxgi) = d2d.GetDxgiDevice()
                && let Ok(device3) = dxgi.cast::<IDXGIDevice3>()
            {
                device3.Trim();
            }
        }
    }
    #[cfg(windows)]
    pub fn check(&mut self, dc: &Dc) {
        let dev = unsafe { dc.GetDevice() }.ok();
        if self.device != dev {
            self.items.clear();
            self.retired = 0;
            self.device = dev
        }
        self.stamp += 1;
    }
    // Both CGImage and Cairo image surfaces own their pixels across frames.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub fn check(&mut self, _dc: &Dc) {
        self.stamp += 1;
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub fn release_idle(&self) {}
    pub fn store(&mut self, t: Tile, bmp: Image, links: Option<Vec<PageLink>>) {
        self.items.insert(t, (self.stamp, bmp));
        if let Some(links) = links {
            self.links.entry(t.page).or_insert(links);
        }
    }
    pub fn needs_links(&self, tile: &Tile) -> bool {
        !tile.thumb && !self.links.contains_key(&tile.page)
    }
    pub fn append_text_links(&mut self, page: usize, extra: Vec<PageLink>) {
        if let Some(links) = self.links.get_mut(&page) {
            links.extend(extra);
        }
    }
    pub fn links(&self, page: usize) -> &[PageLink] {
        self.links.get(&page).map_or(&[], Vec::as_slice)
    }
    // Link rectangles remain in document space. Discard every old bitmap,
    // including previews, so it cannot be stretched into the new orientation.
    pub fn clear_pixels(&mut self) {
        self.retired += self.items.keys().map(Tile::bytes).sum::<u64>();
        self.items.clear();
    }
    // Frame stamps start at 1. Reuse just the last visible images as a
    // temporary preview during refresh, never as render or link cache hits.
    pub fn invalidate(&mut self) {
        self.links.clear();
        self.items.retain(|tile, (used, _)| {
            let keep = !tile.thumb && *used + 1 == self.stamp;
            *used = 0;
            keep
        });
    }
    pub fn has(&self, t: &Tile) -> bool {
        self.items.get(t).is_some_and(|(stamp, _)| *stamp != 0)
    }
    pub fn get(&mut self, t: &Tile) -> Option<&Image> {
        let item = self.items.get_mut(t)?;
        if item.0 == 0 {
            return None;
        }
        item.0 = self.stamp;
        Some(&item.1)
    }
    // Keep the previous thumbnail alive through trim until the exact one
    // replaces it. Never pin the full document bitmap for the sidebar.
    pub fn thumbnail_preview(&mut self, page: usize) -> Option<&Image> {
        let tile = *self.items.keys().find(|t| t.thumb && t.page == page)?;
        self.get(&tile)
    }
    // Paint at most one previous resolution. At high zoom there may be no
    // whole-page bitmap: use the previous tiles until the new ones arrive.
    pub fn preview(&self, c: &Canvas, index: usize, full: (u32, u32), r: Rect, view: Rect) -> bool {
        let Some((best, _)) = self
            .items
            .iter()
            .filter(|(t, (stamp, _))| t.page == index && (*stamp == 0 || t.full != full || t.thumb))
            .max_by_key(|(t, (s, _))| (!t.thumb, *s))
        else {
            return false;
        };
        if best.full == (best.region.2, best.region.3) {
            c.image(r, &self.items[best].1);
            return true;
        }
        // Tiles at the same resolution form a non-overlapping grid. When
        // zooming out, the old grid may cover only part of the new viewport.
        let mut missing = overlap_area(r, view);
        for (tile, (_, image)) in &self.items {
            if tile.page == index && !tile.thumb && tile.full == best.full {
                let target = tile.destination(r);
                c.image(target, image);
                missing -= overlap_area(target, view);
            }
        }
        missing <= 1.0
    }
    pub fn trim(
        &mut self,
        layout: &Layout,
        dpi: f32,
        visible: &[Tile],
        thumbs: bool,
        complete: bool,
    ) -> bool {
        let large = layout.view.0 * layout.view.1 * dpi * dpi > 3_000_000.;
        let budget = (if large { 48 } else { 24 }) * 1024 * 1024;
        self.items.retain(|tile, (used, _)| {
            let keep = if *used == 0 {
                !complete && visible.contains(tile)
            } else if tile.thumb {
                (thumbs && *used == self.stamp)
                    || (!complete && visible.iter().any(|body| body.page == tile.page))
            } else {
                retain_body(tile, visible, layout, dpi, complete)
            };
            if !keep {
                self.retired += tile.bytes();
            }
            keep
        });
        self.retired += trim_items(&mut self.items, self.stamp, budget);
        // Keep hits on cached neighbouring pages, never on distant thumbnails.
        self.links.retain(|page, _| {
            self.items
                .keys()
                .any(|tile| !tile.thumb && tile.page == *page)
        });
        self.should_trim() && cfg!(windows)
    }

    // A typical A4 page is 3.4 MiB. Count evictions across successive
    // frames so ordinary reading can also trigger one idle driver trim.
    fn should_trim(&mut self) -> bool {
        if self.retired < 6 * 1024 * 1024 {
            return false;
        }
        self.retired = 0;
        true
    }
}

fn overlap_area((x, y, w, h): Rect, (a, b, u, v): Rect) -> f64 {
    let dx = ((x + w).min(a + u) - x.max(a)).max(0.);
    let dy = ((y + h).min(b + v) - y.max(b)).max(0.);
    f64::from(dx) * f64::from(dy)
}

impl Tile {
    fn bytes(&self) -> u64 {
        u64::from(self.region.2) * u64::from(self.region.3) * 4
    }
    pub fn destination(&self, (x, y, w, h): Rect) -> Rect {
        let (a, b, tw, th) = self.region;
        let dx = w / self.full.0 as f32;
        let dy = h / self.full.1 as f32;
        (
            x + dx * a as f32,
            y + dy * b as f32,
            tw as f32 * dx,
            th as f32 * dy,
        )
    }
}

fn retain_body(t: &Tile, visible: &[Tile], layout: &Layout, dpi: f32, complete: bool) -> bool {
    // Drop distant pages after a jump, independent of the budget. Keep
    // neighbouring whole pages for backwards/forwards scrolling.
    let (Some(first), Some(last)) = (visible.first(), visible.last()) else {
        return false;
    };
    let on_screen = (first.page..=last.page).contains(&t.page);
    if !on_screen
        && (t.page < first.page.saturating_sub(1)
            || t.page > last.page + 1
            || t.full != (t.region.2, t.region.3))
    {
        return false;
    }
    if on_screen && !complete {
        return true;
    }
    let Some(&(pw, ph)) = layout.pages.get(t.page) else {
        return false;
    };
    let size = |n: f32| (n * layout.factor * dpi).round().max(1.) as u32;
    t.full == (size(pw), size(ph))
}

fn trim_items<T>(items: &mut HashMap<Tile, (u64, T)>, stamp: u64, budget: u64) -> u64 {
    let mut used: u64 = items.keys().map(Tile::bytes).sum();
    let initial = used;
    while used > budget {
        let Some(key) = items
            .iter()
            .filter(|(_, v)| v.0 != stamp)
            .min_by_key(|(_, v)| v.0)
            .map(|(k, _)| *k)
        else {
            break;
        };
        used -= key.bytes();
        items.remove(&key);
    }
    initial - used
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn outline_hint_tracks_actual_trimming_when_the_sidebar_resizes() {
        let mut fonts = TextFormats::default();
        let (factory, format) = fonts.format(crate::typography::BODY as u32, false);
        let trimmed = |title: &str, width| {
            let text: Vec<_> = title.encode_utf16().collect();
            let layout = unsafe { factory.CreateTextLayout(&text, format, width, 36.) }.unwrap();
            title_trimmed(&layout)
        };
        let title = "2.1 #Processing: PulseSnap 分窗采集与信号处理";
        assert!(trimmed(title, 130.));
        assert!(!trimmed(title, 410.));
        assert!(!trimmed("序言…", 130.));
        assert!(trimmed("原理\n与应用", 130.));
    }

    #[test]
    fn consecutive_small_evictions_schedule_one_idle_trim() {
        let mut cache = Cache::default();
        for expected in [false, true, false] {
            cache.retired += 794 * 1123 * 4;
            assert_eq!(cache.should_trim(), expected);
        }
    }

    #[test]
    fn preview_grid_detects_exposed_page_after_zoom_out() {
        let viewport = (150., 0., 1000., 700.);
        let missing = |page: Rect| {
            let tile = Tile {
                rotation: 0,
                page: 0,
                full: (2000, 3000),
                region: (0, 0, 1536, 1024),
                thumb: false,
            };
            overlap_area(page, viewport) - overlap_area(tile.destination(page), viewport)
        };
        assert_eq!(missing((100., -200., 2000., 3000.)), 0.);
        assert!(missing((150., 0., 1000., 1500.)) > 1.);
    }

    #[test]
    fn keep_preview_only_until_the_new_scale_is_complete() {
        let mut layout = Layout::new(139, (595., 842.));
        layout.resize((1200., 735.));
        let page = layout.tiles(1.)[0];
        let neighbour = Tile { page: 1, ..page };
        let distant = Tile { page: 131, ..page };
        assert!(retain_body(&neighbour, &[page], &layout, 1., true));
        assert!(!retain_body(&distant, &[page], &layout, 1., false));
        layout.zoom(crate::layout::Scale::Custom(2.0736), (600., 367.));
        let new = layout.tiles(1.);
        assert!(new.len() > 1);
        assert!(retain_body(&page, &new, &layout, 1., false));
        assert!(!retain_body(&page, &new, &layout, 1., true));
        assert!(!retain_body(&neighbour, &new, &layout, 1., false));
        assert!(new.iter().all(|t| retain_body(t, &new, &layout, 1., true)));
        assert!(!retain_body(&new[0], &new, &layout, 2., true));
    }

    #[test]
    fn trim_prefers_recent_images_and_never_evicts_this_frame() {
        let tile = |page| Tile {
            rotation: 0,
            page,
            full: (100, 100),
            region: (0, 0, 100, 100),
            thumb: false,
        };
        let mut items = HashMap::from([(tile(1), (1, ())), (tile(2), (2, ())), (tile(3), (3, ()))]);
        assert_eq!(trim_items(&mut items, 3, 80000), 40000);
        assert_eq!(items.len(), 2);
        assert!(!items.contains_key(&tile(1)));
        assert_eq!(trim_items(&mut items, 3, 100), 40000);
        assert_eq!(items.len(), 1);
        assert!(items.contains_key(&tile(3)));
    }
}
