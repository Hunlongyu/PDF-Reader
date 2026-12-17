//! The worker returns geometry once per page. Pointer moves never need PDFium
//! for ordinary text pages, even when the render worker is busy.
use super::*;
use crate::protocol::{Part, PdfError};

#[cfg(feature = "pro")]
mod context;

#[cfg(feature = "pro")]
pub(super) enum ParallelSource<'a> {
    Cached(&'a str),
    Range(usize, usize),
}

// PDFium indices are non-negative i32s. Preserve the source of each endpoint
// through the renderer's JSON requests, even if the page is evicted on a drag.
#[cfg(feature = "pro")]
pub(crate) const OCR_INDEX: usize = 1 << 31;

#[derive(Clone, Copy)]
struct Run {
    first: usize,
    last: usize,
    bounds: Rect,
    vertical: bool,
}

fn union((x, y, w, h): Rect, (u, v, a, b): Rect) -> Rect {
    let left = x.min(u);
    let top = y.min(v);
    (
        left,
        top,
        (x + w).max(u + a) - left,
        (y + h).max(v + b) - top,
    )
}

fn axes((x, y, w, h): Rect, vertical: bool) -> Rect {
    if vertical { (y, x, h, w) } else { (x, y, w, h) }
}

// PDFium splits a single visual line at font/script changes. Compare the
// cross-axis overlap and the gap in PDF points, not normalized page fractions.
fn adjacent(a: Rect, b: Rect, size: Point, vertical: bool) -> bool {
    let (x, y, w, h) = axes(a, vertical);
    let (u, v, s, t) = axes(b, vertical);
    let (along, across) = if vertical { (size.1, size.0) } else { size };
    let gap = (u - x - w).max(x - u - s);
    let overlap = (y + h).min(v + t) - y.max(v);
    overlap >= 0.55 * h.min(t)
        && (y + h * 0.5 - v - t * 0.5).abs() <= 0.42 * h.max(t)
        && gap * along <= 0.9 * h.max(t) * across
}

fn runs(boxes: &[Rect], size: Point) -> Vec<Run> {
    let mut rows: Vec<Run> = Vec::new();
    for (i, &r) in boxes.iter().enumerate() {
        if r.2 <= 0. || r.3 <= 0. {
            continue;
        }
        if let Some(row) = rows.last_mut() {
            let prev = boxes[row.last];
            let vertical = row.first == row.last
                && i == row.last + 1
                && prev.2 * size.0 < prev.3 * size.1 * 3.
                && !adjacent(prev, r, size, false)
                && adjacent(prev, r, size, true);
            if vertical || adjacent(prev, r, size, row.vertical) {
                row.vertical |= vertical;
                row.bounds = union(row.bounds, r);
                row.last = i;
                continue;
            }
        }
        rows.push(Run {
            first: i,
            last: i,
            bounds: r,
            vertical: false,
        });
    }
    rows
}

pub(crate) struct TextMap {
    size: Point,
    boxes: Vec<Rect>,
    rows: Vec<Run>,
    #[cfg(feature = "pro")]
    ocr: bool,
}

impl TextMap {
    pub(crate) fn new(boxes: Vec<Rect>, size: Point) -> Self {
        Self {
            rows: runs(&boxes, size),
            boxes,
            size,
            #[cfg(feature = "pro")]
            ocr: false,
        }
    }

    fn range_index(&self, hit: usize) -> usize {
        #[cfg(feature = "pro")]
        if self.ocr {
            return OCR_INDEX | hit;
        }
        hit
    }

    pub(crate) fn hit(&self, at: Point, anchor: bool) -> Option<usize> {
        let distance = |(x, y, w, h): Rect| {
            let dx = ((x - at.0).max(at.0 - x - w)).max(0.) * self.size.0;
            let dy = ((y - at.1).max(at.1 - y - h)).max(0.) * self.size.1;
            (dx, dy)
        };
        let mut best = f32::INFINITY;
        let mut nearest = None;
        for row in &self.rows {
            let (dx, dy) = distance(row.bounds);
            if anchor && (dx > 6. || dy > 6.) {
                continue;
            }
            let (along, across) = if row.vertical { (dy, dx) } else { (dx, dy) };
            // Once anchored, a pointer past the margin still belongs to this
            // line. Prefer its last character over a longer neighboring line.
            let along = if anchor {
                along
            } else {
                3. * along / (along + 6.)
            };
            let cost = across * across + along * along;
            if cost < best {
                nearest = Some(row);
                best = cost;
            }
        }
        let row = nearest?;
        let mut hit = None;
        best = f32::INFINITY;
        for (i, &r) in self
            .boxes
            .iter()
            .enumerate()
            .take(row.last + 1)
            .skip(row.first)
        {
            let (_, _, w, h) = r;
            if w <= 0. || h <= 0. {
                continue;
            }
            let (dx, dy) = distance(r);
            let along = if row.vertical { dy } else { dx };
            if along < best {
                best = along;
                hit = Some(i);
            }
        }
        hit
    }

