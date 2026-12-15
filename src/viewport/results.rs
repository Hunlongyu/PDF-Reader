use super::*;
use crate::protocol::PreviewRequest;

// The worker visits [current page, end), then [first page, current page).
// Rotate just the row numbers. Raw indices stay valid for the scroll marks,
// multi-rectangle highlights and any outstanding preview requests.
#[derive(Clone, Copy)]
pub(super) struct ResultOrder {
    len: usize,
    first: usize,
}

// Hits arrive in batches and wrap at the end of the PDF. A visible row
// number alone would point at a different result as earlier pages arrive.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Occurrence {
    page: usize,
    ordinal: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ResultsPosition {
    selected: Occurrence,
    top: Option<(Occurrence, f32)>,
}

impl ResultOrder {
    pub(super) fn hit(self, row: usize) -> Option<usize> {
        (row < self.len).then(|| (self.first + row) % self.len)
    }

    pub(super) fn row(self, hit: usize) -> Option<usize> {
        (hit < self.len).then(|| (hit + self.len - self.first) % self.len)
    }

    // Earlier pages can arrive while the user is already browsing the list.
    // If the selection is visible, let scroll_offset follow its new row.
    // Otherwise keep the manually browsed top match at its pixel offset.
    pub(super) fn anchor(
        self,
        old: Self,
        scroll: &mut f32,
        previous: &mut Option<usize>,
        height: f32,
        view: f32,
    ) {
        if self.first == 0
            || previous.is_none_or(|i| thumbnails::row_visible(i, height, *scroll, view))
        {
            return;
        }
        let remap = |row| old.hit(row).and_then(|i| self.row(i));
        let top = (*scroll / height) as usize;
        if let Some(row) = remap(top) {
            *scroll += (row - top) as f32 * height;
            *previous = previous.and_then(remap);
        }
    }
}

fn reveal_rect(layout: &mut Layout, page: usize, rect: Rect, align: bool) {
    if page >= layout.pages.len() {
        return;
    }
    let (x, y, w, h) = layout.display_rect(rect);
    let (left, _, width, height) = layout.rect(page);
    let u = left + (x + w * 0.5) * width;
    // Use the document's f64 axis even at the other end of a large PDF.
    let v = layout.top(page) + f64::from(y + h * 0.5) * f64::from(height);
    let relative = v - layout.y;
    if align || relative < 65. || relative > f64::from(layout.view.1 - 35.) {
        layout.y = v - f64::from(layout.view.1 * 0.32);
    }
    if u < 15. || u > layout.view.0 - 15. {
        layout.x += u - layout.view.0 * 0.5;
    }
    layout.clamp();
}

impl Tab {
    pub(super) fn reveal_rect(&mut self, layout: &mut Layout, page: usize, rect: Rect) -> bool {
        let old = layout.place();
        reveal_rect(layout, page, rect, true);
        if layout.place() == old {
            return false;
        }
        self.record_jump(old);
        true
    }
}

impl Search {
    fn occurrence(&self, index: usize) -> Option<Occurrence> {
        let page = self.hits.get(index)?.0;
        Some(Occurrence {
            page,
            ordinal: index - self.page_hits(page).start,
        })
    }

    fn lookup(&self, hit: Occurrence) -> Option<usize> {
        self.page_hits(hit.page).nth(hit.ordinal)
    }

    fn top_result(&self) -> Option<(Occurrence, f32)> {
        let row = (self.scroll / RESULT_ROW) as usize;
        let top = self.occurrence(self.order().hit(row)?)?;
        Some((top, self.scroll - row as f32 * RESULT_ROW))
    }

    pub(super) fn scroll_to(&mut self, scroll: f32) {
        self.scroll = scroll;
        // Manual list scrolling must not cancel a still-pending selection.
        if let Some(saved) = self.resume
            && let Some(top) = self.top_result()
        {
            self.resume = Some(ResultsPosition {
                top: Some(top),
                ..saved
            });
        }
    }

