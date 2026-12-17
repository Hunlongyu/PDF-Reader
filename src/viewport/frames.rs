//! The translated paper and the shell's text share the PDF's exact rectangles.
//! A page can have several tiles. Include it once and exclude prefetch requests.
use super::*;
use crate::protocol::ParallelFrames;

const MAX_FRAMES: usize = 12;

#[derive(Default)]
pub(super) struct Frames {
    visible: Vec<(usize, Rect)>,
    sent: ParallelFrames,
}

impl Frames {
    pub(super) fn collect(&mut self, l: &Layout, tiles: &[Tile]) -> &[(usize, Rect)] {
        self.visible.clear();
        self.visible
            .extend(tiles.chunk_by(|a, b| a.page == b.page).map(|group| {
                let page = group[0].page;
                (page, l.rect(page))
            }));
        &self.visible
    }

    fn changed(&mut self, page: usize, rotation: u8, view: Point) -> Option<&ParallelFrames> {
        // Paint every visible sheet. Only send a bounded window around the
        // current page when zoomed far out on a document with tiny sheets.
        let index = self.visible.partition_point(|(i, _)| *i < page);
        let start = index
            .saturating_sub(MAX_FRAMES / 2)
            .min(self.visible.len().saturating_sub(MAX_FRAMES));
        let pages = &self.visible[start..self.visible.len().min(start + MAX_FRAMES)];
        let sent = &mut self.sent;
        if sent.page == page
            && sent.rotation == rotation
            && sent.view == view
            && sent.pages == pages
        {
            return None;
        }
        sent.page = page;
        sent.rotation = rotation;
        sent.view = view;
        sent.pages.clear();
        sent.pages.extend_from_slice(pages);
        Some(sent)
    }
}

impl Reader {
    pub(super) fn publish_frames(&mut self) {
        // Publish after state, even while translations are loading or a page
        // has no text. The watch for paragraph selections is independent.
        if self.parallel_split
            && let (Some(l), Some(state)) = (&self.layout, &self.last_state)
            && let Some(page) = state.page.checked_sub(1)
            && let Some(frame) = self.parallel_frames.changed(page, l.rotation, l.view)
        {
            self.cx.emit("parallelFrames", json!(frame));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(frames: &mut Frames, layout: &Layout) -> Option<ParallelFrames> {
        frames.collect(layout, &layout.tiles(1.));
        let next = frames.changed(layout.current(), layout.rotation, layout.view)?;
        Some(serde_json::from_value(json!(next)).unwrap())
    }

    #[test]
    fn adjacent_sheets_use_viewport_coordinates_even_at_a_page_break() {
        let mut l = Layout::new(6, (420., 400.));
        l.scale = Scale::Custom(0.75);
        l.resize((460., 680.));
        l.update(vec![(1, (290., 230.)), (2, (330., 280.))]);
        l.y = l.top(1) - 42.;
        let mut frames = Frames::default();
        let first = render(&mut frames, &l).unwrap();
        assert_eq!(first.page, 1);
        assert_eq!(first.view, l.view);
        assert_eq!(first.rotation, 0);
        assert_eq!(
            first.pages,
            (0..4).map(|i| (i, l.rect(i))).collect::<Vec<_>>()
        );
        assert_eq!(
            json!(&first)["pages"][1],
            json!([1, [85., 42., 290., 230.]])
        );
        assert_eq!(render(&mut frames, &l), None);
        // Closing and reopening a split must notify a fresh text layer.
        assert_eq!(render(&mut Frames::default(), &l), Some(first));
    }

    #[test]
    fn tiled_pages_report_once_and_follow_fractional_pan_zoom_and_rotation() {
        let mut l = Layout::new(20, (1000., 1300.));
        l.scale = Scale::Custom(3.);
        l.resize((2000., 1400.));
        l.y = l.top(4) + 100.;
        l.x = 100.;
        assert!(l.tiles(1.).len() > 1);
        let mut frames = Frames::default();
        let first = render(&mut frames, &l).unwrap();
        assert_eq!(first.pages, vec![(4, l.rect(4))]);
        assert_eq!(render(&mut frames, &l), None);
        l.x += 0.125;
        l.y += 0.25;
        let moved = render(&mut frames, &l).unwrap();
        assert_eq!(moved.pages, vec![(4, (-1100.125, -100.25, 4000., 5200.))]);
        l.zoom(Scale::Custom(2.), (1000., 700.));
        assert_eq!(
            render(&mut frames, &l).unwrap().pages,
            vec![(3, l.rect(3)), (4, l.rect(4))]
        );
        for rotation in [1, 2, 3, 0] {
            l.rotate(true);
            let rotated = render(&mut frames, &l).unwrap();
            assert_eq!(rotated.rotation, rotation);
            assert_eq!(rotated.page, l.current());
            assert!(rotated.pages.contains(&(l.current(), l.rect(l.current()))));
            assert_eq!(render(&mut frames, &l), None);
        }
    }

    #[test]
    fn many_visible_pages_are_painted_but_the_text_window_is_bounded() {
        let mut l = Layout::new(120, (60., 12.));
        l.scale = Scale::Custom(0.75);
        l.resize((420., 1200.));
        let mut frames = Frames::default();
        for y in [0., l.top(30), l.max_y()] {
            l.y = y;
            let msg = render(&mut frames, &l).unwrap();
            assert!(frames.visible.len() > MAX_FRAMES);
            assert_eq!(msg.pages.len(), MAX_FRAMES);
            assert!(msg.pages.contains(&(l.current(), l.rect(l.current()))));
            assert!(msg.pages.windows(2).all(|pair| pair[0].0 + 1 == pair[1].0));
        }
    }

    #[test]
    fn empty_paper_still_publishes_page_rotation_and_clip_changes() {
        let mut frames = Frames::default();
        let mut l = Layout::new(4, (600., 420.));
        l.resize((600., 400.));
        frames.collect(&l, &[]);
        assert!(frames.changed(0, 0, l.view).unwrap().pages.is_empty());
        assert!(frames.changed(0, 0, l.view).is_none());
        assert!(frames.changed(1, 0, l.view).is_some());
        assert!(frames.changed(1, 2, l.view).is_some());
        assert!(frames.changed(1, 2, (500., 400.)).is_some());
    }
}