    pub(crate) fn highlight(&self, start: usize, end: usize, out: &mut Vec<Rect>) {
        out.clear();
        let first = self.rows.partition_point(|row| row.last < start);
        for row in &self.rows[first..] {
            if row.first > end {
                break;
            }
            if start <= row.first && row.last <= end {
                out.push(row.bounds);
                continue;
            }
            let selected = &self.boxes[row.first.max(start)..=row.last.min(end)];
            if let Some(r) = selected
                .iter()
                .copied()
                .filter(|r| r.2 > 0. && r.3 > 0.)
                .reduce(union)
            {
                // Keep the same line height even as the endpoint passes a
                // punctuation mark, space or a differently sized font.
                let (x, _, w, _) = axes(r, row.vertical);
                let (_, y, _, h) = axes(row.bounds, row.vertical);
                out.push(axes((x, y, w, h), row.vertical));
            }
        }
    }
}

#[derive(Default)]
enum Geometry {
    #[default]
    Empty,
    Loading,
    Ready(TextMap),
    // Unusually dense page: at most one point query in flight. Keep the
    // latest pair and show intermediate replies from the same gesture.
    Large {
        sent: Option<(Point, Point)>,
        text: String,
    },
}

#[derive(Default)]
struct Edge {
    // A dense page queues a point query instead of retaining its character map.
    query: Option<Part>,
    index: Option<usize>,
    rects: Vec<Rect>,
}

impl Edge {
    fn update(
        &mut self,
        geometry: &Geometry,
        at: Point,
        first: bool,
        anchor: bool,
    ) -> Option<Part> {
        match geometry {
            Geometry::Ready(map) => {
                // A scan has no glyphs. A drag ending there still includes
                // text on preceding pages. It cannot start there.
                let hit = map
                    .hit(at, anchor)
                    .or_else(|| (!anchor && map.boxes.is_empty()).then_some(0));
                let index = hit.map(|i| map.range_index(i));
                if index != self.index {
                    self.index = index;
                    self.rects.clear();
                    if let Some(hit) = hit {
                        let (start, end) = if first { (hit, usize::MAX) } else { (0, hit) };
                        map.highlight(start, end, &mut self.rects);
                    }
                }
            }
            Geometry::Large { .. } => {
                let part = Part::Edge { at, first, anchor };
                if self.query != Some(part) {
                    self.query = Some(part);
                    self.index = None;
                    return Some(part);
                }
            }
            _ => {}
        }
        None
    }
}

struct Span {
    page: usize,
    geometry: Geometry,
    anchor: Edge,
    end: Edge,
    // Store only the visible middle pages, never the whole book.
    middle: HashMap<usize, Vec<Rect>>,
}

impl Span {
    fn new(page: usize) -> Self {
        Self {
            page,
            geometry: Geometry::Loading,
            anchor: Edge::default(),
            end: Edge::default(),
            middle: HashMap::new(),
        }
    }

    fn bounds(&self, page: usize) -> Option<(usize, usize, usize, usize)> {
        let a = (page, self.anchor.index?);
        let b = (self.page, self.end.index?);
        let (first, last) = if page < self.page { (a, b) } else { (b, a) };
        Some((first.0, first.1, last.0, last.1))
    }
}

#[derive(Default)]
pub(super) struct Selection {
    pub(super) token: u64,
    #[cfg(feature = "pro")]
    gesture: context::Gesture,
    // Keep pending requests across selection changes to discard stale replies.
    #[cfg(feature = "pro")]
    auto_reads: HashMap<u64, u64>,
    // A citation follows the selection's lifetime but must never be hit-tested
    // or copied as a user selection.
    #[cfg(feature = "pro")]
    pub(super) passage: Option<(usize, Vec<Rect>)>,
    pub(super) page: usize,
    pub(super) rects: Vec<Rect>,
    geometry: Geometry,
    points: Option<(Point, Point)>,
    range: Option<(usize, usize)>,
    when_ready: Option<SelectionAction>,
    span: Option<Span>,
    word: Option<String>,
    word_pending: bool,
    pub(super) scroll_timer: bool,
}

