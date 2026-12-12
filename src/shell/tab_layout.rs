// Slot widths include the transparent edges. The whole slot remains clickable.
pub(super) const STRIP_HEIGHT: f32 = 40.;
pub(super) const INSET_X: f32 = 3.;
pub(super) const INSET_Y: f32 = 6.;
pub(super) const HOVER_HEIGHT: f32 = STRIP_HEIGHT - 2. * INSET_Y;
pub(super) const START: f32 = 6. + HOVER_HEIGHT + INSET_X;
const MIN_WIDTH: f32 = 112.;
const MAX_WIDTH: f32 = 232. + 2. * INSET_X;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TabLayout {
    pub first: usize,
    pub count: usize,
    pub width: f32,
    pub overflow: bool,
}

/// The pointer stays attached to the same point on the original tab.
/// Only the preview moves until the button is released.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct TabDrag {
    pub from: usize,
    pub first: usize,
    pub origin: f32,
    pub x: f32,
}

impl TabDrag {
    fn slot(self, layout: TabLayout) -> f32 {
        let start = self.from as f32 - layout.first as f32;
        (start + (self.x - self.origin) / layout.width).clamp(0., (layout.count - 1) as f32)
    }

    pub fn target(self, layout: TabLayout) -> usize {
        self.first + self.slot(layout).round() as usize
    }

    /// Distance from the original slot, including the shifts of neighboring tabs.
    pub fn offset(self, layout: TabLayout, index: usize) -> Option<f32> {
        let slot = if index == self.from {
            self.slot(layout)
        } else {
            let pos = crate::protocol::moved_tab_index(index, self.from, self.target(layout));
            if !(self.first..self.first + layout.count).contains(&pos) {
                return None;
            }
            (pos - self.first) as f32
        };
        Some((slot - (index as f32 - layout.first as f32)) * layout.width)
    }

    /// The edge must be reached by the pointer, not just the tab's outline.
    pub fn scroll_to(self, layout: TabLayout, total: usize) -> Option<usize> {
        let right = START + layout.width * layout.count as f32;
        if self.x < START + 18. && self.first > 0 {
            Some(self.first - 1)
        } else if self.x > right - 18. && self.first + layout.count < total {
            Some(self.first + 1)
        } else {
            None
        }
    }
}

