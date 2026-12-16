//! A one-shot OCR gesture. Only the document worker renders the selected area.
use super::*;
use crate::{
    ocr::Tier,
    protocol::{OcrMode, ProTextRange},
};

pub(super) struct Region {
    id: u64,
    tier: Tier,
}

// Both the overlay and the request use this rectangle on the original,
// unrotated page. A drag can end outside the page, but cannot span pages.
pub(super) fn bounds(layout: &Layout, page: usize, start: Point, local: Point) -> Option<Rect> {
    let (w, h) = layout.document_size(page);
    let end = layout.at(
        page,
        (
            local.0.clamp(0., layout.view.0),
            local.1.clamp(0., layout.view.1),
        ),
    );
    let axis = |a: f32, b: f32| {
        let (a, b) = (a.clamp(0., 1.), b.clamp(0., 1.));
        (a.min(b), (a - b).abs())
    };
    let (x, width) = axis(start.0, end.0);
    let (y, height) = axis(start.1, end.1);
    // Ignore a click or a thin accidental drag. Stay armed for the next try.
    (width * w * layout.factor >= 3. && height * h * layout.factor >= 3.)
        .then_some((x, y, width, height))
}

impl Region {
    fn request(self, page: usize, rect: Rect) -> ProTextRange {
        ProTextRange {
            id: self.id,
            page,
            last_page: page,
            start: 0,
            end: None,
            ocr: OcrMode::Region(rect),
            tier: self.tier,
        }
    }
}

impl Reader {
    pub(super) fn arm_region(&mut self, arg: &Value) {
        let Ok((id, tier)) = <(u64, Tier)>::deserialize(arg) else {
            return;
        };
        self.cancel_region();
        if self.layout.is_none() || self.panel != Panel::Tool || self.columns().right == 0. {
            self.cx.emit("ocrRegion", json!([id, false]));
            return;
        }
        self.image_copy.dismiss();
        self.clear_selection();
        self.region = Some(Region { id, tier });
    }

    pub(super) fn cancel_region(&mut self) {
        if let Some(region) = self.region.take() {
            if matches!(self.drag, Drag::Region { .. }) {
                self.drag = Drag::None;
            }
            self.cx.emit("ocrRegion", json!([region.id, false]));
        }
    }

    pub(super) fn finish_region(&mut self, page: usize, start: Point, local: Point) {
        self.drag = Drag::None;
        let Some(layout) = &self.layout else { return };
        if let Some(rect) = bounds(layout, page, start, local)
            && let Some(region) = self.region.take()
        {
            self.cx.emit("ocrRegion", json!([region.id, true]));
            self.send(Request::ProText(region.request(page, rect)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_follows_the_pointer_at_all_rotations_and_zoom_levels() {
        for turn in 0..4 {
            let mut layout = Layout::oriented(2, (640., 800.), turn);
            layout.resize((1100., 1000.));
            for scale in [0.5, 1., 2.] {
                layout.zoom(Scale::Custom(scale), (550., 300.));
                let (x, y, width, height) = layout.rect(0);
                let a = (420., 210.);
                let b = (630., 340.);
                for (from, to) in [(a, b), (b, a)] {
                    let start = layout.at(0, from);
                    let rect = bounds(&layout, 0, start, to).unwrap();
                    let (u, v, w, h) = layout.display_rect(rect);
                    assert!((x + u * width - a.0).abs() < 0.001);
                    assert!((y + v * height - a.1).abs() < 0.001);
                    assert!((w * width - (b.0 - a.0)).abs() < 0.001);
                    assert!((h * height - (b.1 - a.1)).abs() < 0.001);
                }
            }
        }
    }

    #[test]
    fn a_region_stays_on_the_anchor_page_and_never_falls_back_to_full_page() {
        let mut layout = Layout::oriented(2, (320., 400.), 0);
        layout.resize((800., 900.));
        layout.zoom(Scale::Custom(1.), (0., 0.));
        let (x, y, w, h) = layout.rect(0);
        let start = (0.5, 0.25);
        let click = (x + w * 0.5, y + h * 0.25);
        assert_eq!(bounds(&layout, 0, start, click), None);
        assert_eq!(bounds(&layout, 0, start, (click.0 + 2., 900.)), None);
        let rect = bounds(&layout, 0, start, (850., 1200.)).unwrap();
        assert_eq!(rect, (0.5, 0.25, 0.5, 0.75));
        let request = Region {
            id: 42,
            tier: Tier::Small,
        }
        .request(3, rect);
        assert_eq!((request.id, request.page, request.last_page), (42, 3, 3));
        assert_eq!(request.tier, Tier::Small);
        assert!(matches!(request.ocr, OcrMode::Region(r) if r == rect));
    }

    #[test]
    fn dragging_into_a_sidebar_stops_at_the_visible_edge_of_a_zoomed_scan() {
        let mut layout = Layout::oriented(1, (640., 800.), 3);
        layout.resize((500., 400.));
        layout.zoom(Scale::Custom(2.), (250., 200.));
        let start = layout.at(0, (250., 200.));
        let visible = bounds(&layout, 0, start, (500., 400.)).unwrap();
        assert_eq!(bounds(&layout, 0, start, (680., 640.)), Some(visible));
        assert_eq!(
            bounds(&layout, 0, start, (-90., -120.)),
            bounds(&layout, 0, start, (0., 0.))
        );
    }
}