impl SelectionAction {
    // Word hits and large-page fallbacks already have text in the viewport.
    // Regular ranges are prepared once on the worker, including page breaks.
    fn local_payload(self, text: &str) -> Value {
        if matches!(self, Self::SmartCopy) {
            Value::String(crate::smart_copy::clean(text))
        } else {
            self.payload(text)
        }
    }

    // A late extraction may not overwrite edits in a newer search field.
    pub(super) fn payload(self, text: &str) -> Value {
        if let Self::Find(id) = self {
            if text.len() > 16 * 1024 || text.contains('\0') {
                return Value::Null;
            }
            return json!([id, text.split_whitespace().collect::<Vec<_>>().join(" ")]);
        }
        json!(text)
    }

    pub(super) fn event(self) -> &'static str {
        match self {
            Self::Copy | Self::SmartCopy => "copied",
            Self::Search => "searchSelection",
            Self::Find(_) => "findSelection",
        }
    }
}

impl Selection {
    #[cfg(feature = "pro")]
    pub(super) fn parallel_selection(
        &self,
        page: usize,
        dragging: bool,
    ) -> (&[Rect], Option<ParallelSource<'_>>) {
        if self.gesture == context::Gesture::Cancelled {
            return (&[], None);
        }
        let rects = self.highlights(page);
        let source = if dragging || rects.is_empty() {
            None
        } else {
            self.parallel_source(page)
        };
        (rects, source)
    }

    // The parallel pane only needs the exact range on its own page. A
    // cross-page drag can highlight its rows without reading the rest of it.
    #[cfg(feature = "pro")]
    fn parallel_source(&self, page: usize) -> Option<ParallelSource<'_>> {
        if page != self.page || self.span.is_some() || self.word_pending {
            return None;
        }
        if let Some(word) = self.word.as_deref() {
            return Some(ParallelSource::Cached(word));
        }
        self.points?;
        if let Geometry::Large { sent: None, text } = &self.geometry {
            return Some(ParallelSource::Cached(text));
        }
        self.range
            .map(|(start, end)| ParallelSource::Range(start, end))
    }

    pub(super) fn hit(&self, page: usize, at: Point) -> bool {
        self.highlights(page).iter().any(|&rect| contains(rect, at))
    }

    pub(super) fn highlights(&self, page: usize) -> &[Rect] {
        if let Some(span) = &self.span {
            if span.anchor.index.is_none() && span.anchor.query.is_none() {
                return &[];
            }
            if page == self.page {
                return &span.anchor.rects;
            }
            if page == span.page {
                return &span.end.rects;
            }
            if (self.page.min(span.page)..self.page.max(span.page)).contains(&page) {
                return span.middle.get(&page).map_or(&[], Vec::as_slice);
            }
        } else if self.page == page {
            return &self.rects;
        }
        &[]
    }

    pub(super) fn visible_middle(&mut self, tiles: &[Tile]) -> Vec<Request> {
        let Some(span) = &mut self.span else {
            return vec![];
        };
        let lo = self.page.min(span.page);
        let hi = self.page.max(span.page);
        span.middle
            .retain(|p, _| lo < *p && *p < hi && tiles.iter().any(|t| t.page == *p));
        let mut requests = Vec::new();
        for tile in tiles {
            let page = tile.page;
            if lo < page
                && page < hi
                && let std::collections::hash_map::Entry::Vacant(slot) = span.middle.entry(page)
            {
                slot.insert(Vec::new());
                requests.push(Request::Part {
                    token: self.token,
                    page,
                    part: Part::Full,
                });
            }
        }
        requests
    }

    pub(super) fn started(&self) -> bool {
        self.points.is_some()
    }

    fn clear(&mut self) {
        self.token += 1;
        #[cfg(feature = "pro")]
        {
            self.gesture = context::Gesture::default();
            self.passage = None;
        }
        self.points = None;
        self.rects.clear();
        self.range = None;
        self.when_ready = None;
        self.span = None;
        self.word = None;
        self.word_pending = false;
        if let Geometry::Large { sent, text } = &mut self.geometry {
            *sent = None;
            text.clear();
        }
    }

    fn prepare(&mut self, page: usize) -> Option<Request> {
        if self.page == page && !matches!(self.geometry, Geometry::Empty) {
            return None;
        }
        self.page = page;
        self.geometry = Geometry::Loading;
        Some(Request::SelectionBoxes { page })
    }

    #[cfg(feature = "pro")]
    pub(super) fn forget_idle_map(&mut self) {
        if !self.started()
            && !self.word_pending
            && self.word.is_none()
            && matches!(self.geometry, Geometry::Ready(_))
        {
            self.geometry = Geometry::Empty;
        }
    }

    #[cfg(feature = "pro")]
    fn invalidate_layer(&mut self, page: Option<usize>) -> bool {
        let page = page.unwrap_or(self.page);
        if page == self.page {
            // Also forget an empty map cached before recognition completed.
            self.geometry = Geometry::Empty;
            return true;
        }
        self.span.as_ref().is_some_and(|span| {
            (self.page.min(span.page)..=self.page.max(span.page)).contains(&page)
        })
    }

    fn update(&mut self) -> Option<Request> {
        let (from, to) = self.points?;
        match &mut self.geometry {
            Geometry::Ready(map) => {
                let hits = map
                    .hit(from, true)
                    .zip(map.hit(to, false))
                    .map(|(a, b)| (a.min(b), a.max(b)));
                let range = hits.map(|(a, b)| (map.range_index(a), map.range_index(b)));
                if range != self.range {
                    self.range = range;
                    if let Some((start, end)) = hits {
                        map.highlight(start, end, &mut self.rects);
                    } else {
                        self.rects.clear();
                    }
                }
            }
            Geometry::Large { sent, .. } if sent.is_none() => {
                *sent = self.points;
                return Some(Request::Select {
                    token: self.token,
                    page: self.page,
                    from,
                    to,
                });
            }
            _ => {}
        }
        None
    }
}

