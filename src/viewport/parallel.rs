//! A single translated page follows the reading position in the live layout.
//! Matching stays local. A translated selection paints a separate overlay,
//! never a PDF selection, a citation or a navigation action.
use super::selection::ParallelSource;
use super::*;
use crate::{
    pdfium::MAX_RECTS,
    protocol::{
        MAX_PASSAGE_RECTS, MAX_PRO_TEXT_CHARS, PageMatches, ParallelResult, ParallelTarget,
    },
};

#[derive(Default)]
struct Source {
    token: u64,
    rects: Vec<Rect>,
    indices: Vec<usize>,
    settled: bool,
}

#[derive(Default)]
struct Mark {
    indices: Vec<usize>,
    phrase: String,
    partial: bool,
    rects: Vec<Rect>,
}

pub(super) enum Overlay<'a> {
    Text(&'a [Rect]),
    Marker(Rect),
}

pub(super) struct Watch {
    id: u64,
    page: usize,
    groups: Vec<Vec<Rect>>,
    frame: Option<(Rect, Point, u8)>,
    current: Option<usize>,
    fraction: Option<f32>,
    source: Source,
    mark: Mark,
    pending: Option<u64>,
}

fn valid(&(x, y, w, h): &Rect) -> bool {
    x >= 0.
        && y >= 0.
        && w > 0.
        && h > 0.
        && x + w <= 1. + f32::EPSILON
        && y + h <= 1. + f32::EPSILON
}

// PDFium's loose selection cells can extend beyond the ink on both sides of
// a line. A shared edge or a sliver of an adjacent row is not a selection.
fn overlaps((x, y, w, h): Rect, (u, v, a, b): Rect) -> bool {
    w > 0.
        && h > 0.
        && a > 0.
        && b > 0.
        && (x + w).min(u + a) - x.max(u) >= 0.5 * w.min(a)
        && (y + h).min(v + b) - y.max(v) >= 0.5 * h.min(b)
}

// A phrase can appear elsewhere on the page. Only refine the paragraph
// overlay for one complete, unambiguous hit in the selected paragraph.
fn unique_hit<'a>(hits: &'a PageMatches, paragraph: &[Rect]) -> Option<&'a [Rect]> {
    if hits.rects.len() >= MAX_RECTS || !hits.rects.iter().all(valid) {
        return None;
    }
    let mut start = 0;
    let mut found = None;
    for &(_, end) in &hits.groups {
        let rects = hits.rects.get(start..end)?;
        start = end;
        if !rects.is_empty()
            && rects
                .iter()
                .all(|&r| paragraph.iter().any(|&p| overlaps(r, p)))
        {
            if found.is_some() {
                return None;
            }
            found = Some(rects);
        }
    }
    found
}

impl Watch {
    fn parse(arg: &Value, pages: usize) -> Option<Self> {
        let (id, page, groups) = <(u64, usize, Vec<Vec<Rect>>)>::deserialize(arg).ok()?;
        if page >= pages || groups.len() > MAX_RECTS {
            return None;
        }
        let mut left = MAX_RECTS;
        for group in &groups {
            left = left.checked_sub(group.len())?;
            if group.len() > MAX_PASSAGE_RECTS || !group.iter().all(valid) {
                return None;
            }
        }
        (left < MAX_RECTS).then_some(Self {
            id,
            page,
            groups,
            frame: None,
            current: None,
            fraction: None,
            source: Source::default(),
            mark: Mark::default(),
            pending: None,
        })
    }

    fn lookup(&mut self, target: Option<ParallelTarget>) -> Option<Request> {
        use std::sync::atomic::{AtomicU64, Ordering};
        // The same watch can be removed and installed again for one page.
        // A late reply from the previous instance must not repaint it.
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let ticket = if target.is_some() {
            *self.pending.insert(NEXT.fetch_add(1, Ordering::Relaxed))
        } else {
            self.pending.take()?
        };
        Some(Request::ParallelLookup {
            ticket,
            page: self.page,
            target,
        })
    }

