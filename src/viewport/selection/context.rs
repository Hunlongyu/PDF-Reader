//! Automatic translation notices contain only document and gesture IDs.
//! The split view has its own local selection matching path.
use super::*;
use crate::protocol::{MAX_PRO_TEXT_CHARS, OcrMode, ProTextRange};

enum Source<'a> {
    Cached(usize, &'a str),
    Read(ProTextRange),
}

#[derive(Default, PartialEq)]
pub(super) enum Gesture {
    #[default]
    Waiting,
    Released,
    Done,
    Cancelled,
}

impl Selection {
    pub(in crate::viewport) fn track_release(&mut self, kind: &PointerKind) {
        if self.gesture != Gesture::Waiting {
            return;
        }
        match kind {
            PointerKind::Up if self.started() || self.word_pending || self.word.is_some() => {
                self.gesture = Gesture::Released;
            }
            PointerKind::Cancel => self.gesture = Gesture::Cancelled,
            _ => {}
        }
    }

    fn stale_auto_read(&mut self, id: u64) -> bool {
        self.auto_reads
            .remove(&id)
            .is_some_and(|token| token != self.token)
    }

    // The final pointer position can precede the worker's word, character
    // map or last span edge. Wait for that geometry without claiming the
    // deferred action used by Copy, Find and web search.
    fn take_notice(&mut self) -> bool {
        if self.gesture != Gesture::Released || self.word_pending {
            return false;
        }
        if let Source::Cached(_, text) = self.context(0, 0, true)
            && text.trim().is_empty()
        {
            return false;
        }
        self.gesture = Gesture::Done;
        true
    }

    fn context(&self, id: u64, current: usize, selection: bool) -> Source<'_> {
        if !selection {
            return Source::Read(ProTextRange {
                id,
                page: current,
                start: 0,
                last_page: current,
                end: None,
                ocr: OcrMode::IfNeeded,
                tier: Default::default(),
            });
        }
        // Word/paragraph and dense-page gestures have already passed the
        // worker's copy check. Never use a stale response mid-gesture.
        if let Some(word) = &self.word {
            return Source::Cached(self.page, word);
        }
        let bounds = if let Some(span) = &self.span {
            span.bounds(self.page)
        } else if let Geometry::Large { sent: None, text } = &self.geometry {
            return Source::Cached(self.page, text);
        } else {
            self.range
                .map(|(start, end)| (self.page, start, self.page, end))
        };
        match bounds {
            Some((page, start, last_page, end)) => Source::Read(ProTextRange {
                id,
                page,
                start,
                last_page,
                end: Some(end),
                ocr: OcrMode::Off,
                tier: Default::default(),
            }),
            None => Source::Cached(current, ""),
        }
    }
}

fn payload(id: u64, page: usize, result: Result<&str, &PdfError>) -> Value {
    let (text, error) = match result {
        Ok(s) if s.chars().nth(MAX_PRO_TEXT_CHARS).is_some() => ("", "limit"),
        Ok(s) if s.trim().is_empty() => ("", "empty"),
        Ok(s) => (s, ""),
        Err(e) if e.key() == "pdf.no_copy" => ("", "permission"),
        Err(e) if e.key() == "pdf.selection_limit" => ("", "limit"),
        Err(e) if e.key().starts_with("pro.ocr.") => ("", e.key()),
        Err(_) => ("", "failed"),
    };
    json!({"id": id, "page": page + 1, "text": text, "error": error})
}

impl Reader {
    pub(in crate::viewport) fn publish_selection(&mut self) {
        if self.selection.take_notice() {
            self.cx
                .emit("proSelection", json!([self.epoch, self.selection.token]));
        }
    }

    fn emit_pro_text(&self, id: u64, page: usize, result: Result<&str, &PdfError>) {
        self.cx.emit("proText", payload(id, page, result));
    }

    pub(in crate::viewport) fn pro_text_reply(
        &mut self,
        id: u64,
        page: usize,
        result: Result<&str, &PdfError>,
    ) {
        let stale = self.selection.stale_auto_read(id);
        self.emit_pro_text(id, page, if stale { Ok("") } else { result });
    }