impl Reader {
    #[cfg(feature = "pro")]
    pub(super) fn ocr_layer_changed(&mut self, page: Option<usize>) {
        let s = &mut self.selection;
        if s.invalidate_layer(page)
            && (s.started()
                || s.word_pending
                || s.word.is_some()
                || matches!(self.drag, Drag::Select { .. }))
        {
            self.clear_selection();
        }
    }

    pub(super) fn clear_selection(&mut self) {
        #[cfg(feature = "pro")]
        self.clear_passage();
        if self.selection.started() || self.selection.word_pending {
            self.send(Request::CancelSelection);
        }
        self.selection.clear();
        if matches!(self.drag, Drag::Select { .. }) {
            self.drag = Drag::None;
        }
    }

    pub(super) fn prepare_selection(&mut self, page: usize) {
        if let Some(req) = self.selection.prepare(page) {
            self.send(req);
        }
    }

    pub(super) fn select_to(&mut self, from: Point, pos: Point) -> bool {
        let Some(l) = &self.layout else { return false };
        let at = (
            (pos.0 - self.rail()).clamp(0., l.view.0),
            pos.1.clamp(0., l.view.1),
        );
        let page = l.page_at(l.y + f64::from(at.1));
        let to = l.at(page, at);
        let old = self.selection.range;
        self.selection.points = Some((from, to));
        if page != self.selection.page {
            if self.selection.span.as_ref().is_none_or(|s| s.page != page) {
                self.selection.span = Some(Span::new(page));
                self.send(Request::EndBoxes(page));
            }
            self.update_span();
            return true;
        }
        let returned = self.selection.span.take().is_some();
        if let Some(req) = self.selection.update() {
            self.send(req);
        }
        returned || old != self.selection.range
    }

    fn update_span(&mut self) {
        let s = &mut self.selection;
        let Some(span) = &mut s.span else { return };
        let Some((from, to)) = s.points else { return };
        let forward = s.page < span.page;
        let requests = [
            (s.page, span.anchor.update(&s.geometry, from, forward, true)),
            (
                span.page,
                span.end.update(&span.geometry, to, !forward, false),
            ),
        ];
        let token = s.token;
        let action = if span.bounds(s.page).is_some() {
            s.when_ready.take()
        } else {
            None
        };
        for (page, part) in requests {
            if let Some(part) = part {
                self.send(Request::Part { token, page, part });
            }
        }
        if let Some(action) = action {
            self.selection_action(action);
        }
    }

    pub(super) fn end_boxes(
        &mut self,
        page: usize,
        boxes: Result<Option<Vec<Rect>>, PdfError>,
        #[cfg(feature = "pro")] ocr: bool,
    ) {
        let Some(span) = &mut self.selection.span else {
            return;
        };
        if page != span.page || !matches!(span.geometry, Geometry::Loading) {
            return;
        }
        let Some(l) = &self.layout else { return };
        span.geometry = geometry(
            boxes,
            l.document_size(page),
            #[cfg(feature = "pro")]
            ocr,
        );
        self.update_span();
    }

