//! Local page pulls for document translation. The source never depends on the
//! visible page, a user's selection or the current outline filter.
use super::*;
use crate::ocr::Tier;
use crate::protocol::{MAX_PASSAGE_CHARS, MAX_PASSAGE_RECTS, Passage, TranslationSource};

// Preserve the three-item command for whole-document translation.
#[derive(Deserialize)]
struct PageRequest(u64, usize, Option<Tier>, #[serde(default)] bool);

#[derive(Default)]
pub(super) struct Pending {
    page: Option<(u64, usize)>,
    passages: bool,
    chapters: Option<u64>,
}

impl Pending {
    fn take_page(&mut self, id: u64, page: usize) -> bool {
        if self.page != Some((id, page)) {
            return false;
        }
        self.page = None;
        true
    }
}

#[derive(Debug, PartialEq, serde::Serialize)]
struct Chapter {
    title: String,
    start: usize,
    end: usize,
}

// Outline entries are in preorder. Skip the entire subtree when looking
// for the next chapter, including when the next sibling is a grouping node
// with no destination of its own. Depth can jump by more than one.
fn chapters(rows: &Outline, count: usize) -> Vec<Chapter> {
    let mut chapters = Vec::new();
    let mut next = vec![None; rows.len() + 1];
    let mut after = vec![rows.len(); rows.len()];
    let mut last = vec![None; rows.len()];
    let mut ordered = vec![true; rows.len()];
    for i in (0..rows.len()).rev() {
        let (page, title, depth) = &rows[i];
        next[i] = page.map(|p| (i, p)).or(next[i + 1]);
        last[i] = *page;
        let mut j = i + 1;
        while j < rows.len() && rows[j].2 > *depth {
            if !ordered[j] || last[i].zip(next[j]).is_some_and(|(a, (_, b))| a > b) {
                ordered[i] = false;
            }
            last[i] = last[j].or(last[i]);
            j = after[j];
        }
        after[i] = j;
        let (Some((first, start)), Some(last_page)) = (next[i], last[i]) else {
            continue;
        };
        let stop = next[j].map_or(count, |(_, page)| page);
        if !ordered[i] || first >= j || last_page >= count || stop < last_page || stop > count {
            continue;
        }
        // Bookmarks on the same page cannot be distinguished by page range.
        // Include a shared page if it is itself a destination in this subtree.
        let end = last_page.max(stop.saturating_sub(1));
        // PDFium already bounds the outline to 2,000 rows. Bound every label
        // as well so a few enormous bookmark names cannot hide later chapters.
        let title: String = title.chars().filter(|c| !c.is_control()).take(96).collect();
        if !title.trim().is_empty() {
            chapters.push(Chapter { title, start, end });
        }
    }
    chapters.reverse();
    chapters
}

fn valid(p: &Passage, page: usize) -> bool {
    p.page == page
        && !p.text.trim().is_empty()
        && !p.text.contains('\0')
        && p.text.chars().nth(MAX_PASSAGE_CHARS).is_none()
        && (1..=MAX_PASSAGE_RECTS).contains(&p.rects.len())
        && p.rects.iter().all(|&(x, y, w, h)| {
            x >= 0.
                && y >= 0.
                && w > 0.
                && h > 0.
                && x + w <= 1. + f32::EPSILON
                && y + h <= 1. + f32::EPSILON
        })
}

fn payload(
    id: u64,
    page: usize,
    passages: bool,
    result: Result<(TranslationSource, bool), PdfError>,
) -> Value {
    // Never expose the text from a mismatched mode or a different page.
    let error = match &result {
        Ok((TranslationSource::Text(text), partial)) if !passages => {
            return json!({"id":id, "page":page, "text":text, "error":"", "partial":partial});
        }
        Ok((TranslationSource::Passages(items), partial))
            if passages && items.iter().all(|item| valid(item, page)) =>
        {
            return json!({"id":id, "page":page, "passages":items, "error":"", "partial":partial});
        }
        Ok(_) => "pdf.read_text",
        Err(error) => error.key(),
    };
    if passages {
        json!({"id":id, "page":page, "passages":[], "error":error, "partial":false})
    } else {
        json!({"id":id, "page":page, "text":"", "error":error, "partial":false})
    }
}

impl Reader {
    pub(super) fn read_translation_page(&mut self, arg: &Value) {
        let Ok(PageRequest(id, page, tier, passages)) = PageRequest::deserialize(arg) else {
            if let Some(id) = arg.get(0).and_then(Value::as_u64) {
                let page = arg.get(1).and_then(Value::as_u64).unwrap_or(0) as usize;
                self.cx.emit(
                    "translationPage",
                    payload(
                        id,
                        page,
                        arg.get(3).and_then(Value::as_bool) == Some(true),
                        Err("pdf.read_text".into()),
                    ),
                );
            }
            return;
        };
        if let Some((previous, _)) = self.translation.page {
            self.cancel_translation_page(previous);
        }
        self.translation.page = Some((id, page));
        self.translation.passages = passages;
        let result = match (&self.worker, &self.layout) {
            (Some((tx, _)), Some(layout)) if page < layout.pages.len() => tx
                .send(Request::TranslationPage {
                    id,
                    page,
                    tier,
                    passages,
                })
                .map_err(|_| "pdf.renderer_lost"),
            (Some(_), Some(_)) => Err("pdf.page_index"),
            _ => Err("pdf.read_text"),
        };
        if let Err(error) = result {
            self.translation_reply(id, page, Err(error.into()));
        }
    }

    pub(super) fn cancel_translation_page(&mut self, id: u64) {
        if self
            .translation
            .page
            .is_some_and(|(active, _)| active == id)
        {
            self.translation.page = None;
            self.send(Request::CancelTranslationPage(id));
        }
    }

    pub(super) fn fail_translation_page(&mut self, error: &'static str) {
        if let Some((id, page)) = self.translation.page {
            self.send(Request::CancelTranslationPage(id));
            self.translation_reply(id, page, Err(error.into()));
        }
    }

    pub(super) fn translation_reply(
        &mut self,
        id: u64,
        page: usize,
        result: Result<(TranslationSource, bool), PdfError>,
    ) {
        if self.translation.take_page(id, page) {
            self.cx.emit(
                "translationPage",
                payload(id, page, self.translation.passages, result),
            );
        }
    }

    pub(super) fn request_translation_chapters(&mut self, id: u64) {
        self.translation.chapters = Some(id);
        self.send_translation_chapters();
    }

    pub(super) fn send_translation_chapters(&mut self) {
        // An open PDF can receive its outline after the panel opens. Keep
        // the latest request until then, including when there are no rows.
        if !self.outline.loaded && self.tabs.current().is_some() && self.open_error.is_none() {
            return;
        }
        if let Some(id) = self.translation.chapters.take() {
            let count = self.layout.as_ref().map_or(0, |l| l.pages.len());
            let rows = chapters(&self.outline.rows, count);
            self.cx
                .emit("translationChapters", json!({"id": id, "chapters": rows}));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_fourth_true_argument_requests_passages() {
        assert!(matches!(
            PageRequest::deserialize(&json!([28, 0, null])),
            Ok(PageRequest(28, 0, None, false))
        ));
        assert!(matches!(
            PageRequest::deserialize(&json!([29, 2, "small", true])),
            Ok(PageRequest(29, 2, Some(Tier::Small), true))
        ));
        for invalid in [json!([1, 2, null, 1]), json!([2, 1, null, true, false])] {
            assert!(PageRequest::deserialize(&invalid).is_err());
        }
    }

    #[test]
    fn bilingual_reply_only_contains_locatable_sources_from_the_requested_page() {
        let item = Passage {
            page: 2,
            text: "原文".into(),
            rects: vec![(0.1, 0.2, 0.4, 0.1)],
        };
        let send = |items| payload(3, 2, true, Ok((TranslationSource::Passages(items), true)));
        assert_eq!(
            send(vec![item.clone()]),
            json!({
                "id":3, "page":2, "passages":[item], "partial":true, "error":""
            })
        );
        for invalid in [
            Passage {
                page: 4,
                ..item.clone()
            },
            Passage {
                rects: vec![],
                ..item.clone()
            },
            Passage {
                rects: vec![(0.2, 0.7, 0.1, 0.4)],
                ..item.clone()
            },
        ] {
            let data = send(vec![item.clone(), invalid]);
            assert_eq!(data["passages"], json!([]));
            assert_eq!(data["error"], "pdf.read_text");
        }
        assert_eq!(
            payload(8, 2, true, Err("pdf.no_copy".into())),
            json!({"id":8,"page":2,"passages":[],"error":"pdf.no_copy","partial":false})
        );
    }

    #[test]
    fn nested_chapters_use_the_next_destination_outside_each_subtree() {
        let rows = vec![
            (None, "Part I".into(), 0),
            (Some(2), "A".into(), 1),
            (Some(2), "A.1".into(), 3),
            (Some(4), "A.2".into(), 3),
            (Some(7), "B".into(), 1),
            (None, "Part II".into(), 0),
            (Some(10), "C".into(), 1),
            (Some(12), "D".into(), 1),
        ];
        let result = chapters(&rows, 18);
        let ranges: Vec<_> = result
            .iter()
            .map(|c| (c.title.as_str(), c.start, c.end))
            .collect();
        assert_eq!(
            ranges,
            [
                ("Part I", 2, 9),
                ("A", 2, 6),
                ("A.1", 2, 3),
                ("A.2", 4, 6),
                ("B", 7, 9),
                ("Part II", 10, 17),
                ("C", 10, 11),
                ("D", 12, 17)
            ]
        );
    }

    #[test]
    fn same_page_headings_never_become_empty_or_expand_to_the_book() {
        let rows = vec![
            (None, "No target".into(), 0),
            (Some(0), "Intro".into(), 0),
            (Some(1), "A".into(), 1),
            (Some(1), "B".into(), 0),
            (Some(1), "字".repeat(1000), 0),
        ];
        let result = chapters(&rows, 7);
        let pages: Vec<_> = result.iter().map(|c| (c.start, c.end)).collect();
        assert_eq!(pages, [(0, 1), (1, 1), (1, 1), (1, 6)]);
        assert_eq!(result[3].title.chars().count(), 96);
        assert!(chapters(&rows, 0).is_empty());
        assert!(chapters(&vec![(Some(7), "Outside".into(), 0)], 7).is_empty());
        let reversed = vec![(Some(3), "Parent".into(), 0), (Some(1), "Child".into(), 1)];
        assert_eq!(chapters(&reversed, 5)[0].title, "Child");
    }

    #[test]
    fn only_one_reply_can_satisfy_the_current_id_and_page() {
        let mut pending = Pending {
            page: Some((17, 12)),
            chapters: Some(18),
            ..Default::default()
        };
        assert!(!pending.take_page(16, 12));
        assert!(!pending.take_page(17, 13));
        assert!(pending.take_page(17, 12));
        assert!(!pending.take_page(17, 12));
        assert_eq!(pending.chapters, Some(18));
    }

    #[test]
    fn page_payload_preserves_long_text_and_hides_private_failure_details() {
        let text = "原文🌏".repeat(8192);
        let data = payload(
            77,
            0,
            false,
            Ok((TranslationSource::Text(text.clone()), true)),
        );
        assert_eq!(
            data,
            json!({"id":77, "page":0, "text":text, "error":"", "partial":true})
        );
        let error = PdfError::with_detail("pdf.no_copy", "private.pdf");
        assert_eq!(
            payload(78, 1, false, Err(error)),
            json!({"id":78, "page":1, "text":"", "error":"pdf.no_copy", "partial":false})
        );
    }
}
