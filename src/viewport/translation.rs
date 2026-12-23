//! Local page pulls for document translation. The source never depends on the
//! visible page, a user's selection or the current outline filter.
use super::*;
use crate::ocr::Tier;
use crate::protocol::{MAX_PASSAGE_CHARS, MAX_PASSAGE_RECTS, Passage, TranslationSource};
use std::collections::VecDeque;

// Preserve the three-item command for whole-document translation.
#[derive(Clone, Copy, Deserialize)]
struct PageRequest(u64, usize, Option<Tier>, #[serde(default)] bool);

#[derive(Default)]
pub(super) struct Pending {
    // The worker has one slot. Only the front is in flight, even when
    // translation and summary tools request the same page.
    pages: VecDeque<PageRequest>,
    chapters: Option<u64>,
}

impl Pending {
    fn enqueue(&mut self, request: PageRequest) -> bool {
        self.pages.push_back(request);
        self.pages.len() == 1
    }

    fn take_page(&mut self, id: u64, page: usize) -> Option<PageRequest> {
        let front = self.pages.front()?;
        if (front.0, front.1) != (id, page) {
            return None;
        }
        self.pages.pop_front()
    }

    // Only cancelling the front requires a worker message and another dispatch.
    fn cancel_page(&mut self, id: u64) -> bool {
        let Some(index) = self.pages.iter().position(|request| request.0 == id) else {
            return false;
        };
        self.pages.remove(index);
        index == 0
    }

    fn fail_pages(&mut self, error: &'static str) -> impl Iterator<Item = Value> {
        self.pages
            .drain(..)
            .map(move |PageRequest(id, page, _, passages)| {
                payload(id, page, passages, Err(error.into()))
            })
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
        let Ok(request) = PageRequest::deserialize(arg) else {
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
        if self.translation.enqueue(request) {
            self.start_translation_page();
        }
    }

    fn start_translation_page(&mut self) {
        while let Some(&PageRequest(id, page, tier, passages)) = self.translation.pages.front() {
            let (Some((tx, _)), Some(layout)) = (&self.worker, &self.layout) else {
                return self.fail_translation_page("pdf.read_text");
            };
            if page >= layout.pages.len() {
                self.translation.pages.pop_front();
                self.cx.emit(
                    "translationPage",
                    payload(id, page, passages, Err("pdf.page_index".into())),
                );
                continue;
            }
            if tx
                .send(Request::TranslationPage {
                    id,
                    page,
                    tier,
                    passages,
                })
                .is_err()
            {
                self.fail_translation_page("pdf.renderer_lost");
            }
            break;
        }
    }

    pub(super) fn cancel_translation_page(&mut self, id: u64) {
        if self.translation.cancel_page(id) {
            self.send(Request::CancelTranslationPage(id));
            self.start_translation_page();
        }
    }

    pub(super) fn fail_translation_page(&mut self, error: &'static str) {
        if let Some(&PageRequest(id, ..)) = self.translation.pages.front() {
            self.send(Request::CancelTranslationPage(id));
        }
        for reply in self.translation.fail_pages(error) {
            self.cx.emit("translationPage", reply);
        }
    }

    pub(super) fn translation_reply(
        &mut self,
        id: u64,
        page: usize,
        result: Result<(TranslationSource, bool), PdfError>,
    ) {
        if let Some(PageRequest(_, _, _, passages)) = self.translation.take_page(id, page) {
            self.cx
                .emit("translationPage", payload(id, page, passages, result));
            self.start_translation_page();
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
            chapters: Some(18),
            ..Default::default()
        };
        assert!(pending.enqueue(PageRequest(17, 12, None, false)));
        assert!(!pending.enqueue(PageRequest(19, 12, Some(Tier::Small), true)));
        assert!(pending.take_page(19, 12).is_none());
        assert!(pending.take_page(17, 13).is_none());
        assert!(pending.take_page(17, 12).is_some());
        assert!(pending.take_page(17, 12).is_none());
        assert!(matches!(
            pending.take_page(19, 12),
            Some(PageRequest(19, 12, Some(Tier::Small), true))
        ));
        assert_eq!(pending.chapters, Some(18));
    }

    #[test]
    fn only_cancelling_the_active_read_advances_the_worker() {
        let mut pending = Pending::default();
        assert!(pending.enqueue(PageRequest(1, 0, None, true)));
        assert!(!pending.enqueue(PageRequest(2, 1, None, false)));
        assert!(!pending.enqueue(PageRequest(3, 2, None, true)));
        assert!(!pending.cancel_page(2));
        assert!(!pending.cancel_page(42));
        assert!(pending.cancel_page(1));
        assert!(pending.take_page(1, 0).is_none());
        assert!(pending.take_page(3, 2).is_some());
        assert!(pending.pages.is_empty());
    }

    #[test]
    fn renderer_loss_or_model_reset_fails_every_read_in_its_own_mode() {
        for error in ["pdf.renderer_lost", "pdf.cancelled"] {
            let mut pending = Pending::default();
            pending.enqueue(PageRequest(1, 0, None, true));
            pending.enqueue(PageRequest(2, 1, None, false));
            let replies: Vec<_> = pending.fail_pages(error).collect();
            assert_eq!(
                replies,
                [
                    json!({"id":1,"page":0,"passages":[],"error":error,"partial":false}),
                    json!({"id":2,"page":1,"text":"","error":error,"partial":false}),
                ]
            );
            assert!(pending.enqueue(PageRequest(3, 0, None, false)));
            assert!(pending.take_page(1, 0).is_none());
            assert!(pending.take_page(3, 0).is_some());
        }
    }

    #[test]
    fn switching_documents_discards_the_active_read_and_waiters() {
        let mut pending = Pending::default();
        pending.enqueue(PageRequest(1, 0, None, true));
        pending.enqueue(PageRequest(2, 1, None, false));
        pending = Pending::default();
        assert!(pending.enqueue(PageRequest(3, 0, None, false)));
        assert!(pending.take_page(1, 0).is_none());
        assert!(pending.take_page(3, 0).is_some());
        assert!(pending.pages.is_empty());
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