    pub(super) fn selected_part(
        &mut self,
        page: usize,
        part: Part,
        result: Result<(usize, Vec<Rect>), PdfError>,
    ) {
        let s = &mut self.selection;
        let Some(span) = &mut s.span else { return };
        let Some(l) = &self.layout else { return };
        let (index, boxes) = result.unwrap_or_default();
        let rects: Vec<_> = runs(&boxes, l.document_size(page))
            .into_iter()
            .map(|r| r.bounds)
            .collect();
        if part == Part::Full {
            if let Some(rows) = span.middle.get_mut(&page) {
                *rows = rects;
            }
            return;
        }
        let edge = if page == s.page {
            &mut span.anchor
        } else if page == span.page {
            &mut span.end
        } else {
            return;
        };
        if edge.query == Some(part) {
            edge.index = (!rects.is_empty()).then_some(index);
            edge.rects = rects;
            self.update_span();
        }
    }

    pub(super) fn select_text_at(&mut self, page: usize, at: Point, paragraph: bool) {
        let s = &mut self.selection;
        if page != s.page {
            s.geometry = Geometry::Empty;
        }
        s.page = page;
        s.word_pending = true;
        let token = s.token;
        self.send(Request::Word {
            token,
            page,
            at,
            paragraph,
        });
    }

    pub(super) fn word_reply(
        &mut self,
        page: usize,
        result: Result<(String, Vec<Rect>), PdfError>,
    ) {
        let s = &mut self.selection;
        if !s.word_pending || s.page != page {
            return;
        }
        let Some(l) = &self.layout else { return };
        s.word_pending = false;
        let (text, boxes) = result.unwrap_or_default();
        if !text.is_empty() {
            s.rects = runs(&boxes, l.document_size(page))
                .into_iter()
                .map(|r| r.bounds)
                .collect();
            s.word = Some(text);
        }
        if let Some(action) = s.when_ready.take() {
            self.selection_action(action);
        }
    }

    pub(super) fn selection_boxes(
        &mut self,
        page: usize,
        boxes: Result<Option<Vec<Rect>>, PdfError>,
        #[cfg(feature = "pro")] ocr: bool,
    ) {
        let s = &mut self.selection;
        if s.page != page || !matches!(s.geometry, Geometry::Loading) {
            return;
        }
        let Some(layout) = &self.layout else { return };
        s.geometry = geometry(
            boxes,
            layout.document_size(page),
            #[cfg(feature = "pro")]
            ocr,
        );
        if s.span.is_some() {
            return self.update_span();
        }
        if s.word_pending || s.word.is_some() {
            return;
        }
        if let Some(req) = s.update() {
            self.send(req);
        } else if let Some(action) = s.when_ready.take() {
            self.selection_action(action);
        }
    }

    pub(super) fn selection_reply(
        &mut self,
        token: u64,
        page: usize,
        result: Result<(String, Vec<Rect>), PdfError>,
    ) {
        let s = &mut self.selection;
        if s.token != token || s.page != page {
            return;
        }
        let Geometry::Large { sent, text } = &mut s.geometry else {
            return;
        };
        let Some(layout) = &self.layout else { return };
        let (content, boxes) = result.unwrap_or_default();
        *text = content;
        s.rects = runs(&boxes, layout.document_size(page))
            .into_iter()
            .map(|r| r.bounds)
            .collect();
        let sent = sent.take();
        if s.span.is_some() {
            return;
        }
        if sent != s.points {
            if let Some(req) = s.update() {
                self.send(req);
            }
        } else if let Some(action) = s.when_ready.take() {
            self.selection_action(action);
        }
    }