    pub(super) fn position(&self) -> Option<ResultsPosition> {
        if self.resume.is_some() {
            return self.resume;
        }
        let selected = self.occurrence(self.index)?;
        let top = if self.selected_row == self.order().row(self.index) {
            self.top_result()
        } else {
            None
        };
        Some(ResultsPosition { selected, top })
    }

    pub(super) fn restore_results(&mut self, view: f32) {
        let Some(saved) = self.resume else { return };
        let Some(index) = self.lookup(saved.selected) else {
            return;
        };
        self.index = index;
        if let Some((top, offset)) = saved.top {
            let order = self.order();
            let Some(row) = self.lookup(top).and_then(|i| order.row(i)) else {
                return;
            };
            let max = (self.hits.len() as f32 * RESULT_ROW - view).max(0.);
            self.scroll = (row as f32 * RESULT_ROW + offset).min(max);
            // The list may have been scrolled independently of the selected
            // hit. Suppress draw_panel's normal automatic reveal in that case.
            self.selected_row = order.row(index);
        }
        // Keep the anchors until SearchDone or explicit user navigation:
        // further batches can insert earlier rows or relax the scroll limit.
    }

    pub(super) fn order(&self) -> ResultOrder {
        ResultOrder {
            len: self.hits.len(),
            first: self.first_in_document,
        }
    }

    pub(super) fn reveal(&self, layout: &mut Layout, align: bool) {
        let (page, rect) = self.hits[self.index];
        reveal_rect(layout, page, rect, align);
    }

    /// A single occurrence can span several PDF text runs. Its first rectangle
    /// anchors navigation. Additional pieces share the same index and color.
    pub(super) fn append(&mut self, page: usize, rects: &[Rect], groups: Vec<(i32, usize)>) {
        let before = self.hits.len();
        let mut begin = 0;
        for (start, end) in groups {
            let Some(group) = rects.get(begin..end) else {
                break;
            };
            if self.geometry + group.len() > MAX_MATCHES {
                self.truncated = true;
                break;
            }
            if let Some((&head, rest)) = group.split_first() {
                if !rest.is_empty() {
                    self.tails.insert(self.hits.len(), rest.into());
                }
                self.hits.push((page, head));
                self.starts.push(start);
                self.geometry += group.len();
            }
            begin = end;
        }
        if before > 0 && self.hits.len() > before && page < self.hits[before - 1].0 {
            self.first_in_document = before;
        }
        self.truncated |= self.geometry == MAX_MATCHES;
    }

    pub(super) fn previews(&mut self, first: usize, end: usize) -> Option<Request> {
        if self.loading.is_some() {
            return None;
        }
        // At most one visible page in flight, and only a small overscan in
        // memory. The worker always prioritizes page painting over previews.
        let low = first.saturating_sub(16);
        let high = end.saturating_add(16);
        let order = self.order();
        self.lines
            .retain(|&i, _| order.row(i).is_some_and(|row| (low..high).contains(&row)));
        let (row, first) = (first..end).find_map(|row| {
            let hit = order.hit(row)?;
            (!self.lines.contains_key(&hit)).then_some((row, hit))
        })?;
        let page = self.hits[first].0;
        // One page is contiguous in both orders, but the visible window may
        // cross the boundary between the two parts of the raw array.
        let last = self.page_hits(page).end.min(first + (end - row).min(64));
        self.loading = Some(first);
        Some(Request::Previews(PreviewRequest {
            token: self.token,
            first,
            page,
            starts: self.starts[first..last].to_vec(),
        }))
    }

