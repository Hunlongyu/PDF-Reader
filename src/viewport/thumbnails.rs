use super::*;

// Preserve the original position and density at the default sidebar width.
// Shrink the margins proportionally on narrow rails, then keep them constant.
const BASE_WIDTH: f32 = 116.;
const BASE_HEIGHT: f32 = 142.;
const ROW_PADDING: f32 = 42.;
const THUMB_PIXELS: f32 = (4 * 1024 * 1024 / 4) as f32;

#[derive(Clone, Copy)]
pub(super) struct ThumbSlot {
    width: f32,
    height: f32,
}

impl ThumbSlot {
    pub(super) fn new(rail: f32, max_aspect: f32) -> Self {
        let width = (rail - (DEFAULT_RAIL - BASE_WIDTH))
            .max(rail * BASE_WIDTH / DEFAULT_RAIL)
            .round()
            .max(1.);
        // Use shorter rows for landscape documents. Mixed page sizes still
        // share a single stride, so scrolling and hit testing stay O(1).
        let height = (width * max_aspect.clamp(0.5, BASE_HEIGHT / BASE_WIDTH))
            .round()
            .max(1.);
        Self { width, height }
    }

    pub(super) fn row(self) -> f32 {
        self.height + ROW_PADDING
    }

    pub(super) fn bounds(self, rail: f32, top: f32, (pw, ph): Point) -> Rect {
        let scale = (self.width / pw).min(self.height / ph);
        let w = (pw * scale).round().max(1.);
        let h = (ph * scale).round().max(1.);
        let x = ((rail - w) * 0.5).floor();
        let y = (top + 11. + (self.height - h) * 0.5).floor();
        (x, y, w, h)
    }

    // Budget for two partial rows at the edges. Keep the same resolution as
    // the list scrolls, even when only one of those rows is visible.
    pub(super) fn pixel_scale(self, view: f32, dpi: f32) -> f32 {
        let rows = (view / self.row()).ceil() + 1.;
        dpi.min((THUMB_PIXELS / (rows * self.width * self.height)).sqrt())
    }
}

pub(super) fn row_visible(index: usize, row: f32, scroll: f32, view: f32) -> bool {
    let top = index as f32 * row;
    top >= scroll - 0.5 && top + row.min(view) <= scroll + view + 0.5
}

/// Keep a manually browsed list anchored to its first visible row. Follow
/// the selected page on navigation or if it was in view before resizing.
pub(super) fn scroll_offset(
    scroll: f32,
    old_row: f32,
    row: f32,
    view: f32,
    previous: Option<usize>,
    selected: usize,
) -> f32 {
    let top = selected as f32 * row;
    let resized = old_row > 0. && old_row != row;
    let was_visible = row_visible(selected, old_row, scroll, view);
    let offset = if resized {
        scroll / old_row * row
    } else {
        scroll
    };
    if previous != Some(selected) || (resized && was_visible) {
        offset.clamp(top - (view - row).max(0.), top)
    } else {
        offset
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnails_grow_with_the_rail_and_leave_room_for_the_page_number() {
        for page in [(612., 792.), (595., 842.), (842., 595.), (300., 1700.)] {
            let mut last = (0., 0.);
            for rail in [MIN_RAIL, DEFAULT_RAIL, 304., MAX_RAIL] {
                let slot = ThumbSlot::new(rail, page.1 / page.0);
                let (x, y, w, h) = slot.bounds(rail, HEAD, page);
                assert!(w > last.0 && h > last.1);
                assert!((w / h - page.0 / page.1).abs() < 0.02);
                assert!((x + w / 2. - rail / 2.).abs() <= 0.5);
                assert!(x + w + 4. <= rail - RAIL_TRACK);
                assert!(y - 4. >= HEAD && y + h + 4. < HEAD + slot.row() - 26.);
                last = (w, h);
            }
        }
        let slot = ThumbSlot::new(DEFAULT_RAIL, 792. / 612.);
        assert_eq!(slot.row(), 184.);
        assert_eq!(
            slot.bounds(DEFAULT_RAIL, 0., (612., 792.)),
            (46., 11., 110., 142.)
        );
    }

    #[test]
    fn resizing_keeps_navigation_and_independent_sidebar_scroll_distinct() {
        let old = ThumbSlot::new(DEFAULT_RAIL, 1.4).row();
        let new = ThumbSlot::new(304., 1.4).row();
        let view = 670.;
        let scrolled = scroll_offset(75.25 * old, old, new, view, Some(0), 0);
        assert!((scrolled / new - 75.25).abs() < 0.001);
        let pinned = scroll_offset(0., old, new, view, Some(2), 2);
        assert_eq!(pinned + view, 3. * new);
        // Click in the lower half of the selected thumbnail.
        assert_eq!(((view - 75. + pinned) / new) as usize, 2);
        assert_eq!(scroll_offset(pinned, new, new, view, Some(2), 0), 0.);
        assert_eq!(scroll_offset(0., old, new, 220., None, 0), 0.);
    }

    #[test]
    fn high_dpi_thumbnail_targets_stay_within_four_mib() {
        for rail in [MIN_RAIL, DEFAULT_RAIL, 304., MAX_RAIL] {
            for aspect in [0.7, 1., 1.41] {
                let slot = ThumbSlot::new(rail, aspect);
                for view in [250., 675., 1440., 2160.] {
                    let rows = (view / slot.row()).ceil() + 1.;
                    let scale = slot.pixel_scale(view, 3.);
                    let pixels = (slot.width * scale).floor() * (slot.height * scale).floor();
                    assert!(scale <= 3. && pixels * rows <= THUMB_PIXELS);
                }
            }
        }
    }
}