    pub(super) fn selection_action(&mut self, action: SelectionAction) {
        let s = &mut self.selection;
        if s.word_pending {
            s.when_ready = Some(action);
            return;
        }
        if let Some(text) = &s.word {
            self.cx.emit(action.event(), action.local_payload(text));
            return;
        }
        if let Some(span) = &s.span {
            let Some((page, start, last_page, end)) = span.bounds(s.page) else {
                s.when_ready = Some(action);
                return;
            };
            let token = s.token;
            self.send(Request::ReadRange(ReadRange {
                token,
                action,
                page,
                start,
                last_page,
                end,
            }));
            return;
        }
        if s.points.is_none() {
            return;
        }
        if let Some((start, end)) = s.range {
            let req = Request::ReadRange(ReadRange {
                token: s.token,
                action,
                page: s.page,
                last_page: s.page,
                start,
                end,
            });
            self.send(req);
        } else {
            match &s.geometry {
                Geometry::Loading | Geometry::Large { sent: Some(_), .. } => {
                    s.when_ready = Some(action)
                }
                Geometry::Large { text, .. } if !text.is_empty() => {
                    self.cx.emit(action.event(), action.local_payload(text))
                }
                _ => {}
            }
        }
    }
}

fn geometry(
    boxes: Result<Option<Vec<Rect>>, PdfError>,
    size: Point,
    #[cfg(feature = "pro")] ocr: bool,
) -> Geometry {
    match boxes {
        Ok(None) => Geometry::Large {
            sent: None,
            text: String::new(),
        },
        Ok(Some(boxes)) => {
            let map = TextMap::new(boxes, size);
            #[cfg(feature = "pro")]
            let map = TextMap { ocr, ..map };
            Geometry::Ready(map)
        }
        Err(_) => Geometry::Empty,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "pro")]
    #[test]
    fn new_layers_invalidate_empty_maps_and_only_affected_selections() {
        let mut s = Selection {
            page: 7,
            geometry: geometry(Ok(Some(vec![])), (600., 800.), false),
            ..Default::default()
        };
        assert!(!s.invalidate_layer(Some(8)));
        assert!(s.prepare(7).is_none());
        assert!(s.invalidate_layer(Some(7)));
        assert!(matches!(
            s.prepare(7),
            Some(Request::SelectionBoxes { page: 7 })
        ));
        s.span = Some(Span::new(3));
        assert!(!s.invalidate_layer(Some(2)));
        assert!(s.invalidate_layer(Some(3)));
        assert!(s.invalidate_layer(Some(5)));
        assert!(s.invalidate_layer(None));
        assert!(matches!(s.geometry, Geometry::Empty));
    }

    #[test]
    fn forward_and_reverse_spans_copy_in_document_order_and_skip_empty_scan_endpoints() {
        let mut span = Span::new(8);
        let letters = Geometry::Ready(TextMap::new(
            vec![
                (0.1, 0.1, 0.1, 0.05),
                (0.2, 0.1, 0.1, 0.05),
                (0.3, 0.1, 0.1, 0.05),
            ],
            (600., 800.),
        ));
        span.anchor.update(&letters, (0.25, 0.12), true, true);
        span.end.update(&letters, (0.15, 0.12), false, false);
        assert_eq!(span.bounds(5), Some((5, 1, 8, 0)));
        assert!(span.anchor.rects[0].2 > 0.19);
        assert!(span.end.rects[0].2 < 0.11);
        span.page = 3;
        assert_eq!(span.bounds(5), Some((3, 0, 5, 1)));
        let scan = Geometry::Ready(TextMap::new(vec![], (600., 800.)));
        let mut edge = Edge::default();
        edge.update(&scan, (0.5, 0.5), true, false);
        assert_eq!(edge.index, Some(0));
        assert!(edge.rects.is_empty());
        edge.update(&scan, (0.5, 0.5), true, true);
        assert_eq!(edge.index, None);
    }

    #[test]
    fn interior_highlights_are_deduplicated_and_evicted_offscreen() {
        let mut s = Selection {
            page: 1,
            span: Some(Span::new(900)),
            ..Default::default()
        };
        let tile = |page| Tile {
            rotation: 0,
            page,
            full: (10, 10),
            region: (0, 0, 10, 10),
            thumb: false,
        };
        let visible = [tile(1), tile(2), tile(2), tile(3)];
        assert_eq!(s.visible_middle(&visible).len(), 2);
        assert!(s.visible_middle(&visible).is_empty());
        assert_eq!(s.visible_middle(&[tile(899), tile(900)]).len(), 1);
        assert_eq!(s.span.unwrap().middle.len(), 1);
    }

    #[test]
    fn context_menu_hits_only_the_highlight_on_its_own_page() {
        let mut selection = Selection {
            page: 3,
            rects: vec![(0.1, 0.2, 0.45, 0.03), (0.1, 0.25, 0.15, 0.03)],
            ..Default::default()
        };
        assert!(selection.hit(3, (0.4, 0.22)));
        assert!(selection.hit(3, (0.2, 0.26)));
        assert!(!selection.hit(2, (0.4, 0.22)));
        assert!(!selection.hit(3, (0.2, 0.24)));
        assert!(!selection.hit(3, (0.4, 0.26)));
        selection.clear();
        assert!(!selection.hit(3, (0.4, 0.22)));
    }

    #[test]
    #[cfg(feature = "pro")]
    fn parallel_matching_never_expands_a_selection_or_consumes_a_pending_clipboard_action() {
        let mut s = Selection {
            page: 3,
            points: Some(((0.1, 0.1), (0.2, 0.1))),
            rects: vec![(0.1, 0.1, 0.1, 0.02)],
            range: Some((OCR_INDEX | 3, OCR_INDEX | 7)),
            when_ready: Some(SelectionAction::Copy),
            ..Default::default()
        };
        assert!(
            matches!(s.parallel_source(3), Some(ParallelSource::Range(a, b))
            if (a, b) == (OCR_INDEX | 3, OCR_INDEX | 7))
        );
        assert!(s.parallel_source(4).is_none());
        s.span = Some(Span::new(4));
        assert!(s.parallel_source(3).is_none());
        s.span = None;
        s.range = None;
        s.geometry = Geometry::Large {
            sent: s.points,
            text: "stale".to_string(),
        };
        assert!(s.parallel_source(3).is_none());
        s.geometry = Geometry::Large {
            sent: None,
            text: "selected".to_string(),
        };
        assert!(matches!(
            s.parallel_source(3),
            Some(ParallelSource::Cached("selected"))
        ));
        assert_eq!(s.when_ready, Some(SelectionAction::Copy));
        assert!(s.parallel_selection(3, true).1.is_none());
        s.track_release(&PointerKind::Cancel);
        let (rects, source) = s.parallel_selection(3, false);
        assert!(rects.is_empty() && source.is_none());
        assert!(!s.highlights(3).is_empty());
        s.clear();
        assert!(s.parallel_source(3).is_none());
        s.word = Some("word".into());
        assert!(matches!(
            s.parallel_source(3),
            Some(ParallelSource::Cached("word"))
        ));
    }

    #[test]
    #[cfg(feature = "pro")]
    fn citation_is_dismissed_like_a_selection_without_enabling_copy() {
        let mut selection = Selection {
            page: 3,
            passage: Some((3, vec![(0.1, 0.2, 0.45, 0.03)])),
            ..Default::default()
        };
        assert!(!selection.hit(3, (0.4, 0.22)));
        assert!(!selection.started());
        selection.clear();
        assert!(selection.passage.is_none());
    }

    #[test]
    fn smart_copy_only_changes_the_requested_clipboard_text() {
        let raw = "跨页的中\r\n文内容";
        assert_eq!(SelectionAction::SmartCopy.event(), "copied");
        assert_eq!(
            SelectionAction::SmartCopy.local_payload(raw),
            json!("跨页的中文内容")
        );
        assert_eq!(SelectionAction::Copy.local_payload(raw), json!(raw));
        assert_eq!(SelectionAction::Search.local_payload(raw), json!(raw));
        assert_eq!(
            SelectionAction::Find(9).local_payload(raw),
            json!([9, "跨页的中 文内容"])
        );
    }

    #[test]
    fn clearing_a_selection_cancels_pending_search_and_invalidates_its_reply() {
        let mut selection = Selection {
            when_ready: Some(SelectionAction::Search),
            ..Default::default()
        };
        assert_eq!(SelectionAction::Search.event(), "searchSelection");
        assert_eq!(SelectionAction::Copy.event(), "copied");
        let token = selection.token;
        selection.clear();
        assert!(selection.when_ready.is_none());
        assert_ne!(selection.token, token);
    }

    #[test]
    fn one_line_height_even_for_spaces_and_mixed_fonts() {
        let boxes = vec![
            (0.1, 0.1, 0.04, 0.1),
            (0.14, 0.1, 0.03, 0.1),
            (0.175, 0.087, 0.1, 0.1),
            (0.288, 0.12, 0.05, 0.073),
            Rect::default(),
            Rect::default(),
            (0.1, 0.24, 0.1, 0.1),
            (0.7, 0.24, 0.1, 0.1),
        ];
        let map = TextMap::new(boxes, (100., 100.));
        let mut rects = Vec::new();
        for end in 0..4 {
            map.highlight(0, end, &mut rects);
            assert_eq!(rects.len(), 1);
            let (x, y, w, h) = rects[0];
            assert_eq!((x, y), (0.1, 0.087));
            assert!((y + h - 0.2).abs() < 1e-5);
            let last = map.boxes[end];
            assert!((x + w - last.0 - last.2).abs() < 1e-5);
        }
        assert_eq!(map.hit((0.95, 0.14), false), Some(3));
        assert_eq!(map.hit((0.95, 0.14), true), None);
        map.highlight(2, 7, &mut rects);
        assert_eq!(
            rects.len(),
            3,
            "keep new lines and separate columns distinct"
        );
    }

    #[test]
    fn rapid_moves_use_the_latest_endpoint_without_worker_round_trips() {
        let mut s = Selection::default();
        assert!(matches!(
            s.prepare(2),
            Some(Request::SelectionBoxes { page: 2 })
        ));
        for n in 0..200 {
            s.points = Some(((0.119, 0.1), (n as f32 * 0.001, 0.1)));
            assert!(s.update().is_none());
        }
        s.geometry = Geometry::Ready(TextMap::new(
            (0..10)
                .map(|i| (0.1 + i as f32 * 0.01, 0.09, 0.01, 0.02))
                .collect(),
            (600., 800.),
        ));
        assert!(s.update().is_none());
        assert_eq!(s.range, Some((1, 9)));
        for i in (0..10).rev() {
            s.points = Some(((0.195, 0.1), (0.105 + i as f32 * 0.01, 0.1)));
            assert!(s.update().is_none());
            assert_eq!(s.range, Some((i, 9)));
            assert_eq!(s.rects.len(), 1);
        }
        s.clear();
        assert!(s.rects.is_empty());
        assert!(s.prepare(2).is_none());
        assert!(s.prepare(3).is_some());
    }

    #[test]
    fn mixed_text_on_a_rotated_page_joins_along_the_reading_axis() {
        let map = TextMap::new(
            vec![(0.1, 0.2, 0.02, 0.01), (0.102, 0.211, 0.02, 0.01)],
            (800., 600.),
        );
        let mut out = Vec::new();
        map.highlight(0, 1, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(map.hit((0.11, 0.4), false), Some(1));
    }

    #[test]
    #[ignore = "Optional local WinpowerG2 manual, page 7"]
    fn winpower_mixed_line_regression() {
        let Some(path) = std::env::var_os("LEAF_TEST_WINPOWER") else {
            return;
        };
        let _exclusive = crate::pdfium::ENGINE_TEST.lock().unwrap();
        let engine = crate::pdfium::Engine::new().unwrap();
        let doc = engine.open(Path::new(&path), None).unwrap();
        let from = (0.15638, 0.23836);
        let to = (0.69185, 0.23795);
        let size = doc.size(6).unwrap();
        let before = Instant::now();
        let (old_text, old_rects) = doc.select(6, from, to).unwrap();
        let old_time = before.elapsed();
        let start = Instant::now();
        let boxes = doc.selection_boxes(6).unwrap().unwrap();
        let map = TextMap::new(boxes, size);
        let cold = start.elapsed();
        let mut s = Selection {
            geometry: Geometry::Ready(map),
            ..Default::default()
        };
        for pt in [(from, to), (to, from), (from, (0.84, 0.23795))] {
            s.points = Some(pt);
            assert!(s.update().is_none());
            eprintln!("selection {:?}: {:?}", s.range, s.rects);
            assert_eq!(s.range, Some((70, 128)));
            assert_eq!(s.rects.len(), 1);
            let (x, y, w, h) = s.rects[0];
            assert!((x - 0.15067).abs() < 0.002 && (x + w - 0.70033).abs() < 0.002);
            assert!((y - 0.23213).abs() < 0.002 && (y + h - 0.24555).abs() < 0.002);
        }
        let text = doc.copy_range(6, 70, 128).unwrap();
        assert_eq!(text, old_text);
        assert_eq!(
            text,
            "RedHat, Ubuntu, Cent OS, Open SUSE, Fedora, 银河麒麟，统信等Linux系统"
        );
        let now = Instant::now();
        for i in 0..10_000 {
            s.points = Some((
                from,
                (from.0 + (to.0 - from.0) * (i % 100) as f32 / 99., to.1),
            ));
            assert!(s.update().is_none());
            std::hint::black_box(&s.rects);
        }
        eprintln!(
            "old: {} rectangles, {:?} once, prepare {:?}, local hit+highlight average {:?}",
            old_rects.len(),
            old_time,
            cold,
            now.elapsed() / 10_000
        );
    }
}
