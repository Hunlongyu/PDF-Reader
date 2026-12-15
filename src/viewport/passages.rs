//! Full-document retrieval runs in the current renderer session. Only the
//! latest request may update the chat, even within a single document epoch.
use super::*;
use crate::{
    ocr::Tier,
    protocol::{MAX_PASSAGE_RECTS, MAX_PRO_TEXT_CHARS, Passage},
};

fn request(arg: &Value, page_count: usize) -> Result<Request, PdfError> {
    let (id, question, tier, pages) = <(u64, String, Option<Tier>, Vec<usize>)>::deserialize(arg)
        .map_err(|_| PdfError::new("pdf.read_text"))?;
    if page_count == 0 {
        return Err("pdf.read_text".into());
    }
    // [] explicitly means the whole PDF. Never turn an invalid or stale
    // range into a wider search by silently dropping page numbers.
    if question.trim().is_empty()
        || question.contains('\0')
        || pages.last().is_some_and(|&page| page >= page_count)
        || pages.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Err("pdf.invalid_query".into());
    }
    if question.chars().nth(MAX_PRO_TEXT_CHARS).is_some() {
        return Err("pdf.selection_limit".into());
    }
    Ok(Request::Retrieve {
        id,
        question,
        tier,
        pages,
    })
}

// Recheck archived citations against the live document. Coordinates are
// normalized to the unrotated page, just like search results.
fn valid(passage: &Passage, pages: usize) -> bool {
    passage.page < pages
        && !passage.text.trim().is_empty()
        && (1..=MAX_PASSAGE_RECTS).contains(&passage.rects.len())
        && passage.rects.iter().all(|&(x, y, w, h)| {
            x >= 0.
                && y >= 0.
                && w > 0.
                && h > 0.
                && x + w <= 1. + f32::EPSILON
                && y + h <= 1. + f32::EPSILON
        })
}

fn payload(id: u64, result: Result<Vec<Passage>, PdfError>, skipped: usize, pages: usize) -> Value {
    let (passages, error) = match &result {
        Ok(items) if items.iter().all(|item| valid(item, pages)) => (items.as_slice(), ""),
        Ok(_) => (&[][..], "pdf.read_text"),
        Err(error) => (&[][..], error.key()),
    };
    json!({"id": id, "passages": passages, "skipped": skipped, "error": error})
}

impl Reader {
    pub(super) fn retrieve(&mut self, arg: &Value) {
        let Some(id) = arg.get(0).and_then(Value::as_u64) else {
            return;
        };
        if let Some(previous) = self.retrieval {
            self.cancel_retrieval(previous);
        }
        self.retrieval = Some(id);
        self.clear_passage();
        let page_count = self.layout.as_ref().map_or(0, |l| l.pages.len());
        let result = request(arg, page_count).and_then(|request| {
            let Some((tx, _)) = &self.worker else {
                return Err("pdf.read_text".into());
            };
            tx.send(request).map_err(|_| "pdf.renderer_lost".into())
        });
        if let Err(error) = result {
            self.retrieved(id, Err(error), 0);
        }
    }

    pub(super) fn cancel_retrieval(&mut self, id: u64) {
        if self.retrieval == Some(id) {
            self.retrieval = None;
            self.send(Request::CancelRetrieve(id));
        }
    }

    pub(super) fn retrieved(
        &mut self,
        id: u64,
        result: Result<Vec<Passage>, PdfError>,
        skipped: usize,
    ) {
        if self.retrieval == Some(id) {
            self.retrieval = None;
            let pages = self.layout.as_ref().map_or(0, |l| l.pages.len());
            self.cx
                .emit("retrieved", payload(id, result, skipped, pages));
        }
    }

