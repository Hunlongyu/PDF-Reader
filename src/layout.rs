//! Positions are logical pixels. Keep the long vertical axis in f64, only
//! converting to f32 after subtracting the viewport origin.
use crate::protocol::{Point, Rect, Tile};

pub const GAP: f32 = 16.;
const PT: f32 = 96. / 72.;

#[derive(Default, Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Scale {
    #[default]
    Default,
    Custom(f32),
    Width,
    Page,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Place {
    pub page: usize,
    pub fraction: f64,
    pub x: f32,
}

pub struct Layout {
    // Layout and pixel dimensions are displayed dimensions. All normalized
    // document geometry (text, links, image hit tests) stays in PDFium's
    // original orientation, even if the reader turns the page mid-search.
    pub rotation: u8,
    pub pages: Vec<Point>,
    pub max_aspect: f32,
    heights: Vec<f64>,
    pub view: Point,
    pub scale: Scale,
    pub factor: f32,
    pub x: f32,
    pub y: f64,
    scrolling_forward: bool,
    widest: f32,
    reference: Point,
}

impl Layout {
    #[cfg(test)]
    pub fn new(count: usize, size: Point) -> Self {
        Self::oriented(count, size, 0)
    }

    pub fn oriented(count: usize, size: Point, rotation: u8) -> Self {
        let size = oriented_size(size, rotation);
        let mut result = Self {
            rotation,
            pages: vec![size; count],
            max_aspect: size.1 / size.0,
            heights: vec![0.; count + 1],
            view: (1., 1.),
            factor: PT,
            scale: Scale::Default,
            x: 0.,
            y: 0.,
            scrolling_forward: false,
            widest: size.0,
            reference: size,
        };
        // A Fenwick tree of unscaled page heights. Updating sizes later is
        // O(log n) and changing the zoom never rebuilds the entire document.
        for (i, height) in result.heights.iter_mut().enumerate().skip(1) {
            *height = i.isolate_lowest_one() as f64 * size.1 as f64;
        }
        result
    }

    pub fn update(&mut self, sizes: Vec<(usize, Point)>) {
        let anchor = self.place();
        for (i, size) in sizes {
            let size = oriented_size(size, self.rotation);
            if i >= self.pages.len() || self.pages[i] == size {
                continue;
            }
            let delta = size.1 as f64 - self.pages[i].1 as f64;
            self.pages[i] = size;
            self.widest = self.widest.max(size.0);
            self.max_aspect = self.max_aspect.max(size.1 / size.0);
            let mut slot = i + 1;
            while slot < self.heights.len() {
                self.heights[slot] += delta;
                slot += slot.isolate_lowest_one();
            }
        }
        self.restore(anchor);
    }