    fn indices(&self, selected: &[Rect]) -> Vec<usize> {
        if selected.is_empty() {
            return Vec::new();
        }
        // Narrow dense selections to rows in the same vertical band.
        let mut rows = selected.to_vec();
        rows.sort_unstable_by(|a, b| a.1.total_cmp(&b.1));
        let height = rows.iter().map(|r| r.3).fold(0., f32::max);
        let intersects = |&r: &Rect| {
            let first = rows.partition_point(|s| s.1 + height < r.1);
            rows[first..]
                .iter()
                .take_while(|s| s.1 < r.1 + r.3)
                .any(|&s| overlaps(r, s))
        };
        self.groups
            .iter()
            .enumerate()
            .filter_map(|(i, group)| group.iter().any(intersects).then_some(i))
            .collect()
    }

    fn message(&self, text: &str) -> Value {
        let text = if text.contains('\0') || text.chars().nth(MAX_PRO_TEXT_CHARS).is_some() {
            ""
        } else {
            text
        };
        json!({"id": self.id, "page": self.page, "indices": self.source.indices, "text": text})
    }

    fn select(
        &mut self,
        token: u64,
        rects: &[Rect],
        source: Option<ParallelSource<'_>>,
    ) -> (Option<Value>, Option<Request>) {
        let settled = source.is_some();
        if self.source.token == token
            && self.source.rects == rects
            && self.source.settled == settled
        {
            return (None, None);
        }
        let indices = self.indices(rects);
        let changed = self.source.indices != indices
            || self.source.token != token && (!rects.is_empty() || !self.mark.indices.is_empty())
            || self.source.rects.is_empty() != rects.is_empty();
        self.mark = Mark::default();
        self.source = Source {
            token,
            rects: rects.to_vec(),
            indices,
            settled,
        };
        let mut text = "";
        let mut target = None;
        if !self.source.indices.is_empty() {
            match source {
                Some(ParallelSource::Cached(value)) => text = value,
                Some(ParallelSource::Range(start, end)) => {
                    target = Some(ParallelTarget::Selection { start, end });
                }
                None => {}
            }
        }
        let message = (changed || !text.is_empty()).then(|| self.message(text));
        (message, self.lookup(target))
    }

