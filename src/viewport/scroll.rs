use super::*;

const END_PAD: f32 = 2.;

/// Drawing, track clicks and captured drags share one set of bounds.
#[derive(Debug, Clone, Copy)]
pub(super) struct Bar {
    pub(super) track: Rect,
    pub(super) thumb: Rect,
    horizontal: bool,
}

impl Bar {
    pub(super) fn new(track: Rect, horizontal: bool, offset: f64, range: f64) -> Option<Self> {
        let (x, y, width, height) = track;
        let (start, extent, thickness) = if horizontal {
            (x, width, height)
        } else {
            (y, height, width)
        };
        let inner = extent - 2. * END_PAD;
        if range < 1. || inner <= 1. || thickness <= 2. * SCROLL_INSET {
            return None;
        }
        let length = (inner * extent / (extent + range as f32))
            .max(28.)
            .min(inner - 1.);
        let pos = start + END_PAD + (inner - length) * (offset / range).clamp(0., 1.) as f32;
        let breadth = thickness - 2. * SCROLL_INSET;
        let thumb = if horizontal {
            (pos, y + SCROLL_INSET, length, breadth)
        } else {
            (x + SCROLL_INSET, pos, breadth, length)
        };
        Some(Self {
            track,
            thumb,
            horizontal,
        })
    }

    fn axis(&self, r: Rect) -> (f32, f32) {
        if self.horizontal {
            (r.0, r.2)
        } else {
            (r.1, r.3)
        }
    }

    pub(super) fn grab(&self, at: f32) -> f32 {
        let (start, len) = self.axis(self.thumb);
        if (start..=start + len).contains(&at) {
            at - start
        } else {
            len * 0.5
        }
    }

    pub(super) fn fraction(&self, at: f32, grab: f32) -> f32 {
        let (start, extent) = self.axis(self.track);
        let (_, len) = self.axis(self.thumb);
        ((at - start - END_PAD - grab) / (extent - 2. * END_PAD - len)).clamp(0., 1.)
    }
}

impl Reader {
    pub(super) fn rail_bar(&self) -> Option<Bar> {
        let rail = self.rail();
        if rail < RAIL_TRACK {
            return None;
        }
        let top = self.list_top();
        Bar::new(
            (rail - RAIL_TRACK, top, RAIL_TRACK, self.size.1 - top),
            false,
            self.rail_scroll.into(),
            self.rail_max().into(),
        )
    }

    pub(super) fn scroll_bar(&self) -> Option<Bar> {
        let l = self.layout.as_ref()?;
        Bar::new(
            (
                self.columns().document_end() - SCROLL_TRACK,
                0.,
                SCROLL_TRACK,
                l.view.1,
            ),
            false,
            l.y,
            l.max_y(),
        )
    }

    pub(super) fn horizontal_bar(&self) -> Option<Bar> {
        let l = self.layout.as_ref()?;
        let range = l.max_x();
        if range < 1. {
            return None;
        }
        Bar::new(
            (
                self.rail(),
                self.size.1 - SCROLL_TRACK,
                l.view.0,
                SCROLL_TRACK,
            ),
            true,
            (l.x + range).into(),
            (2. * range).into(),
        )
    }

    pub(super) fn gutter_axes(&self, (x, y): Point) -> (bool, bool) {
        self.layout.as_ref().map_or((false, false), |l| {
            (x >= self.rail() + l.view.0, y >= l.view.1)
        })
    }

    pub(super) fn in_gutter(&self, p: Point) -> bool {
        self.gutter_axes(p) != (false, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_and_document_have_the_same_outer_inset() {
        for w in [MIN_RAIL, DEFAULT_RAIL, MAX_RAIL] {
            let bar = Bar::new((w - RAIL_TRACK, HEAD, RAIL_TRACK, 400.), false, 0., 100.).unwrap();
            let (x, _, width, _) = bar.thumb;
            assert_eq!(width, 5.);
            assert_eq!(x + width, w - SCROLL_INSET);
            assert!(!splitter_hit(w, x + width - 0.1));
            assert!(splitter_hit(w, x + width));
        }
        let bar = Bar::new((586., 0., SCROLL_TRACK, 400.), false, 0., 100.).unwrap();
        assert_eq!(bar.thumb.0 + bar.thumb.2, 600. - SCROLL_INSET);
    }

    #[test]
    fn scrollbar_drag_preserves_grab_point_and_reaches_both_ends() {
        for (track, horizontal) in [
            ((191., HEAD, RAIL_TRACK, 550.), false),
            ((786., 0., SCROLL_TRACK, 586.), false),
            ((202., 586., 584., SCROLL_TRACK), true),
        ] {
            assert!(Bar::new(track, horizontal, 0., 0.).is_none());
            for range in [2., 300., 100_000_000.] {
                let bar = Bar::new(track, horizontal, 0.25 * range, range).unwrap();
                let (pos, len) = bar.axis(bar.thumb);
                let (origin, extent) = bar.axis(track);
                let at = pos + 0.8 * len;
                let grab = bar.grab(at);
                assert!((bar.fraction(at, grab) - 0.25).abs() < 0.001);
                assert_eq!(bar.fraction(origin, grab), 0.);
                assert_eq!(bar.fraction(origin + extent, grab), 1.);
                assert_eq!(bar.grab(origin), len * 0.5);
            }
        }
    }

    #[test]
    fn gutters_share_a_corner_without_covering_pages() {
        let mut l = Layout::new(1, (360., 450.));
        l.scale = Scale::Custom(1.);
        // At 100% this page including margins measures 512 by 632.
        for (outer, view) in [
            ((600., 700.), (600., 700.)),
            ((600., 500.), (586., 500.)),
            ((500., 700.), (500., 686.)),
            ((520., 500.), (506., 486.)),
            ((500., 640.), (486., 626.)),
        ] {
            assert_eq!(l.reading_area(outer, SCROLL_TRACK), view);
            l.resize(view);
            assert_eq!(l.max_x() >= 1., view.1 < outer.1);
            assert_eq!(l.max_y() >= 1., view.0 < outer.0);
        }
    }
}