    pub fn top(&self, page: usize) -> f64 {
        self.top_at(page, self.factor)
    }
    fn top_at(&self, page: usize, factor: f32) -> f64 {
        let mut i = page;
        let mut total = 0.;
        while i > 0 {
            total += self.heights[i];
            i &= i - 1;
        }
        total * factor as f64 + (page + 1) as f64 * GAP as f64
    }
    pub fn total(&self) -> f64 {
        self.top(self.pages.len())
    }
    pub fn max_y(&self) -> f64 {
        (self.total() - self.view.1 as f64).max(0.)
    }
    pub fn max_x(&self) -> f32 {
        ((self.widest * self.factor + 2. * GAP - self.view.0) * 0.5).max(0.)
    }
    pub fn clamp(&mut self) {
        self.y = self.y.clamp(0., self.max_y());
        self.x = self.x.clamp(-self.max_x(), self.max_x());
    }
    pub fn scroll_to(&mut self, y: f64) {
        let previous = self.y;
        self.y = y;
        self.clamp();
        self.scrolling_forward = self.y > previous;
    }
    pub fn page_at(&self, y: f64) -> usize {
        let (mut lo, mut hi) = (0, self.pages.len());
        while lo + 1 < hi {
            let mid = (hi + lo) / 2;
            if self.top(mid) <= y {
                lo = mid
            } else {
                hi = mid
            }
        }
        lo
    }
    pub fn current(&self) -> usize {
        if self.y >= self.max_y() - 1. && self.max_y() > 1. {
            return self.pages.len() - 1;
        }
        self.page_at(self.y + (self.view.1 * 0.32) as f64)
    }
    pub fn place(&self) -> Place {
        let page = self.page_at(self.y + GAP as f64);
        let height = self.pages[page].1 as f64 * self.factor as f64;
        Place {
            page,
            fraction: (self.y + GAP as f64 - self.top(page)) / height,
            x: self.x / self.factor,
        }
    }
    // A reactivated tab retains its rotation, a new session opens upright.
    // Use the same point in the PDF for both when zoomed into a drawing.
    pub fn session_place(&self) -> Place {
        if self.rotation == 0 {
            return self.place();
        }
        let page = self.current();
        let mut place = Place {
            page,
            ..Place::default()
        };
        if matches!(self.scale, Scale::Custom(_)) {
            let center = (self.view.0 * 0.5, self.view.1 * 0.5);
            let (u, v) = self.at(page, center);
            let (w, h) = self.document_size(page);
            let radius = (center.1 - GAP).max(0.) / (h * self.factor);
            place.x = (u.clamp(0., 1.) - 0.5) * w;
            place.fraction = f64::from((v - radius).clamp(0., (1. - 2. * radius).max(0.)));
        }
        place
    }
    pub fn restore(&mut self, p: Place) {
        self.scrolling_forward = false;
        let i = p.page.min(self.pages.len() - 1);
        self.y =
            self.top(i) - GAP as f64 + p.fraction * self.pages[i].1 as f64 * self.factor as f64;
        self.x = p.x * self.factor;
        self.clamp()
    }
    pub fn rect(&self, page: usize) -> Rect {
        let (w, h) = self.pages[page];
        let width = w * self.factor;
        (
            (self.view.0 - width) * 0.5 - self.x,
            (self.top(page) - self.y) as f32,
            width,
            h * self.factor,
        )
    }
    pub fn at(&self, page: usize, xy: Point) -> Point {
        let (u, v) = self.display_point(page, xy);
        match self.rotation {
            1 => (v, 1. - u),
            2 => (1. - u, 1. - v),
            3 => (1. - v, u),
            _ => (u, v),
        }
    }
    fn display_point(&self, page: usize, xy: Point) -> Point {
        let (x, y, w, h) = self.rect(page);
        ((xy.0 - x) / w, (xy.1 - y) / h)
    }
    pub fn document_size(&self, page: usize) -> Point {
        oriented_size(self.pages[page], self.rotation)
    }
    pub fn display_rect(&self, (x, y, w, h): Rect) -> Rect {
        match self.rotation {
            1 => (1. - y - h, x, h, w),
            2 => (1. - x - w, 1. - y - h, w, h),
            3 => (y, 1. - x - w, h, w),
            _ => (x, y, w, h),
        }
    }
    pub fn rotate(&mut self, clockwise: bool) {
        let page = self.current();
        let pivot = (self.view.0 * 0.5, self.view.1 * 0.5);
        let (u, v) = self.display_point(page, pivot);
        let zoomed = self.pages[page].0 * self.factor > self.view.0
            && (0.0..=1.0).contains(&u)
            && (0.0..=1.0).contains(&v);
        self.rotation = (self.rotation + if clockwise { 1 } else { 3 }) % 4;
        self.max_aspect = 0.;
        self.widest = 0.;
        // Rebuild the height index in a single linear pass, in place.
        self.heights.fill(0.);
        for (i, size) in self.pages.iter_mut().enumerate() {
            *size = (size.1, size.0);
            self.widest = self.widest.max(size.0);
            self.max_aspect = self.max_aspect.max(size.1 / size.0);
            let slot = i + 1;
            self.heights[slot] += f64::from(size.1);
            let parent = slot + slot.isolate_lowest_one();
            if parent < self.heights.len() {
                self.heights[parent] += self.heights[slot];
            }
        }
        self.set_scale(self.scale, page);
        if zoomed {
            let (x, y) = if clockwise { (1. - v, u) } else { (v, 1. - u) };
            self.center_on(page, (x, y), pivot);
            // After a turn, a horizontal edge can become the top of the page.
            // Keep that page under the toolbar, even in tall narrow windows.
            self.y = self
                .y
                .max(self.top(page) - f64::from(GAP))
                .min(self.max_y());
        } else {
            self.restore(Place {
                page,
                ..Place::default()
            });
        }
    }
    pub fn resize(&mut self, size: Point) {
        if self.view == size {
            return;
        }
        let p = self.place();
        self.view = size;
        self.factor = self.compute(self.scale, size);
        self.restore(p)
    }
    /// Reserve space only for scrolling axes. One bar may cause the other
    /// to appear. Measure both before resizing so the anchor moves only once.
    pub fn reading_area(&self, outer: Point, bar: f32) -> Point {
        let mut size = outer;
        for _ in 0..2 {
            let factor = self.compute(self.scale, size);
            let prev = size;
            if self.top_at(self.pages.len(), factor) >= f64::from(size.1) + 1. {
                size.0 = (outer.0 - bar).max(1.);
            }
            if self.widest * factor + 2. * GAP >= prev.0 + 2. {
                size.1 = (outer.1 - bar).max(1.);
            }
            if prev == size {
                break;
            }
        }
        size
    }
    fn available_width(view: Point) -> f32 {
        view.0 - 2. * GAP - 8.
    }
    fn compute(&self, kind: Scale, view: Point) -> f32 {
        let fit = Self::available_width(view) / self.reference.0;
        let page = fit.min((view.1 - 2. * GAP) / self.reference.1);
        match kind {
            Scale::Width => fit,
            Scale::Page => page,
            Scale::Default => PT.min(fit),
            Scale::Custom(s) => s * PT,
        }
        .clamp(0.05 * PT, 10. * PT)
    }
    pub fn next_fit(&self, page: usize) -> Scale {
        // Both fits can yield the same zoom. Only infer the mode when the
        // user hasn't chosen one, comparing actual widths before rounding.
        match self.scale {
            Scale::Page => Scale::Width,
            Scale::Width => Scale::Page,
            Scale::Default | Scale::Custom(_) => {
                if (self.pages[page].0 * self.factor - Self::available_width(self.view)).abs()
                    <= 0.5
                {
                    Scale::Page
                } else {
                    Scale::Width
                }
            }
        }
    }
    fn set_scale(&mut self, kind: Scale, page: usize) {
        self.scale = kind;
        self.reference = self.pages[page];
        self.factor = self.compute(kind, self.view);
    }
    pub fn toggle_fit(&mut self, page: usize) {
        // Use the page shown in the toolbar, even when the viewport center
        // has already crossed the next page break.
        self.set_scale(self.next_fit(page), page);
        self.restore(Place {
            page,
            ..Place::default()
        });
    }
    pub fn zoom(&mut self, kind: Scale, pivot: Point) {
        let page = self.page_at(self.y + pivot.1 as f64);
        let point = self.display_point(page, pivot);
        self.set_scale(kind, page);
        self.center_on(page, point, pivot);
    }
    fn center_on(&mut self, page: usize, (u, v): Point, pivot: Point) {
        let (w, h) = self.reference;
        self.y = self.top(page) + (v * h * self.factor - pivot.1) as f64;
        self.x = self.view.0 * 0.5 + (u - 0.5) * w * self.factor - pivot.0;
        self.clamp()
    }
    /// Opening or resuming a book needs only visible pages. Prefetch when
    /// scrolling towards a page within a quarter viewport of its edge.
    pub fn near_next_page(&self, next: usize) -> bool {
        let height = f64::from(self.view.1);
        self.scrolling_forward && self.top(next) - self.y - height <= (height * 0.25).min(256.)
    }