    pub(in crate::viewport) fn pro_text(&mut self, arg: &Value) {
        let Some(id) = arg["id"].as_u64() else { return };
        let gesture = arg.get("gesture");
        if gesture.is_none() && arg["selection"] == true {
            // A context-menu action may have just opened the panel. Publish
            // its geometry before a cached word can arrive ahead of the draw.
            self.publish();
        }
        let (Some(layout), Some(selection)) = (&self.layout, arg["selection"].as_bool()) else {
            self.emit_pro_text(id, 0, Err(&PdfError::new("pdf.read_text")));
            return;
        };
        if let Some(gesture) = gesture
            && (!selection || *gesture != json!([self.epoch, self.selection.token]))
        {
            self.emit_pro_text(id, 0, Ok(""));
            return;
        }
        match self.selection.context(id, layout.current(), selection) {
            Source::Cached(page, text) => self.emit_pro_text(id, page, Ok(text)),
            Source::Read(mut range) => {
                range.tier = crate::ocr::Tier::from_key(arg["tier"].as_str());
                if !selection && arg["ocr"] == true {
                    range.ocr = OcrMode::Image;
                }
                if gesture.is_some() {
                    self.selection.auto_reads.insert(id, self.selection.token);
                }
                self.send(Request::ProText(range));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ocr_offsets_survive_copy_and_pro_requests_without_affecting_geometry() {
        let boxes = vec![(0.1, 0.1, 0.1, 0.05), (0.2, 0.1, 0.1, 0.05)];
        let size = (600., 800.);
        let mut s = Selection {
            page: 4,
            points: Some(((0.25, 0.12), (0.15, 0.12))),
            geometry: geometry(Ok(Some(boxes.clone())), size, true),
            ..Selection::default()
        };
        assert!(s.update().is_none());
        let (start, end) = s.range.unwrap();
        assert_eq!((start, end), (OCR_INDEX, OCR_INDEX | 1));
        assert_eq!(s.rects.len(), 1);
        assert!((s.rects[0].2 - 0.2).abs() < 1e-6);
        let round_trip = |request: Request| {
            serde_json::from_slice::<Request>(&serde_json::to_vec(&request).unwrap()).unwrap()
        };
        let Request::ReadRange(copy) = round_trip(Request::ReadRange(ReadRange {
            token: s.token,
            action: SelectionAction::Copy,
            page: s.page,
            start,
            last_page: s.page,
            end,
        })) else {
            panic!()
        };
        assert_eq!((copy.start, copy.end), (start, end));

        let mut span = Span::new(3);
        span.anchor.update(&s.geometry, (0.25, 0.12), false, true);
        span.geometry = geometry(Ok(Some(boxes)), size, false);
        span.end.update(&span.geometry, (0.15, 0.12), true, false);
        s.span = Some(span);
        let Source::Read(range) = s.context(1, 4, true) else {
            panic!()
        };
        let Request::ProText(range) = round_trip(Request::ProText(range)) else {
            panic!()
        };
        assert_eq!(
            (range.page, range.start, range.last_page, range.end),
            (3, 0, 4, Some(end))
        );
        assert!(range.ocr == OcrMode::Off);
    }

    #[test]
    fn notify_once_when_the_pointer_and_both_span_edges_are_ready() {
        let mut s = Selection {
            points: Some(((0.2, 0.3), (0.5, 0.4))),
            range: Some((3, 6)),
            ..Selection::default()
        };
        assert!(!s.take_notice());
        let mut span = Span::new(2);
        span.anchor.index = Some(3);
        s.span = Some(span);
        s.track_release(&PointerKind::Up);
        assert!(!s.take_notice());
        s.span.as_mut().unwrap().end.index = Some(4);
        assert!(s.take_notice());
        s.track_release(&PointerKind::Up);
        assert!(!s.take_notice());
    }

    #[test]
    fn word_notices_ignore_empty_and_cancelled_gestures() {
        let mut s = Selection {
            word_pending: true,
            ..Selection::default()
        };
        s.track_release(&PointerKind::Up);
        assert!(!s.take_notice());
        s.word_pending = false;
        s.word = Some("word".into());
        assert!(s.take_notice());
        assert!(!s.take_notice());
        s.clear();
        s.word = Some(" ".into());
        s.track_release(&PointerKind::Up);
        assert!(!s.take_notice());
        s.clear();
        s.word = Some("word".into());
        s.track_release(&PointerKind::Cancel);
        s.track_release(&PointerKind::Up);
        assert!(!s.take_notice());
    }

    #[test]
    fn clearing_a_selection_invalidates_only_its_pending_auto_reads() {
        let mut s = Selection::default();
        s.auto_reads.insert(1, s.token);
        s.clear();
        s.auto_reads.insert(2, s.token);
        assert!(!s.stale_auto_read(2));
        assert!(s.stale_auto_read(1));
        assert!(!s.stale_auto_read(3));
        assert!(s.auto_reads.is_empty());
    }

    #[test]
    fn only_an_explicit_page_request_can_read_the_whole_page() {
        let mut selection = Selection::default();
        assert!(matches!(
            selection.context(1, 8, true),
            Source::Cached(8, "")
        ));
        selection.page = 7;
        selection.range = Some((2, 5));
        let Source::Read(range) = selection.context(2, 8, true) else {
            panic!()
        };
        assert_eq!(
            (
                range.id,
                range.page,
                range.start,
                range.last_page,
                range.end
            ),
            (2, 7, 2, 7, Some(5))
        );
        let mut span = Span::new(5);
        span.anchor.index = Some(20);
        selection.span = Some(span);
        assert!(matches!(
            selection.context(3, 8, true),
            Source::Cached(8, "")
        ));
        selection.span.as_mut().unwrap().end.index = Some(12);
        let Source::Read(range) = selection.context(4, 8, true) else {
            panic!()
        };
        assert_eq!(
            (range.page, range.start, range.last_page, range.end),
            (5, 12, 7, Some(20))
        );
        let Source::Read(range) = selection.context(5, 8, false) else {
            panic!()
        };
        assert_eq!(
            (range.page, range.start, range.last_page, range.end),
            (8, 0, 8, None)
        );
    }

    #[test]
    fn cached_text_counts_scalars_and_reports_no_sensitive_error_data() {
        let text = "🌏".repeat(MAX_PRO_TEXT_CHARS);
        assert_eq!(
            payload(1, 4, Ok(&text)),
            json!({"id":1,"page":5,"text":text,"error":""})
        );
        let oversized = format!("{text}字");
        let denied = PdfError::with_detail("pdf.no_copy", "private file name");
        for (result, error) in [
            (Ok(oversized.as_str()), "limit"),
            (Ok(" \r\n"), "empty"),
            (Err(&denied), "permission"),
        ] {
            assert_eq!(
                payload(2, 8, result),
                json!({"id":2,"page":9,"text":"","error":error})
            );
        }
    }
}