    fn mark(&mut self, arg: &Value) -> Option<Request> {
        let values = arg.as_array()?;
        if !(2..=4).contains(&values.len()) || values[0].as_u64()? != self.id {
            return None;
        }
        if values[1].as_array()?.len() > self.groups.len() {
            return None;
        }
        let mut indices = Vec::<usize>::deserialize(&values[1]).ok()?;
        indices.sort_unstable();
        indices.dedup();
        let partial = values.get(3).map_or(Some(false), Value::as_bool)?;
        if (partial && indices.len() != 1)
            || indices
                .iter()
                .any(|&i| self.groups.get(i).is_none_or(Vec::is_empty))
        {
            return None;
        }
        let phrase = values
            .get(2)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| indices.len() == 1 && s.len() <= 1024 && !s.contains('\0'))
            .unwrap_or("");
        if self.mark.indices == indices
            && self.mark.phrase == phrase
            && self.mark.partial == partial
        {
            return None;
        }
        // A partial selection must never flash the entire paragraph while
        // dragging or waiting for the PDF/OCR lookup to finish.
        let rects = if partial {
            Vec::new()
        } else {
            indices
                .iter()
                .flat_map(|&i| self.groups[i].iter().copied())
                .collect()
        };
        self.mark = Mark {
            indices,
            phrase: phrase.into(),
            partial,
            rects,
        };
        self.lookup((!phrase.is_empty()).then(|| ParallelTarget::Phrase(phrase.into())))
    }

    fn overlay(&self, l: &Layout) -> Overlay<'_> {
        if !self.mark.partial || !self.mark.rects.is_empty() {
            return Overlay::Text(&self.mark.rects);
        }
        // Work in the unrotated page so the marker follows the first line
        // through turns, but keep its thickness and gap in logical pixels.
        let (x, y, _, h) = self.groups[self.mark.indices[0]][0];
        let (width, height) = l.document_size(self.page);
        let px = 1. / (width * l.factor);
        let length = h.min(18. / (height * l.factor));
        Overlay::Marker((x - 5.5 * px, y + (h - length) * 0.5, 2.5 * px, length))
    }

    fn answer(&mut self, ticket: u64, result: ParallelResult) -> Option<Value> {
        if self.pending != Some(ticket) {
            return None;
        }
        self.pending = None;
        match result {
            ParallelResult::Text(text)
                if !text.is_empty()
                    && !self.source.indices.is_empty()
                    && self.mark.indices.is_empty() =>
            {
                return Some(self.message(&text));
            }
            ParallelResult::Hits(hits) if !self.mark.phrase.is_empty() => {
                if let Some(rects) = unique_hit(&hits, &self.groups[self.mark.indices[0]]) {
                    self.mark.rects = rects.to_vec();
                }
            }
            _ => {}
        }
        None
    }

    fn nearest(&self, l: &Layout) -> Option<usize> {
        // At the page boundary, expose the title even when the entire PDF
        // fits and a third of the way down would skip several paragraphs.
        if l.rotation == 0 && l.max_x() < 1. && l.y <= l.top(self.page) + 1. {
            return self.groups.iter().position(|g| !g.is_empty());
        }
        // Measure along the original page's reading axis, even after rotation.
        // Short headings count across the view. At high zoom penalize columns
        // outside the visible strip, breaking ties by proximity to the pivot.
        let (u, v) = l.at(self.page, (l.view.0 * 0.5, l.view.1 * 0.32));
        let a = l.at(self.page, (0., 0.)).0;
        let b = l.at(self.page, l.view).0;
        let (width, height) = l.document_size(self.page);
        let mut best = (f32::INFINITY, f32::INFINITY, true);
        let mut found = None;
        for (index, rects) in self.groups.iter().enumerate() {
            for &(x, y, w, h) in rects {
                let offscreen = (x - a.max(b)).max(a.min(b) - x - w).max(0.);
                let dy = (y - v).max(v - y - h).max(0.);
                let dx = (x - u).max(u - x - w).max(0.);
                let score = (
                    dy * height + offscreen * width,
                    dx,
                    self.current != Some(index),
                );
                if score < best {
                    best = score;
                    found = Some(index);
                }
            }
        }
        found
    }

    // Use the displayed reading axis, including a page turned upside down.
    // A quarter turn puts the lines side by side instead of top to bottom.
    fn long_span(&self, l: &Layout, index: usize) -> Option<(f32, f32)> {
        if l.rotation % 2 == 1 || l.view.1 <= 0. {
            return None;
        }
        let (mut top, mut bottom) = (1.0_f32, 0.0_f32);
        for &rect in self.groups.get(index)? {
            let (_, y, _, h) = l.display_rect(rect);
            top = top.min(y);
            bottom = bottom.max(y + h);
        }
        let span = bottom - top;
        (span * l.rect(self.page).3 > l.view.1 / 3.).then_some((top, span))
    }

    fn observe(&mut self, l: &Layout) -> Option<usize> {
        if self.page >= l.pages.len() {
            return None;
        }
        let frame = (l.rect(self.page), l.view, l.rotation);
        if self.frame == Some(frame) {
            return None;
        }
        self.frame = Some(frame);
        if self.page != l.current() {
            self.current = None;
            self.fraction = None;
            return None;
        }
        let index = self.nearest(l)?;
        let fraction = self.long_span(l, index).map(|(top, span)| {
            let (_, y, _, height) = frame.0;
            (((l.view.1 * 0.32 - y) / height - top) / span).clamp(0., 1.)
        });
        // Compare with the last published position so small wheel deltas
        // accumulate, while suppressing subpixel layout jitter.
        let moved = match (self.fraction, fraction) {
            (Some(a), Some(b)) => (a - b).abs() >= 0.01 || a != b && (b == 0. || b == 1.),
            _ => self.fraction != fraction,
        };
        if self.current.replace(index) == Some(index) && !moved {
            return None;
        }
        self.fraction = fraction;
        Some(index)
    }

    fn visible(&self, l: &Layout, index: usize) -> bool {
        if self.page != l.current() {
            return false;
        }
        let (left, top, width, height) = l.rect(self.page);
        self.groups.get(index).is_some_and(|g| {
            g.iter().any(|&rect| {
                let (x, y, w, h) = l.display_rect(rect);
                left + (x + w) * width > 0.
                    && left + x * width < l.view.0
                    && top + y * height >= 0.
                    && top + (y + h) * height <= l.view.1
            })
        })
    }

    fn scroll(&mut self, l: &mut Layout, id: u64, index: usize, fraction: Option<f32>) -> bool {
        if self.id != id || self.page != l.current() {
            return false;
        }
        let Some(&rect) = self.groups.get(index).and_then(|group| group.first()) else {
            return false;
        };
        // Unlike a click, following the other pane must not record a jump.
        let (x, y, w, h) = l.display_rect(rect);
        let (left, _, width, height) = l.rect(self.page);
        let progress = fraction
            .filter(|f| (0.0..=1.0).contains(f))
            .zip(self.long_span(l, index));
        if self.current == Some(index)
            && (progress.is_none()
                || self
                    .fraction
                    .zip(fraction)
                    .is_some_and(|(a, b)| (a - b).abs() < 1e-5))
        {
            return false;
        }
        let center = left + (x + w * 0.5) * width;
        if l.rotation % 2 == 1 || center < 15. || center > l.view.0 - 15. {
            l.x += center - l.view.0 * 0.5;
        }
        let point = progress.map_or(y + h * 0.5, |(fraction, (top, span))| top + fraction * span);
        let target =
            l.top(self.page) + f64::from(point) * f64::from(height) - f64::from(l.view.1 * 0.32);
        l.y = target;
        l.clamp();
        self.keep_page(l);
        // At either end the requested line may never reach the pivot. Consume
        // the actual position now so the next paint won't move the other pane.
        self.observe(l);
        true
    }

    fn keep_page(&self, l: &mut Layout) {
        // Layout::current treats the last pixel as the final page. Reaching
        // it by clicking or scrolling to this page's last paragraph must not
        // start a follow request for a short final page visible below it.
        if self.page + 1 < l.pages.len() && l.y >= l.max_y() - 1. {
            l.y = (l.max_y() - 2.).max(0.);
        }
    }
}