    pub fn tiles(&self, dpi: f32) -> Vec<Tile> {
        let mut list = vec![];
        let first = self.page_at(self.y);
        for i in first..self.pages.len().min(first + 64) {
            let (x, y, w, h) = self.rect(i);
            if y >= self.view.1 {
                break;
            }
            if y + h <= 0. || x + w <= 0. || x >= self.view.0 {
                continue;
            }
            let full = (
                (w * dpi).round().max(1.) as u32,
                (h * dpi).round().max(1.) as u32,
            );
            if u64::from(full.0) * u64::from(full.1) <= 2 * 1024 * 1024
                && full.0.max(full.1) <= 8192
            {
                list.push(Tile {
                    page: i,
                    rotation: self.rotation,
                    full,
                    region: (0, 0, full.0, full.1),
                    thumb: false,
                });
                continue;
            }
            // Grid-aligned large strips give overlap between successive views
            // without rendering an entire poster or requesting hundreds of tiles.
            let tw = full.0.min(1536);
            let th = full.1.min(1024);
            let left = ((-x * dpi).floor() as u32) / tw * tw;
            let top = ((-y * dpi).floor() as u32) / th * th;
            let right = full.0.min(((self.view.0 - x) * dpi).ceil() as u32);
            let bottom = full.1.min(((self.view.1 - y) * dpi).ceil() as u32);
            for sy in (top..bottom).step_by(th as usize) {
                for sx in (left..right).step_by(tw as usize) {
                    list.push(Tile {
                        page: i,
                        rotation: self.rotation,
                        full,
                        region: (sx, sy, tw.min(full.0 - sx), th.min(full.1 - sy)),
                        thumb: false,
                    });
                }
            }
        }
        list
    }
}