    pub(super) fn ready(&mut self, first: usize, lines: Vec<crate::protocol::Preview>) {
        if self.loading == Some(first) {
            self.loading = None;
            self.lines.extend((first..).zip(lines));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_reanchors_the_list_and_selection_as_earlier_pages_arrive() {
        let add = |s: &mut Search, page| s.append(page, &[Rect::default()], vec![(0, 1)]);
        let mut old = Search::default();
        for page in [20, 21, 22, 23, 0, 1, 2] {
            add(&mut old, page);
        }
        old.index = 3; // page 23, manually scrolled offscreen
        old.selected_row = old.order().row(old.index);
        old.scroll = 3. * RESULT_ROW + 7.; // page 20, seven pixels above the list
        let mut s = Search {
            resume: old.position(),
            ..Default::default()
        };
        let view = 2. * RESULT_ROW;
        for page in [20, 21, 22] {
            add(&mut s, page);
        }
        s.restore_results(view);
        // A second tab switch midway through a search must keep both anchors.
        assert_eq!(s.position(), old.position());
        add(&mut s, 23);
        s.restore_results(view);
        assert_eq!(s.scroll, 7.);
        for page in 0..3 {
            add(&mut s, page);
            s.restore_results(view);
        }
        assert_eq!(s.scroll, old.scroll);
        assert_eq!(s.selected_row, old.selected_row);
        assert_eq!(s.hits[s.index].0, 23);
        assert_eq!(
            thumbnails::scroll_offset(s.scroll, RESULT_ROW, RESULT_ROW, view, s.selected_row, 6),
            old.scroll
        );
    }

    #[test]
    fn restored_selection_is_the_same_occurrence_even_when_previous_pages_changed() {
        let mut old = Search::default();
        old.append(5, &[Rect::default(); 3], vec![(0, 1), (7, 2), (11, 3)]);
        old.index = 1;
        let mut s = Search {
            resume: old.position(),
            ..Default::default()
        };
        s.append(4, &[Rect::default()], vec![(0, 1)]);
        s.append(5, &[Rect::default(); 3], vec![(0, 1), (7, 2), (11, 3)]);
        s.restore_results(400.);
        assert_eq!(s.hits[s.index].0, 5);
        assert_eq!(s.starts[s.index], 7);
    }

    #[test]
    fn sidebar_and_counter_follow_document_order_while_search_starts_on_page_121() {
        let mut s = Search {
            query: "邮件".into(),
            ..Default::default()
        };
        assert_eq!(s.order().hit(0), None);
        assert_eq!(s.order().row(0), None);
        for (page, start) in [(121, 0), (122, 9), (2, 8), (4, 10), (4, 22), (7, 3)] {
            s.append(page - 1, &[Rect::default()], vec![(start, 1)]);
            let order = s.order();
            let pages: Vec<_> = (0..s.hits.len())
                .map(|row| s.hits[order.hit(row).unwrap()].0 + 1)
                .collect();
            assert!(pages.is_sorted());
        }
        let order = s.order();
        assert_eq!(order.hit(6), None);
        assert_eq!(s.status(Locale::EN_US), "5 / 6+");
        s.done = true;
        for (row, (page, start)) in [(2, 8), (4, 10), (4, 22), (7, 3), (121, 0), (122, 9)]
            .into_iter()
            .enumerate()
        {
            let hit = order.hit(row).unwrap();
            assert_eq!((s.hits[hit].0 + 1, s.starts[hit]), (page, start));
            assert_eq!(order.row(hit), Some(row));
            s.index = hit;
            assert_eq!(s.status(Locale::EN_US), format!("{} / 6", row + 1));
            assert_eq!(order.row((hit + 1) % 6), Some((row + 1) % 6));
        }
    }

    #[test]
    fn earlier_pages_keep_scrolled_items_and_pending_previews_anchored() {
        let mut s = Search::default();
        for page in 100..130 {
            s.append(page, &[Rect::default()], vec![(1, 1)]);
        }
        let old = s.order();
        let Some(Request::Previews(req)) = s.previews(4, 9) else {
            panic!()
        };
        assert_eq!(req.page, 104);
        let mut scroll = 4.25 * 58.;
        let mut selected = Some(12);
        for page in 0..50 {
            s.append(page, &[Rect::default()], vec![(7, 1)]);
        }
        s.order().anchor(old, &mut scroll, &mut selected, 58., 232.);
        assert_eq!((scroll, selected), (54.25 * 58., Some(62)));
        s.ready(
            req.first,
            vec![crate::protocol::Preview {
                text: "late".into(),
                ..Default::default()
            }],
        );
        let Some(Request::Previews(next)) = s.previews(54, 59) else {
            panic!()
        };
        assert_eq!(next.page, 105);
        assert_eq!(s.lines[&s.order().hit(54).unwrap()].text, "late");
        assert_eq!(s.order().hit(4), Some(34));
    }

    #[test]
    fn current_match_stays_visible_as_more_earlier_pages_arrive() {
        let mut s = Search::default();
        let mut selected = None;
        let mut scroll = 0.;
        for page in (120..122).chain(1..35) {
            let old = s.order();
            s.append(page, &[Rect::default()], vec![(1, 1)]);
            let order = s.order();
            order.anchor(old, &mut scroll, &mut selected, 58., 683.);
            let row = order.row(s.index).unwrap();
            scroll = thumbnails::scroll_offset(scroll, 58., 58., 683., selected, row);
            assert!(thumbnails::row_visible(row, 58., scroll, 683.));
            selected = Some(row);
        }
        assert_eq!(selected, Some(34));
    }

    #[test]
    #[ignore = "Optional local WinpowerG2 manual"]
    fn winpower_mail_results_are_sorted_from_any_start_page() {
        let Some(path) = std::env::var_os("LEAF_TEST_WINPOWER") else {
            return;
        };
        let _guard = crate::pdfium::ENGINE_TEST.lock().unwrap();
        let engine = crate::pdfium::Engine::new().unwrap();
        let doc = engine.open(Path::new(&path), None).unwrap();
        let mut s = Search::default();
        let mut expected = vec![];
        for page in (120..doc.len()).chain(0..120) {
            let m = doc.find(page, "邮件", Default::default()).unwrap();
            expected.extend(m.groups.iter().map(|&(start, _)| (page, start)));
            s.append(page, &m.rects, m.groups);
        }
        expected.sort_by_key(|&(page, _)| page);
        assert_eq!(expected[0].0, 1);
        assert_eq!(s.hits[s.index].0, 120);
        assert_eq!(s.hits.len(), expected.len());
        for (row, target) in expected.into_iter().enumerate() {
            let hit = s.order().hit(row).unwrap();
            assert_eq!((s.hits[hit].0, s.starts[hit]), target);
            assert_eq!(s.order().row(hit), Some(row));
        }
    }

    #[test]
    fn marked_text_jump_records_the_original_location_only_once() {
        let mut tab = Tab::default();
        let mut layout = Layout::new(100, (612., 792.));
        layout.resize((700., 500.));
        let old = layout.place();
        let rect = (0.2, 0.45, 0.4, 0.04);
        assert!(tab.reveal_rect(&mut layout, 60, rect));
        assert_eq!(layout.current(), 60);
        assert!(!tab.reveal_rect(&mut layout, 60, rect));
        assert!(!tab.reveal_rect(&mut layout, 100, rect));
        assert_eq!(tab.back, [old]);
    }

    #[test]
    fn rotation_reveals_hit_in_display_coordinates() {
        let mut l = Layout::new(100, (612., 792.));
        l.scale = Scale::Custom(4.);
        l.resize((700., 500.));
        let search = Search {
            hits: vec![(80, (0.11, 0.15, 0.02, 0.06))],
            ..Default::default()
        };
        for _ in 0..4 {
            l.rotate(true);
            l.x = 0.;
            search.reveal(&mut l, true);
            let (u, v) = l.at(80, (350., 160.));
            assert_eq!(l.current(), 80);
            assert!((u - 0.12).abs() < 0.0001 && (v - 0.18).abs() < 0.0001);
        }
    }

    #[test]
    fn distant_mark_reveals_the_exact_hit_and_correct_page_at_high_zoom() {
        let mut l = Layout::new(200_000, (612., 792.));
        l.scale = Scale::Custom(8.);
        l.resize((700., 500.));
        let search = Search {
            hits: vec![(199_998, (0.91, 0.001, 0.02, 0.002))],
            ..Default::default()
        };
        search.reveal(&mut l, true);
        let (x, y, w, h) = l.rect(199_998);
        assert_eq!(l.current(), 199_998);
        assert!((x + w * 0.92 - 350.).abs() < 0.01);
        assert!((y + h * 0.002 - 160.).abs() < 0.01);
    }

    #[test]
    #[ignore = "Local PDFium and scripts/make-sample.py"]
    fn pdfium_search_flags_are_independent_and_return_visible_context() {
        let _lock = crate::pdfium::ENGINE_TEST.lock().unwrap();
        let engine = crate::pdfium::Engine::new().unwrap();
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/samples/reading.pdf");
        let doc = engine.open(&path, None).unwrap();
        let find = |q, match_case, whole_word| {
            doc.find(
                0,
                q,
                crate::protocol::FindOptions {
                    match_case,
                    whole_word,
                    #[cfg(feature = "pro")]
                    ocr: false,
                    #[cfg(feature = "pro")]
                    tier: Default::default(),
                },
            )
            .unwrap()
            .groups
        };
        assert!(find("field", true, false).is_empty());
        assert!(find("FIEL", false, true).is_empty());
        assert_eq!(find("fiel", false, false).len(), 1);
        assert_eq!(find("field", false, true).len(), 1);
        let exact = find("FIELD", true, true);
        assert_eq!(exact.len(), 1);
        let lines = doc.previews(0, &[exact[0].0]).unwrap();
        assert!(lines[0].text.contains("FIELD ATLAS"), "{lines:?}");
        assert!(!lines[0].text.contains(['\r', '\n']));
        let hit = find("ATLAS", true, true);
        let line = doc.previews(0, &[hit[0].0]).unwrap().pop().unwrap();
        assert_eq!(
            line.text
                .encode_utf16()
                .skip(line.offset as usize)
                .take(5)
                .collect::<Vec<_>>(),
            "ATLAS".encode_utf16().collect::<Vec<_>>()
        );
    }

    #[test]
    fn one_occurrence_across_runs_is_one_preview_and_one_navigation_step() {
        let mut s = Search::default();
        let r = (0., 0., 1., 0.1);
        s.append(3, &[r, r, r], vec![(2, 2), (18, 3)]);
        s.append(0, &[r], vec![(5, 1)]);
        assert_eq!(s.hits.len(), 3);
        assert_eq!(s.tails[&0].len(), 1);
        let Some(Request::Previews(req)) = s.previews(0, 3) else {
            panic!()
        };
        assert_eq!((req.page, req.first), (0, 2));
        assert_eq!(req.starts, [5]);
        assert!(s.previews(0, 3).is_none());
        s.ready(2, vec![Default::default()]);
        let Some(Request::Previews(req)) = s.previews(0, 3) else {
            panic!()
        };
        assert_eq!((req.page, req.first), (3, 0));
        assert_eq!(req.starts, [2, 18]);
        s.ready(0, vec![Default::default(); 2]);
        assert!(s.previews(0, 3).is_none());
    }

    #[test]
    fn rapid_scrolling_bounds_preview_storage() {
        let mut s = Search::default();
        for i in 0..500 {
            s.append(i, &[(0., 0., 1., 0.1)], vec![(4, 1)]);
            assert!(s.previews(i, i + 1).is_some());
            s.ready(i, vec![Default::default()]);
            assert!(s.lines.len() <= 17);
        }
    }
}