impl TabLayout {
    /// `available` is the space reserved for tabs alone. Leave any fractional
    /// pixels and any space beyond the width cap for window dragging.
    pub fn new(available: f32, total: usize, active: usize, previous_first: usize) -> Self {
        if total == 0 {
            return Self {
                first: 0,
                count: 0,
                width: 0.0,
                overflow: false,
            };
        }

        // While the window is being measured, keep one usable active tab.
        let space = if available.is_finite() {
            available.max(MIN_WIDTH)
        } else {
            MIN_WIDTH
        };
        let count = ((space / MIN_WIDTH) as usize).clamp(1, total);
        let width = (space / count as f32).floor().clamp(MIN_WIDTH, MAX_WIDTH);
        // Keep visible tabs under the pointer. Only shift the strip as far
        // as necessary when switching to a hidden tab or resizing the window.
        let active = active.min(total - 1);
        let first = previous_first.clamp(
            (active + 1).saturating_sub(count),
            active.min(total - count),
        );
        Self {
            first,
            count,
            width,
            overflow: count < total,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dragging_uses_the_grab_point_and_shifts_only_crossed_neighbors() {
        let layout = TabLayout::new(640., 4, 1, 0);
        for origin in [START + 165., START + 280.] {
            let mut d = TabDrag {
                from: 1,
                first: 0,
                origin,
                x: origin + 79.,
            };
            assert_eq!(d.target(layout), 1);
            assert_eq!(d.offset(layout, 1), Some(79.));
            d.x = origin + 81.;
            assert_eq!(d.target(layout), 2);
            assert_eq!(
                [0, 1, 2, 3].map(|i| d.offset(layout, i).unwrap()),
                [0., 81., -160., 0.]
            );
            d.x = 1600.;
            assert_eq!(d.target(layout), 3);
            assert_eq!(d.offset(layout, 1), Some(320.));
            d.x = -50.;
            assert_eq!(d.target(layout), 0);
            assert_eq!(d.offset(layout, 0), Some(160.));
            assert_eq!(d.offset(layout, 2), Some(0.));
        }
    }

    #[test]
    fn edge_scroll_previews_only_the_visible_part_of_the_final_order() {
        let layout = TabLayout::new(500., 9, 5, 3);
        let mut d = TabDrag {
            from: 5,
            first: 3,
            origin: START + 290.,
            x: START,
        };
        while let Some(first) = d.scroll_to(layout, 9) {
            d.first = first;
        }
        assert_eq!(d.target(layout), 0);
        let visible = |d: TabDrag| {
            let mut slots = [usize::MAX; 4];
            for i in 0..9 {
                if let Some(dx) = d.offset(layout, i) {
                    let slot = (i as f32 - layout.first as f32 + dx / layout.width) as usize;
                    slots[slot] = i;
                }
            }
            slots
        };
        assert_eq!(visible(d), [5, 0, 1, 2]);
        d.x = START + 200.;
        assert_eq!(d.scroll_to(layout, 9), None);
        d.x = START + 500.;
        while let Some(first) = d.scroll_to(layout, 9) {
            d.first = first;
        }
        assert_eq!(d.target(layout), 8);
        assert_eq!(visible(d), [6, 7, 8, 5]);
    }

    #[test]
    fn empty_strip_uses_no_space() {
        assert_eq!(
            TabLayout::new(f32::NAN, 0, usize::MAX, 2),
            TabLayout {
                first: 0,
                count: 0,
                width: 0.0,
                overflow: false,
            }
        );
    }

    #[test]
    fn full_strip_leaves_only_rounding_and_capped_width_to_drag() {
        let layout = TabLayout::new(701.75, 4, 3, 0);
        assert_eq!((layout.first, layout.count, layout.width), (0, 4, 175.0));
        assert!(!layout.overflow);
        assert_eq!(TabLayout::new(1200.0, 3, 0, 0).width, 238.0);
    }

    #[test]
    fn five_tab_strip_matches_reference_at_full_width() {
        let layout = TabLayout::new(1500., 5, 4, 0);
        let edges = |index: usize| {
            let slot = START + index as f32 * layout.width;
            (slot + INSET_X, slot + layout.width - INSET_X)
        };
        assert_eq!(edges(0), (40., 272.));
        assert_eq!(edges(3), (754., 986.));
        assert_eq!(edges(4), (992., 1224.));
        assert_eq!(HOVER_HEIGHT, 28.);
        assert_eq!(STRIP_HEIGHT - INSET_Y, 34.);
    }

    #[test]
    fn compressed_tabs_keep_the_same_visible_gap() {
        for space in [340., 775., 1120., 1500.] {
            let layout = TabLayout::new(space, 5, 3, 0);
            let painted = layout.width - 2. * INSET_X;
            assert_eq!(layout.width - painted, 6.);
            assert!(painted <= 232.);
            assert!(layout.width * layout.count as f32 <= space);
        }
    }

    #[test]
    fn capacity_uses_every_pixel_without_extra_controls() {
        let exact = TabLayout::new(448.0, 4, 3, 0);
        assert_eq!(
            (exact.count, exact.width, exact.overflow),
            (4, 112.0, false)
        );
        let below = TabLayout::new(447.75, 4, 3, 0);
        assert_eq!((below.count, below.width, below.overflow), (3, 149.0, true));
        assert_eq!(below.first, 1);
    }

    #[test]
    fn overflow_only_scrolls_to_reveal_hidden_tabs() {
        for (active, first) in [(0, 0), (1, 1), (5, 3), (8, 5), (9, 6), (usize::MAX, 6)] {
            let layout = TabLayout::new(500.0, 10, active, 3);
            assert_eq!(
                (layout.first, layout.count, layout.width),
                (first, 4, 125.0)
            );
            assert!(layout.overflow);
        }
    }

    #[test]
    fn visible_tabs_hold_position_until_the_window_can_fit_more() {
        for active in 3..7 {
            assert_eq!(TabLayout::new(500.0, 10, active, 3).first, 3);
        }
        assert_eq!(TabLayout::new(896.0, 10, 6, 3).first, 2);
        assert_eq!(TabLayout::new(1120.0, 10, 6, 2).first, 0);
    }

    #[test]
    fn invalid_or_tiny_measurements_keep_one_active_tab() {
        for space in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1.0, 0.0, 111.9] {
            let layout = TabLayout::new(space, 3, 1, 0);
            assert_eq!((layout.first, layout.count, layout.width), (1, 1, 112.0));
            assert!(layout.overflow);
        }
    }
}