fn oriented_size((w, h): Point, rotation: u8) -> Point {
    if rotation % 2 == 1 { (h, w) } else { (w, h) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_and_resuming_do_not_render_a_hidden_page() {
        let mut l = Layout::new(10, (490., 650.));
        l.resize((980., 775.));
        assert_eq!(l.tiles(1.).len(), 1);
        assert!(!l.near_next_page(1));
        l.scroll_to(32.);
        assert!(l.near_next_page(1));
        l.restore(Place {
            page: 4,
            ..Default::default()
        });
        assert!(!l.near_next_page(5));
        l.scroll_to(l.y + 32.);
        assert!(l.near_next_page(5));
        l.scroll_to(l.y - 8.);
        assert!(!l.near_next_page(5));
        l.restore(Place::default());
        l.resize((980., 950.));
        assert_eq!(l.tiles(1.).len(), 2);
        assert!(!l.near_next_page(2));
    }

    #[test]
    fn cover_prefetch_starts_near_the_page_break() {
        let mut l = Layout::new(139, (595., 842.));
        l.resize((1202., 735.));
        assert!(!l.near_next_page(1));
        l.scroll_to(l.top(1) - 735. - 180.);
        assert!(l.near_next_page(1));
        assert!(l.tiles(1.).iter().all(|t| t.page == 0));
        l.y += 210.;
        assert!(l.tiles(1.).iter().any(|t| t.page == 1));
        l.resize((2200., 1600.));
        l.scroll_to(l.top(2) - 1600. - 257.);
        assert!(!l.near_next_page(2));
    }
    fn book() -> Layout {
        let mut l = Layout::new(10000, (612., 792.));
        l.resize((1050., 710.));
        l
    }
    #[test]
    fn rotation_preserves_original_hit_coordinates_and_zoom_anchor() {
        let mut l = Layout::new(8, (600., 800.));
        l.resize((720., 540.));
        let page = 3;
        l.restore(Place {
            page,
            ..Place::default()
        });
        l.zoom(Scale::Custom(4.), (360., 270.));
        let center = (360., 270.);
        let target = l.at(page, center);
        for rotation in [1, 2, 3, 0] {
            l.rotate(true);
            assert_eq!(l.current(), page);
            assert_eq!(l.document_size(page), (600., 800.));
            let (u, v) = l.at(page, center);
            assert!((u - target.0).abs() < 0.0001 && (v - target.1).abs() < 0.0001);
            assert!(l.tiles(1.5).iter().all(|t| t.rotation == rotation));
            let (x, y, w, h) = l.rect(page);
            let (rx, ry, rw, rh) = l.display_rect((0.2, 0.3, 0.15, 0.04));
            let midpoint = (x + (rx + rw * 0.5) * w, y + (ry + rh * 0.5) * h);
            let (a, b) = l.at(page, midpoint);
            assert!((a - 0.275).abs() < 0.0001 && (b - 0.32).abs() < 0.0001);
            let pivot = (300., 185.);
            let before = l.at(page, pivot);
            l.zoom(Scale::Custom(4.2), pivot);
            let after = l.at(page, pivot);
            assert!((before.0 - after.0).abs() < 0.0001 && (before.1 - after.1).abs() < 0.0001);
            l.zoom(Scale::Custom(4.), pivot);
        }
    }
    #[test]
    fn rotation_reindexes_mixed_sizes_and_new_size_replies() {
        let mut l = Layout::new(13, (600., 800.));
        l.resize((1024., 630.));
        l.update(vec![(0, (320., 440.)), (3, (400., 300.))]);
        l.toggle_fit(7);
        let original = l.scale;
        l.rotate(false);
        assert_eq!(l.rotation, 3);
        assert_eq!(l.current(), 7);
        assert_eq!(l.scale, original);
        assert_eq!(l.pages[3], (300., 400.));
        assert_eq!(l.max_aspect, 400. / 300.);
        l.update(vec![(5, (700., 500.))]);
        assert_eq!(l.pages[5], (500., 700.));
        assert_eq!(l.current(), 7);
        assert_eq!(l.max_aspect, 700. / 500.);
        let mut top = f64::from(GAP);
        for (p, &(_, height)) in l.pages.iter().enumerate() {
            assert!((l.top(p) - top).abs() < 0.0001);
            top += f64::from(height) * f64::from(l.factor) + f64::from(GAP);
        }
        assert!((l.total() - top).abs() < 0.0001);
        l.rotate(true);
        assert_eq!(l.pages[5], (700., 500.));
        assert_eq!(l.current(), 7);
    }
    #[test]
    fn temporary_rotation_restores_an_upright_session_at_the_same_point() {
        let mut l = Layout::new(5, (612., 792.));
        l.scale = Scale::Custom(3.);
        l.resize((680., 510.));
        l.restore(Place {
            page: 2,
            fraction: 0.41,
            x: 108.,
        });
        let center = (340., 255.);
        let before = l.at(2, center);
        for _ in 0..4 {
            l.rotate(false);
            let mut reopened = Layout::new(5, (612., 792.));
            reopened.scale = l.scale;
            reopened.resize(l.view);
            reopened.restore(l.session_place());
            assert_eq!(reopened.current(), 2);
            assert_eq!(reopened.rotation, 0);
            let after = reopened.at(2, center);
            assert!((before.0 - after.0).abs() < 0.0001 && (before.1 - after.1).abs() < 0.0001);
        }
    }
    #[test]
    fn fit_follows_window_size_and_manual_zoom() {
        let mut l = book();
        assert_eq!(l.next_fit(0), Scale::Width);
        l.resize((700., 710.));
        assert_eq!(l.next_fit(0), Scale::Page);
        l.toggle_fit(0);
        assert_eq!(l.scale, Scale::Page);
        assert!((l.rect(0).3 - (710. - 2. * GAP)).abs() < 0.01);
        l.toggle_fit(0);
        assert_eq!(l.scale, Scale::Width);
        assert!((l.rect(0).2 - 660.).abs() < 0.01);
        l.zoom(Scale::Custom(1.), (350., 355.));
        assert_eq!(l.next_fit(0), Scale::Width);
        l.resize((856., 710.));
        assert_eq!(l.next_fit(0), Scale::Page);
        // Both round to 100%, but the page no longer fills the window.
        l.resize((859., 710.));
        assert_eq!(l.next_fit(0), Scale::Width);
    }
    #[test]
    fn equal_fit_factors_still_alternate_modes() {
        let mut l = Layout::new(2, (792., 612.));
        l.resize((900., 900.));
        l.toggle_fit(0);
        assert_eq!(l.scale, Scale::Page);
        let factor = l.factor;
        l.toggle_fit(0);
        assert_eq!(l.factor, factor);
        assert_eq!(l.scale, Scale::Width);
        l.resize((900., 500.));
        assert_eq!(l.factor, factor);
        l.toggle_fit(0);
        assert!(l.factor < factor);
        assert_eq!(l.scale, Scale::Page);
    }
    #[test]
    fn fit_uses_the_page_number_even_across_a_page_break() {
        let mut l = book();
        l.update(vec![(4, (510., 800.))]);
        l.y = l.top(5) - 300.;
        assert_eq!(l.current(), 4);
        assert_eq!(l.page_at(l.y + 355.), 5);
        for mode in [Scale::Width, Scale::Page, Scale::Width] {
            l.toggle_fit(l.current());
            assert_eq!(l.scale, mode);
            assert_eq!(l.current(), 4);
            let (_, y, w, h) = l.rect(4);
            assert_eq!(y, GAP);
            if mode == Scale::Page {
                assert!((h - (710. - 2. * GAP)).abs() < 0.01);
            } else {
                assert!((w - 1010.).abs() < 0.01);
            }
        }
    }
    #[test]
    fn lazy_sizes_keep_position() {
        let mut l = book();
        l.restore(Place {
            page: 8917,
            fraction: 0.44,
            x: 0.,
        });
        l.update(vec![
            (4, (912., 199.)),
            (12, (500., 1500.)),
            (8917, (400., 980.)),
        ]);
        assert_eq!(l.place().page, 8917);
        assert!((l.place().fraction - 0.44).abs() < 1e-6);
        assert_eq!(l.page_at(l.top(14)), 14);
    }
    #[test]
    fn zoom_keeps_point() {
        let mut l = book();
        l.y = 34597.;
        let xy = (360., 420.);
        let page = l.page_at(l.y + 420.);
        let p = l.at(page, xy);
        l.zoom(Scale::Custom(3.), xy);
        let q = l.at(page, xy);
        assert!((p.0 - q.0).abs() < 0.0001 && (p.1 - q.1).abs() < 0.0001);
    }
    #[test]
    fn bounded_tiles_for_zoom_and_dpi() {
        let mut l = book();
        l.zoom(Scale::Custom(8.), (520., 100.));
        let tiles = l.tiles(2.);
        assert!(!tiles.is_empty() && tiles.len() <= 9);
        for t in tiles {
            let (x, y, w, h) = t.region;
            assert!(w * h <= 2097152 && x + w <= t.full.0 && y + h <= t.full.1)
        }
    }
}