    pub(super) fn show_passage(&mut self, arg: &Value) {
        let (Some(layout), Ok(passage)) = (&self.layout, Passage::deserialize(arg)) else {
            return;
        };
        if !valid(&passage, layout.pages.len()) {
            return;
        }
        self.image_copy.dismiss();
        self.clear_selection();
        // A pending Find must not jump away when its first match arrives.
        self.search.preserve_position = true;
        self.jump_to_rect(passage.page, passage.rects[0]);
        self.selection.passage = Some((passage.page, passage.rects));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Passage {
        Passage {
            page: 3,
            text: "两行\n原文".into(),
            rects: vec![(0.1, 0.2, 0.3, 0.05), (0.1, 0.3, 0.2, 0.05)],
        }
    }

    #[test]
    fn retrieval_only_enables_requested_ocr() {
        assert!(matches!(
            request(&json!([11, "摘要", null, []]), 4),
            Ok(Request::Retrieve {
                id: 11,
                tier: None,
                pages,
                ..
            }) if pages.is_empty()
        ));
        assert!(matches!(
            request(&json!([12, "搜索", "small", [0, 2, 3]]), 4),
            Ok(Request::Retrieve {
                id: 12,
                tier: Some(Tier::Small),
                pages,
                ..
            }) if pages == [0, 2, 3]
        ));
        assert!(request(&json!([13, "搜索", "unknown", []]), 4).is_err());
        assert!(request(&json!([14, "  ", null, []]), 4).is_err());
        assert!(
            request(
                &json!([15, "文".repeat(MAX_PRO_TEXT_CHARS + 1), null, []]),
                4
            )
            .is_err()
        );
    }

    #[test]
    fn invalid_page_filters_never_fall_back_to_the_whole_document() {
        for pages in [
            json!([-1]),
            json!([4]),
            json!([3, 1]),
            json!([1, 1]),
            Value::Null,
        ] {
            assert!(request(&json!([1, "查找", null, pages]), 4).is_err());
        }
        assert!(request(&json!([1, "查找", null]), 4).is_err());
        assert!(request(&json!([1, "查找", null, []]), 0).is_err());
    }

    #[test]
    fn citations_keep_the_original_page_and_line_coordinates_after_rotation() {
        let source = sample();
        for rotation in 0..4 {
            let mut layout = Layout::oriented(8, (612., 792.), rotation);
            layout.scale = Scale::Custom(4.);
            layout.resize((700., 500.));
            Tab::default().reveal_rect(&mut layout, source.page, source.rects[0]);
            assert_eq!(layout.current(), source.page);
            let (left, top, width, height) = layout.rect(source.page);
            for (i, &rect) in source.rects.iter().enumerate() {
                let (x, y, w, h) = layout.display_rect(rect);
                let center = (left + (x + w * 0.5) * width, top + (y + h * 0.5) * height);
                if i == 0 {
                    assert!((center.0 - 350.).abs() < 0.01 && (center.1 - 160.).abs() < 0.01);
                }
                let (u, v) = layout.at(source.page, center);
                assert!((u - (rect.0 + rect.2 * 0.5)).abs() < 0.0001);
                assert!((v - (rect.1 + rect.3 * 0.5)).abs() < 0.0001);
            }
        }
    }

    #[test]
    fn retrieval_preserves_zero_based_geometry_and_only_returns_error_keys() {
        let data = payload(7, Ok(vec![sample()]), 2, 4);
        assert_eq!(
            data,
            json!({"id":7, "passages":[sample()], "skipped":2, "error":""})
        );
        assert_eq!(
            Passage::deserialize(&data["passages"][0]).unwrap(),
            sample()
        );
        let error = PdfError::with_detail("pdf.no_copy", "private");
        assert_eq!(
            payload(8, Err(error), 0, 4),
            json!({
                "id":8, "passages":[], "skipped":0, "error":"pdf.no_copy"
            })
        );
    }

    #[test]
    fn stale_pages_and_invalid_geometry_cannot_drive_navigation() {
        let mut p = sample();
        assert!(!valid(&p, 3));
        p.rects.clear();
        assert!(!valid(&p, 4));
        p.rects = vec![(0., 0., 1., 1.); MAX_PASSAGE_RECTS + 1];
        assert!(!valid(&p, 4));
        for bad in [
            (f32::NAN, 0., 1., 1.),
            (0., -0.1, 1., 1.),
            (0., 0., 0., 0.1),
            (0., 0., 0.1, f32::INFINITY),
            (0.95, 0., 0.1, 0.1),
        ] {
            p.rects = sample().rects;
            p.rects.push(bad);
            assert!(!valid(&p, 4));
        }
    }
}
