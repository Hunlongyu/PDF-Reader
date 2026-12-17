//! Shared geometry for native painting, hit testing and shell overlays.
use super::*;

pub(super) const DEFAULT_PANEL: f32 = 312.;
pub(super) const MIN_PANEL: f32 = 220.;
pub(super) const MAX_PANEL: f32 = 520.;
pub(super) const RESULT_ROW: f32 = 58.;
// Leave the quick-find field and the document scrollbar unobstructed.
const MIN_DOCUMENT: f32 = 350.;
const BOTH_MIN: f32 = MIN_RAIL + MIN_DOCUMENT + MIN_PANEL;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Side {
    Left,
    Right,
}

impl Side {
    pub(super) fn distance(self, x: f32, width: f32) -> f32 {
        match self {
            Self::Left => x,
            Self::Right => width - x,
        }
    }

    pub(super) fn default_width(self) -> f32 {
        match self {
            Self::Left => DEFAULT_RAIL,
            Self::Right => DEFAULT_PANEL,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Columns {
    viewport: f32,
    pub(super) left: f32,
    pub(super) right: f32,
    #[cfg(feature = "pro")]
    split: bool,
}

impl Columns {
    fn layout(viewport: f32, left: Option<f32>, right: Option<f32>, compact_side: Side) -> Self {
        // Show the last requested side in a narrow window. Keep both open
        // preferences intact so widening the window restores the other side.
        let (left, right) = match (left, right) {
            (Some(_), Some(_)) if viewport < BOTH_MIN => match compact_side {
                Side::Left => (left, None),
                Side::Right => (None, right),
            },
            pair => pair,
        };
        let mut left = left.map_or(0., |w| rail_width(w, viewport));
        let right = right.map_or(0., |w| {
            let budget = (viewport - MIN_DOCUMENT).floor().max(0.);
            let reserve = if left > 0. { MIN_RAIL } else { 0. };
            let width = w
                .round()
                .clamp(MIN_PANEL, MAX_PANEL)
                .min((viewport * 0.45).floor())
                .min(budget - reserve);
            left = left.min(budget - width);
            width
        });
        Self {
            viewport,
            left,
            right,
            #[cfg(feature = "pro")]
            split: false,
        }
    }

    #[cfg(feature = "pro")]
    fn with_split(mut self, split: bool) -> Self {
        self.split = split;
        self
    }

    // Keep the actual panel edge independent of the translation overlay.
    pub(super) fn end(self) -> f32 {
        self.viewport - self.right
    }

    pub(super) fn document_width(self) -> f32 {
        let available = self.end() - self.left;
        #[cfg(feature = "pro")]
        if self.split {
            return (available * 0.5).floor();
        }
        available
    }

    pub(super) fn document_end(self) -> f32 {
        self.left + self.document_width()
    }

    pub(super) fn translation_at(self, x: f32) -> bool {
        (self.document_end()..self.end()).contains(&x)
    }

    pub(super) fn width(self, side: Side) -> f32 {
        match side {
            Side::Left => self.left,
            Side::Right => self.right,
        }
    }

    pub(super) fn divider(self, x: f32) -> Option<Side> {
        if splitter_hit(self.left, x) {
            Some(Side::Left)
        } else if self.right > 0.
            && (self.end() - SCROLL_INSET..self.end() + SPLITTER_OUTER).contains(&x)
            && !self.translation_at(x)
        {
            // Keep the clickable thumb of the document scrollbar clear.
            Some(Side::Right)
        } else {
            None
        }
    }
}

// A fit zoom can change by a factor of two when opening the translation.
// Keep the line at Layout::current's reading point, including at high page
// numbers where converting the absolute document offset to f32 loses lines.
#[cfg(feature = "pro")]
fn resize_split(l: &mut Layout, area: Point) {
    if l.view == area {
        return;
    }
    let page = l.current();
    let top = l.top(page);
    let offset = (l.y - top + f64::from(l.view.1 * 0.32)) / f64::from(l.factor);
    let at_heading = l.y == 0. || (top - f64::from(crate::layout::GAP)..=top + 1.).contains(&l.y);
    let at_end = l.y > 0. && l.y >= l.max_y() - 1.;
    l.resize(area);
    if at_end {
        l.y = l.max_y();
    } else {
        if !at_heading {
            l.y = l.top(page) + offset * f64::from(l.factor) - f64::from(l.view.1 * 0.32);
        }
        if page + 1 < l.pages.len() && l.y >= l.max_y() - 1. {
            l.y = (l.max_y() - 2.).max(0.);
        }
        l.clamp()
    }
}

impl Reader {
    #[cfg(feature = "pro")]
    pub(super) fn set_parallel_split(&mut self, enabled: bool) {
        if self.parallel_split == enabled {
            return;
        }
        self.parallel_split = enabled;
        self.parallel_frames = Default::default();
        self.zoom_burst.wait_until = None;
        self.rail_current = None;
        // A zoom or a passage command can arrive before the next paint.
        let area = self.area();
        if let Some(l) = &mut self.layout {
            resize_split(l, area);
        }
    }

    pub(super) fn resize_document(&mut self, area: Point) {
        if let Some(l) = &mut self.layout {
            #[cfg(feature = "pro")]
            if self.parallel_split {
                return resize_split(l, area);
            }
            l.resize(area);
        }
    }

    fn columns_at(&self, drag: Drag) -> Columns {
        let mut left = self.preferred_rail;
        let mut right = self.preferred_panel;
        if let Drag::Resize { side, width, .. } = drag {
            match side {
                Side::Left => left = width,
                Side::Right => right = width,
            }
        }
        let loaded =
            self.layout.is_some() || (self.tabs.current().is_some() && self.open_error.is_none());
        let columns = Columns::layout(
            self.size.0,
            (loaded && self.sidebar.open).then_some(left),
            (loaded && self.panel != Panel::Closed).then_some(right),
            self.compact_side,
        );
        #[cfg(feature = "pro")]
        let columns = columns.with_split(self.parallel_split && self.layout.is_some());
        columns
    }

    pub(super) fn columns(&self) -> Columns {
        self.columns_at(self.drag)
    }

    pub(super) fn rail(&self) -> f32 {
        self.columns().left
    }

    pub(super) fn active_divider(&self, x: f32) -> Option<Side> {
        match self.drag {
            Drag::Resize { side, .. } => Some(side),
            Drag::None => self.columns().divider(x),
            _ => None,
        }
    }

    pub(super) fn resize_width(&self, side: Side, x: f32, grab: f32) -> f32 {
        let width = side.distance(x, self.size.0) - grab;
        self.columns_at(Drag::Resize { side, grab, width })
            .width(side)
    }

    pub(super) fn results_max(&self) -> f32 {
        (self.search.hits.len() as f32 * RESULT_ROW + HEAD - self.size.1).max(0.)
    }

    pub(super) fn results_bar(&self) -> Option<Bar> {
        Bar::new(
            (
                self.size.0 - RAIL_TRACK,
                HEAD,
                RAIL_TRACK,
                self.size.1 - HEAD,
            ),
            false,
            self.search.scroll.into(),
            self.results_max().into(),
        )
    }

    pub(super) fn result_at(&self, y: f32) -> Option<usize> {
        if self.panel != Panel::Search || y < HEAD || y >= self.size.1 {
            return None;
        }
        let row = ((y - HEAD + self.search.scroll) / RESULT_ROW) as usize;
        self.search.order().hit(row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_results_preserves_navigation_and_space_for_find() {
        let both = |w| Columns::layout(w, Some(DEFAULT_RAIL), Some(DEFAULT_PANEL), Side::Right);
        let wide = both(1200.);
        assert_eq!((wide.left, wide.end()), (202., 888.));
        assert_eq!(both(580.).left, 0.);
        assert_eq!(both(580.).right, 230.);
        assert_eq!(
            Columns::layout(580., Some(DEFAULT_RAIL), None, Side::Right).left,
            202.
        );
        for w in 578..1600 {
            let w = w as f32;
            for left in [None, Some(MIN_RAIL), Some(MAX_RAIL)] {
                for right in [MIN_PANEL, DEFAULT_PANEL, MAX_PANEL] {
                    let c = Columns::layout(w, left, Some(right), Side::Right);
                    assert!(c.left == 0. || c.left >= MIN_RAIL);
                    assert!(c.right >= MIN_PANEL);
                    assert!(c.end() - c.left >= MIN_DOCUMENT);
                }
            }
        }
    }

    #[test]
    fn compact_navigation_only_temporarily_hides_results() {
        let layout = |width, side| Columns::layout(width, Some(210.), Some(290.), side);
        let navigation = layout(580., Side::Left);
        assert_eq!((navigation.left, navigation.right), (210., 0.));
        let results = layout(580., Side::Right);
        assert_eq!((results.left, results.right), (0., 230.));
        for priority in [Side::Left, Side::Right] {
            let both = layout(1100., priority);
            assert_eq!((both.left, both.right), (210., 290.));
        }
        assert_eq!(Columns::layout(580., None, Some(290.), Side::Left), results);
        assert_eq!(
            Columns::layout(580., Some(210.), None, Side::Right),
            navigation
        );
    }

    #[test]
    fn resizing_either_side_keeps_the_active_page_anchored() {
        let mut doc = Layout::new(80, (595., 842.));
        doc.scale = Scale::Width;
        doc.resize((1100., 720.));
        doc.restore(Place {
            page: 27,
            fraction: 0.4,
            x: 0.,
        });
        for (window, left, right) in [
            (1100., Some(202.), Some(312.)),
            (1100., Some(225.), Some(350.)),
            (580., Some(225.), Some(350.)),
            (1100., None, Some(350.)),
            (1100., Some(225.), None),
        ] {
            let c = Columns::layout(window, left, right, Side::Right);
            doc.resize(doc.reading_area((c.end() - c.left, 720.), SCROLL_TRACK));
            let anchor = doc.place();
            assert_eq!(anchor.page, 27);
            assert!((anchor.fraction - 0.4).abs() < 1e-8);
        }
    }

    #[test]
    fn right_divider_does_not_consume_document_thumb() {
        let c = Columns::layout(1200., Some(DEFAULT_RAIL), Some(DEFAULT_PANEL), Side::Right);
        assert_eq!(c.divider(c.left), Some(Side::Left));
        assert_eq!(c.divider(c.end()), Some(Side::Right));
        assert_eq!(c.divider(c.end() - SCROLL_INSET - 0.1), None);
        assert_eq!(c.divider(c.end() + SPLITTER_OUTER), None);
        assert_eq!(
            Columns::layout(1200., None, None, Side::Right).divider(1199.),
            None
        );
        assert_eq!(Side::Right.distance(c.end() - 90., 1200.), c.right + 90.);
    }

    #[cfg(feature = "pro")]
    #[test]
    fn split_only_divides_the_paper_and_keeps_real_panel_edges() {
        for (width, left, right) in [
            (1201., Some(202.), Some(312.)),
            (1201., Some(202.), None),
            (1201., None, None),
            (580., Some(202.), Some(312.)),
            (1201.75, None, Some(351.)),
        ] {
            let full = Columns::layout(width, left, right, Side::Right);
            let c = full.with_split(true);
            assert_eq!((c.left, c.right), (full.left, full.right));
            assert_eq!(c.end(), full.end());
            assert_eq!(
                c.document_width(),
                ((width - c.left - c.right) / 2.).floor()
            );
            let boundary = c.document_end();
            assert!(!c.translation_at(boundary - 0.1));
            assert!(c.translation_at(boundary));
            assert!(c.translation_at(c.end() - 0.1));
            assert!(!c.translation_at(c.end()));
            assert_eq!(c.divider(boundary), None);
            assert_eq!(c.divider(c.end() - 0.1), None);
            if c.right > 0. {
                assert_eq!(c.divider(c.end()), Some(Side::Right));
            }
            assert_eq!(c.with_split(false), full);
            assert!(!full.translation_at(boundary));
        }
    }

    #[cfg(feature = "pro")]
    #[test]
    fn split_preserves_the_reading_point_under_fit_and_fixed_zoom() {
        let page = 30_000;
        let full = Columns::layout(1401., Some(202.), Some(312.), Side::Right);
        for rotation in 0..4 {
            for scale in [Scale::Width, Scale::Custom(1.5)] {
                let mut l = Layout::oriented(page + 4, (610., 840.), rotation);
                l.scale = scale;
                l.resize(l.reading_area((full.document_width(), 710.), SCROLL_TRACK));
                let factor = l.factor;
                l.restore(Place {
                    page,
                    fraction: 0.21,
                    x: 28.,
                });
                let reading = |l: &Layout| l.at(page, (l.view.0 * 0.5, l.view.1 * 0.32));
                let initial = reading(&l);
                for c in [full.with_split(true), full] {
                    let area = l.reading_area((c.document_width(), 710.), SCROLL_TRACK);
                    resize_split(&mut l, area);
                    assert_eq!(l.current(), page);
                    assert_eq!(l.scale, scale);
                    assert!((initial.0 - reading(&l).0).abs() < 1e-5);
                    assert!((initial.1 - reading(&l).1).abs() < 1e-5);
                    assert_eq!(c.left + l.view.0 + SCROLL_TRACK, c.document_end());
                    if scale == Scale::Custom(1.5) {
                        assert_eq!(l.factor, factor);
                        assert_eq!(l.view.1, 710. - SCROLL_TRACK);
                    }
                }
                assert_eq!(l.factor, factor);
            }
        }
    }

    #[cfg(feature = "pro")]
    #[test]
    fn split_keeps_page_headings_and_document_ends_in_view() {
        let mut l = Layout::new(15, (600., 820.));
        l.scale = Scale::Width;
        l.resize((1000., 720.));
        for page in [0, 8] {
            l.restore(Place {
                page,
                ..Place::default()
            });
            for width in [420., 1000.] {
                resize_split(&mut l, (width, 720.));
                assert_eq!(l.current(), page);
                assert_eq!(
                    l.place(),
                    Place {
                        page,
                        ..Place::default()
                    }
                );
            }
        }
        l.y = l.max_y();
        for width in [420., 1000.] {
            resize_split(&mut l, (width, 720.));
            assert_eq!(l.y, l.max_y());
        }
        // A very wide document can fit several pages above the reading point.
        let mut wide = Layout::new(20, (1000., 100.));
        wide.scale = Scale::Width;
        wide.resize((420., 720.));
        assert!(wide.current() > 0);
        resize_split(&mut wide, (1000., 720.));
        assert_eq!(wide.y, 0.);
    }
}