impl Reader {
    pub(super) fn watch_parallel(&mut self, arg: &Value) {
        if let Some(request) = self.parallel.as_mut().and_then(|w| w.lookup(None)) {
            self.send(request);
        }
        self.parallel = self
            .layout
            .as_ref()
            .and_then(|l| Watch::parse(arg, l.pages.len()));
        if let Some(watch) = &mut self.parallel {
            watch.source.token = self.selection.token;
        }
    }

    pub(super) fn mark_parallel(&mut self, arg: &Value) {
        if self.parallel_split
            && let (Some(watch), Some(l)) = (&mut self.parallel, &self.layout)
            && watch.page == l.current()
        {
            let request = watch.mark(arg);
            // A selection on the right supersedes the previous one on the
            // left. Do not echo its removal as another PDF gesture.
            if !watch.mark.indices.is_empty()
                && (!watch.source.rects.is_empty() || self.selection.passage.is_some())
            {
                self.clear_selection();
                if let Some(watch) = &mut self.parallel {
                    watch.source = Source {
                        token: self.selection.token,
                        ..Source::default()
                    };
                }
            }
            if let Some(request) = request {
                self.send(request);
            }
        }
    }

    pub(super) fn parallel_marks(&self, page: usize, l: &Layout) -> Overlay<'_> {
        self.parallel
            .as_ref()
            .filter(|w| {
                self.parallel_split
                    && w.page == page
                    && w.source.token == self.selection.token
                    && l.current() == page
            })
            .map_or(Overlay::Text(&[]), |w| w.overlay(l))
    }

    pub(super) fn parallel_reply(&mut self, ticket: u64, page: usize, result: ParallelResult) {
        if self.parallel_split
            && let (Some(watch), Some(l)) = (&mut self.parallel, &self.layout)
            && watch.page == page
            && page == l.current()
            && watch.source.token == self.selection.token
            && let Some(message) = watch.answer(ticket, result)
        {
            self.cx.emit("parallelSelection", message);
        }
    }

    pub(super) fn publish_parallel(&mut self) {
        let (Some(watch), Some(l)) = (&mut self.parallel, &self.layout) else {
            return;
        };
        if let Some(index) = watch.observe(l) {
            self.cx.emit(
                "parallelPosition",
                json!({
                    "id": watch.id, "page": watch.page, "index": index, "fraction": watch.fraction
                }),
            );
        }
        let (message, request) = if self.parallel_split && watch.page == l.current() {
            let (rects, source) = self
                .selection
                .parallel_selection(watch.page, matches!(self.drag, Drag::Select { .. }));
            watch.select(self.selection.token, rects, source)
        } else {
            watch.mark = Mark::default();
            let (clear, cancel) = watch.select(self.selection.token, &[], None);
            (clear, cancel.or_else(|| watch.lookup(None)))
        };
        if let Some(message) = message {
            self.cx.emit("parallelSelection", message);
        }
        if let Some(request) = request {
            self.send(request);
        }
    }

    pub(super) fn sync_parallel_jump(&mut self) {
        if let (Some(watch), Some(l), Some((page, _))) = (
            &mut self.parallel,
            &mut self.layout,
            &self.selection.passage,
        ) && watch.page == *page
        {
            watch.keep_page(l);
            watch.observe(l);
        }
    }

    pub(super) fn scroll_parallel(&mut self, arg: &Value) {
        if let (Some(watch), Some(l)) = (&mut self.parallel, &mut self.layout)
            && let Some(id) = arg[0].as_u64()
            && let Some(index) = arg[1].as_u64().and_then(|i| usize::try_from(i).ok())
            && !(arg[2] == true && watch.visible(l, index))
            && watch.scroll(l, id, index, arg[2].as_f64().map(|v| v as f32))
        {
            self.zoom_burst.wait_until = None;
            self.search.preserve_position = true;
            self.rail_current = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> Layout {
        let mut l = Layout::new(1, (600., 1000.));
        l.scale = Scale::Custom(0.75);
        l.resize((640., 300.));
        l.y = 0.;
        l
    }

    fn watch(page: usize) -> Watch {
        Watch::parse(
            &json!([
                18,
                page,
                [
                    [[0.05, 0.01, 0.1, 0.02], [0.05, 0.17, 0.1, 0.02]],
                    [],
                    [[0.1, 0.4, 0.8, 0.02]],
                    [[0.1, 0.8, 0.8, 0.02]],
                    [[0.1, 0.97, 0.8, 0.02]]
                ]
            ]),
            page + 1,
        )
        .unwrap()
    }

    #[test]
    fn selection_tracks_actual_lines_once_and_never_reads_the_space_between_them() {
        let mut w = watch(3);
        let rects = [(0.11, 0.399, 0.03, 0.023), (0.08, 0.17, 0.01, 0.02)];
        let (notice, request) = w.select(7, &rects, None);
        assert_eq!(
            notice.unwrap(),
            json!({"id":18, "page":3, "indices":[0,2], "text":""})
        );
        assert!(request.is_none());
        let (notice, request) = w.select(7, &rects, Some(ParallelSource::Range(5, 19)));
        assert!(notice.is_none());
        let Some(Request::ParallelLookup {
            ticket,
            page: 3,
            target: Some(ParallelTarget::Selection { start: 5, end: 19 }),
        }) = request
        else {
            panic!()
        };
        let repeat = w.select(7, &rects, Some(ParallelSource::Range(5, 19)));
        assert!(repeat.0.is_none() && repeat.1.is_none());
        let message = w
            .answer(ticket, ParallelResult::Text("山谷".into()))
            .unwrap();
        assert_eq!(
            message,
            json!({"id":18, "page":3, "indices":[0,2], "text":"山谷"})
        );
        assert!(
            w.answer(ticket, ParallelResult::Text("stale".into()))
                .is_none()
        );

        // Inside the heading's overall bounds but outside both of its lines.
        let gap = [(0.1, 0.09, 0.02, 0.03), (0.1, 0.419, 0.03, 0.02)];
        let (clear, request) = w.select(8, &gap, Some(ParallelSource::Cached("outside")));
        assert_eq!(
            clear.unwrap(),
            json!({"id":18, "page":3, "indices":[], "text":""})
        );
        assert!(request.is_none());
        let (word, request) = w.select(9, &rects[..1], Some(ParallelSource::Cached("词")));
        assert_eq!(word.unwrap()["text"], "词");
        assert!(request.is_none());
        let clear = w.select(10, &[], None).0.unwrap();
        assert_eq!(clear["indices"], json!([]));
        assert_eq!(clear["text"], "");
    }

    #[test]
    fn translated_marks_neither_echo_nor_navigate_and_do_not_replace_pdf_selections() {
        let mut w = watch(0);
        let l = layout();
        w.observe(&l);
        let frame = w.frame;
        let rects = [(0.15, 0.4, 0.02, 0.02)];
        w.select(1, &rects, Some(ParallelSource::Range(2, 3)));
        let old = w.pending.unwrap();
        let request = w.mark(&json!([18, [3, 2, 3]]));
        assert!(
            matches!(request, Some(Request::ParallelLookup { ticket, target:None, .. }) if ticket == old)
        );
        assert!(w.answer(old, ParallelResult::Text("late".into())).is_none());
        assert_eq!(w.mark.rects, [w.groups[2][0], w.groups[3][0]]);
        for invalid in [json!([17, []]), json!([18, [1]]), json!([18, [5]])] {
            assert!(w.mark(&invalid).is_none());
            assert_eq!(w.mark.indices, [2, 3]);
        }
        let repeat = w.select(1, &rects, Some(ParallelSource::Range(2, 3)));
        assert!(repeat.0.is_none() && repeat.1.is_none());
        assert_eq!(w.source.rects, rects);
        assert_eq!(w.source.indices, [2]);
        assert_eq!(w.frame, frame);
        assert_eq!(w.observe(&l), None);
        w.mark(&json!([18, []]));
        assert!(w.mark.rects.is_empty());
        assert_eq!(w.source.rects, rects);
    }

    #[test]
    fn only_the_current_unique_phrase_in_the_target_paragraph_refines_the_overlay() {
        let mut w = watch(0);
        let phrase = json!([18, [0], "two lines"]);
        let a = (0.05, 0.01, 0.02, 0.02);
        let b = (0.08, 0.17, 0.05, 0.02);
        let elsewhere = w.groups[3][0];
        let hits = |groups| {
            ParallelResult::Hits(PageMatches {
                rects: vec![a, b, elsewhere],
                groups,
                ..Default::default()
            })
        };
        w.mark(&phrase);
        let old = w.pending.unwrap();
        assert!(w.mark(&phrase).is_none());
        assert_eq!(w.pending, Some(old));
        w.mark(&json!([18, []]));
        w.answer(old, hits(vec![(0, 2), (1, 3)]));
        assert!(w.mark.rects.is_empty());
        w.mark(&phrase);
        w.answer(w.pending.unwrap(), hits(vec![(0, 1), (1, 2), (2, 3)]));
        assert_eq!(w.mark.rects, w.groups[0]); // Ambiguous within the paragraph.
        w.mark(&json!([18, [0], "different"]));
        w.answer(w.pending.unwrap(), hits(vec![(0, 2), (1, 3)]));
        assert_eq!(w.mark.rects, [a, b]);
        assert!(w.select(2, &[], None).0.is_some());
        assert!(w.mark.rects.is_empty());
    }

    #[test]
    fn partial_selections_only_paint_text_after_a_unique_current_hit() {
        let mut w = watch(0);
        let l = layout();
        let hit = (0.08, 0.01, 0.02, 0.02);
        let hits = |rects: Vec<Rect>| {
            ParallelResult::Hits(PageMatches {
                groups: (0..rects.len()).map(|i| (i as i32, i + 1)).collect(),
                rects,
                ..Default::default()
            })
        };
        let drag = json!([18, [0], null, true]);
        w.mark(&json!([18, [0]]));
        w.mark(&drag);
        assert!(matches!(w.overlay(&l), Overlay::Marker(_)));
        assert!(w.pending.is_none());

        w.mark(&json!([18, [0], "old", true]));
        let old = w.pending.unwrap();
        assert!(matches!(w.overlay(&l), Overlay::Marker(_)));
        w.mark(&json!([18, [0], "repeated", true]));
        w.answer(old, hits(vec![hit]));
        assert!(matches!(w.overlay(&l), Overlay::Marker(_)));
        w.answer(w.pending.unwrap(), hits(vec![hit, w.groups[0][1]]));
        assert!(matches!(w.overlay(&l), Overlay::Marker(_)));

        w.mark(&json!([18, [0], "unique", true]));
        w.answer(w.pending.unwrap(), hits(vec![hit]));
        assert!(matches!(w.overlay(&l), Overlay::Text(r) if r == [hit]));
        w.mark(&drag);
        assert!(matches!(w.overlay(&l), Overlay::Marker(_)));
        w.mark(&json!([18, [0]]));
        assert!(matches!(w.overlay(&l), Overlay::Text(r) if r == w.groups[0]));
        w.mark(&json!([18, []]));
        assert!(matches!(w.overlay(&l), Overlay::Text([])));
    }

    #[test]
    fn marker_stays_outside_the_first_line_under_rotation_and_zoom() {
        let mut w = watch(0);
        w.mark(&json!([18, [0], null, true]));
        let (x, y, _, h) = w.groups[0][0];
        for rotation in 0..4 {
            let mut l = Layout::oriented(1, (600., 1000.), rotation);
            for scale in [0.25, 3.] {
                l.scale = Scale::Custom(scale);
                l.resize((640., 300.));
                let Overlay::Marker(r @ (u, v, a, b)) = w.overlay(&l) else {
                    panic!("missing paragraph marker")
                };
                assert!(u + a < x && (v + b * 0.5 - y - h * 0.5).abs() < 1e-5);
                let (_, _, width, height) = l.rect(0);
                let (_, _, dw, dh) = l.display_rect(r);
                let (thickness, length) = if rotation % 2 == 0 {
                    (dw * width, dh * height)
                } else {
                    (dh * height, dw * width)
                };
                assert!((thickness - 2.5).abs() < 1e-4);
                assert!((length - (h * 1000. * l.factor).min(18.)).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn opening_a_fitted_page_starts_at_its_heading() {
        let mut l = Layout::new(2, (600., 1000.));
        l.scale = Scale::Custom(0.75);
        l.resize((640., 750.));
        l.y = l.top(0);
        assert_eq!(watch(0).observe(&l), Some(0));
    }

    #[test]
    fn first_frame_then_only_paragraph_changes_include_all_lines() {
        let mut l = layout();
        let mut w = watch(0);
        w.groups[0][1].1 = 0.08;
        assert_eq!(w.observe(&l), Some(0));
        assert_eq!(w.fraction, None);
        assert_eq!(w.observe(&l), None);
        l.y = 130.; // The second line of the short heading is still closest.
        assert_eq!(w.observe(&l), None);
        l.y = 240.;
        assert_eq!(w.observe(&l), Some(2));
        let place = l.place();
        assert!(!w.scroll(&mut l, 18, 2, None)); // No snap on an echo from the pane.
        assert!(!w.scroll(&mut l, 18, 2, Some(0.75)));
        assert_eq!(l.place(), place);
        l.y += 40.;
        assert_eq!(w.observe(&l), None);
    }

    #[test]
    fn long_paragraph_progress_uses_all_lines_in_both_directions_without_echoes() {
        for rotation in [0, 2] {
            let mut l = Layout::oriented(1, (600., 1000.), rotation);
            l.scale = Scale::Custom(0.75);
            l.resize((640., 300.));
            let mut w = watch(0);
            w.groups = vec![vec![
                (0.1, 0.44, 0.8, 0.02),
                (0.1, 0.78, 0.8, 0.02),
                (0.1, 0.20, 0.8, 0.02),
            ]];
            assert!(w.scroll(&mut l, 18, 0, Some(0.25)));
            assert!((w.fraction.unwrap() - 0.25).abs() < 1e-5);
            assert_eq!(w.observe(&l), None);
            assert!(!w.scroll(&mut l, 18, 0, Some(0.25)));
            let y = l.y;
            assert!(w.scroll(&mut l, 18, 0, Some(0.75)));
            assert!((l.y - y - 0.3 * f64::from(l.rect(0).3)).abs() < 0.001);
            assert_eq!(w.observe(&l), None);
            let delta = 0.004 * f64::from(l.rect(0).3);
            l.y += delta;
            assert_eq!(w.observe(&l), None);
            l.y += delta;
            assert_eq!(w.observe(&l), Some(0));
            assert!(w.fraction.unwrap() > 0.76);
            assert_eq!(w.observe(&l), None);
        }
    }

    #[test]
    fn sideways_paragraphs_keep_index_only_scrolling() {
        let mut l = Layout::oriented(1, (600., 1000.), 1);
        l.scale = Scale::Custom(1.);
        l.resize((640., 300.));
        let mut w = watch(0);
        w.groups = vec![vec![(0.1, 0.2, 0.8, 0.03)]];
        assert_eq!(w.observe(&l), Some(0));
        assert_eq!(w.fraction, None);
        assert!(!w.scroll(&mut l, 18, 0, Some(0.5)));
    }

    #[test]
    fn stale_requests_and_unlocated_rows_cannot_move_the_reader() {
        let mut l = Layout::new(2, (600., 1000.));
        l.resize((640., 300.));
        let mut w = watch(0);
        let start = l.place();
        assert!(!w.scroll(&mut l, 17, 2, None));
        assert!(!w.scroll(&mut l, 18, 1, None));
        assert!(!w.scroll(&mut l, 18, 8, None));
        assert_eq!(l.place(), start);
        l.y = l.top(1);
        let next = l.place();
        assert_eq!(w.observe(&l), None);
        assert!(!w.scroll(&mut l, 18, 2, None));
        assert_eq!(l.place(), next);
        assert_eq!(watch(1).observe(&layout()), None);
    }

    #[test]
    fn clamped_endpoints_do_not_snap_the_other_pane_back() {
        let mut l = layout();
        let mut w = watch(0);
        assert_eq!(w.observe(&l), Some(0));
        assert!(w.scroll(&mut l, 18, 4, None));
        assert_eq!(l.y, l.max_y());
        assert_eq!(w.nearest(&l), Some(3));
        assert_eq!(w.observe(&l), None);
        l.y -= 4.;
        assert_eq!(w.observe(&l), None);
        assert!(w.scroll(&mut l, 18, 0, None));
        assert_eq!(l.y, 0.);
        assert_eq!(w.observe(&l), None);
        l.y = 360.;
        assert_eq!(w.observe(&l), Some(2));
    }

    #[test]
    fn end_of_penultimate_page_does_not_switch_to_a_short_last_page() {
        let mut l = Layout::new(2, (600., 500.));
        l.scale = Scale::Custom(0.75);
        l.resize((640., 800.));
        l.y = 0.;
        let mut w = watch(0);
        assert!(w.scroll(&mut l, 18, 4, None));
        assert!(l.y > 240.);
        assert_eq!(l.current(), 0);
        assert_eq!(w.observe(&l), None);
        l.y = l.max_y(); // The same paragraph clicked via showPassage.
        assert_eq!(l.current(), 1);
        w.keep_page(&mut l);
        assert_eq!(l.current(), 0);
    }

    #[test]
    fn follows_the_original_line_under_zoom_and_all_rotations_on_a_long_document() {
        let page = 50_000;
        for rotation in 0..4 {
            let mut l = Layout::oriented(page + 2, (600., 1000.), rotation);
            l.scale = Scale::Custom(3.);
            l.resize((360., 300.));
            l.y = l.top(page);
            let mut w = watch(page);
            assert!(w.scroll(&mut l, 18, 2, None));
            assert_eq!(l.current(), page);
            let (x, y) = l.at(page, (l.view.0 * 0.5, l.view.1 * 0.32));
            assert!((x - 0.5).abs() < 1e-5 && (y - 0.41).abs() < 1e-5);
            assert_eq!(w.observe(&l), None);
            assert_eq!(watch(page).observe(&l), Some(2));
            assert!(w.scroll(&mut l, 18, 3, None));
            assert_eq!(watch(page).observe(&l), Some(3));
        }
    }

    #[test]
    fn horizontal_pan_selects_the_visible_column() {
        let mut l = layout();
        l.resize((160., 300.));
        let mut w = Watch::parse(
            &json!([
                12,
                0,
                [[[0.05, 0.08, 0.25, 0.02]], [[0.70, 0.10, 0.25, 0.02]]]
            ]),
            1,
        )
        .unwrap();
        l.x = -210.;
        assert_eq!(w.observe(&l), Some(0));
        l.x = 210.;
        assert_eq!(w.observe(&l), Some(1));
    }

    #[test]
    fn null_empty_and_invalid_geometry_disable_watching() {
        assert!(Watch::parse(&Value::Null, 1).is_none());
        assert!(Watch::parse(&json!([18, 0, [[], []]]), 1).is_none());
        assert!(Watch::parse(&json!([18, 2, [[[0., 0., 1., 1.]]]]), 1).is_none());
        assert!(Watch::parse(&json!([18, 0, [[[0., 0.5, 1., 1.]]]]), 1).is_none());
        let oversized = vec![(0., 0., 1., 1.); MAX_PASSAGE_RECTS + 1];
        assert!(Watch::parse(&json!([18, 0, [oversized]]), 1).is_none());
    }
}
