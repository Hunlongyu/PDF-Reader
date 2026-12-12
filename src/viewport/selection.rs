//! The worker returns geometry once per page. Pointer moves never need PDFium
//! for ordinary text pages, even when the render worker is busy.
use super::*;
use crate::protocol::PdfError;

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

struct TextMap {
    size: Point,
    boxes: Vec<Rect>,
    rows: Vec<Run>,
}

impl TextMap {
    fn new(boxes: Vec<Rect>, size: Point) -> Self {
        Self {
            rows: runs(&boxes, size),
            boxes,
            size,
        }
    }

    fn hit(&self, at: Point, anchor: bool) -> Option<usize> {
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

    fn highlight(&self, start: usize, end: usize, out: &mut Vec<Rect>) {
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
pub(super) struct Selection {
    pub(super) token: u64,
    pub(super) page: usize,
    pub(super) rects: Vec<Rect>,
    geometry: Geometry,
    points: Option<(Point, Point)>,
    range: Option<(usize, usize)>,
    when_ready: Option<SelectionAction>,
}

impl SelectionAction {
    pub(super) fn event(self) -> &'static str {
        match self {
            Self::Copy => "copied",
            Self::Search => "searchSelection",
        }
    }
}

impl Selection {
    pub(super) fn hit(&self, page: usize, at: Point) -> bool {
        self.page == page && self.rects.iter().any(|&rect| contains(rect, at))
    }

    pub(super) fn started(&self) -> bool {
        self.points.is_some()
    }

    fn clear(&mut self) {
        self.token += 1;
        self.points = None;
        self.rects.clear();
        self.range = None;
        self.when_ready = None;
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

    fn update(&mut self) -> Option<Request> {
        let (from, to) = self.points?;
        match &mut self.geometry {
            Geometry::Ready(map) => {
                let range = map
                    .hit(from, true)
                    .zip(map.hit(to, false))
                    .map(|(a, b)| (a.min(b), a.max(b)));
                if range != self.range {
                    self.range = range;
                    if let Some((start, end)) = range {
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
    pub(super) fn clear_selection(&mut self) {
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

    pub(super) fn select_to(&mut self, from: Point, to: Point) -> bool {
        let old = self.selection.range;
        self.selection.points = Some((from, to));
        if let Some(req) = self.selection.update() {
            self.send(req);
        }
        old != self.selection.range
    }

    pub(super) fn selection_boxes(
        &mut self,
        page: usize,
        boxes: Result<Option<Vec<Rect>>, PdfError>,
    ) {
        let s = &mut self.selection;
        if s.page != page || !matches!(s.geometry, Geometry::Loading) {
            return;
        }
        let Some(layout) = &self.layout else { return };
        s.geometry = match boxes {
            Ok(None) => Geometry::Large {
                sent: None,
                text: String::new(),
            },
            Ok(Some(boxes)) => Geometry::Ready(TextMap::new(boxes, layout.pages[page])),
            Err(_) => Geometry::Empty,
        };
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
        s.rects = runs(&boxes, layout.pages[page])
            .into_iter()
            .map(|r| r.bounds)
            .collect();
        if sent.take() != s.points {
            if let Some(req) = s.update() {
                self.send(req);
            }
        } else if let Some(action) = s.when_ready.take() {
            self.selection_action(action);
        }
    }

    pub(super) fn selection_action(&mut self, action: SelectionAction) {
        let s = &mut self.selection;
        if s.points.is_none() {
            return;
        }
        if let Some((start, end)) = s.range {
            let req = Request::ReadRange(ReadRange {
                token: s.token,
                action,
                page: s.page,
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
                    self.cx.emit(action.event(), json!(text))
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
