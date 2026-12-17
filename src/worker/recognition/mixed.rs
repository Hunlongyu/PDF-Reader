//! Preserve selectable PDF text. The OCR panel always gets the actual scan,
//! while Find and the index only receive rows missing from the native layer.
use super::*;
use crate::protocol::Rect;

#[derive(Default)]
pub(in crate::worker) struct Scan {
    pub(in crate::worker) raw: Vec<Line>,
    // Native rows could not be mapped reliably. The caller can return
    // original PDF text and report the missing image layer separately.
    pub(in crate::worker) unmerged: bool,
    mixed: Option<Mixed>,
}

#[derive(Default)]
struct Mixed {
    extra: Vec<Line>,
    layer: Vec<Line>,
}

fn overlap((x, y, w, h): Rect, (u, v, a, b): Rect) -> bool {
    let across = (x + w).min(u + a) - x.max(u);
    let down = (y + h).min(v + b) - y.max(v);
    across >= 0.6 * w
        && down >= 0.55 * h.min(b)
        && (y + h * 0.5 - v - b * 0.5).abs() < 0.65 * h.max(b)
}

impl Scan {
    pub(super) fn new(raw: Vec<Line>, doc: &Document<'_>, page: usize) -> Self {
        let rows = doc.native_lines(page);
        let unmerged = rows.is_err();
        let mixed = match rows {
            Ok(rows) if rows.is_empty() => None,
            Ok(rows) if doc.has_scan(page) => Some(Mixed::new(&raw, rows)),
            // Keep native selection on text-only or over-budget pages.
            _ => Some(Mixed::default()),
        };
        Self {
            raw,
            mixed,
            unmerged,
        }
    }

    pub(in crate::worker) fn extra(&self) -> &[Line] {
        self.mixed.as_ref().map_or(&self.raw, |m| &m.extra)
    }

    pub(in crate::worker) fn layer(&self) -> Option<&[Line]> {
        let lines = self.mixed.as_ref().map_or(&self.raw, |m| &m.layer);
        (!lines.is_empty()).then_some(lines.as_slice())
    }

    pub(super) fn cost(&self) -> usize {
        let cost = |lines: &Vec<Line>| {
            lines.capacity() * size_of::<Line>()
                + lines
                    .iter()
                    .map(|line| line.text.capacity() + line.chars.capacity() * size_of::<Rect>())
                    .sum::<usize>()
        };
        256 + cost(&self.raw)
            + self
                .mixed
                .as_ref()
                .map_or(0, |m| cost(&m.extra) + cost(&m.layer))
    }
}

impl Mixed {
    fn new(raw: &[Line], mut native: Vec<Line>) -> Self {
        // Sort native rows into horizontal bands to bound the cost of
        // comparing a dense scan to an existing hidden text layer.
        let mut bands = vec![Vec::new(); 128];
        let band = |v: f32| ((v * 128.) as usize).min(127);
        for row in &native {
            let (_, y, _, h) = row.rect;
            for entries in &mut bands[band(y)..=band(y + h)] {
                entries.push(row.rect);
            }
        }
        let mut extra = Vec::new();
        for row in raw {
            let (_, y, _, h) = row.rect;
            if !bands[band(y)..=band(y + h)]
                .iter()
                .flatten()
                .any(|&r| overlap(row.rect, r))
            {
                extra.push(row.clone());
            }
        }
        if extra.is_empty() {
            return Self::default();
        }
        native.extend_from_slice(&extra);
        native.sort_by(|a, b| {
            a.rect
                .1
                .total_cmp(&b.rect.1)
                .then_with(|| a.rect.0.total_cmp(&b.rect.0))
        });
        Self {
            extra,
            layer: native,
        }
    }
}

// One page has a single set of hits. A negative start is an OCR byte offset
// while a nonnegative start denotes a PDFium character, even within one batch.
pub(in crate::worker) fn combine(mut native: PageMatches, ocr: PageMatches) -> PageMatches {
    native.has_text |= ocr.has_text;
    if native.groups.is_empty() {
        return PageMatches {
            has_text: native.has_text,
            ..ocr
        };
    }
    if ocr.groups.is_empty() {
        return native;
    }
    let mut hits = Vec::new();
    for source in [&native, &ocr] {
        let mut offset = 0;
        for &(key, end) in &source.groups {
            hits.push((key, &source.rects[offset..end]));
            offset = end;
        }
    }
    hits.sort_by(|(_, a), (_, b)| {
        a[0].1
            .total_cmp(&b[0].1)
            .then_with(|| a[0].0.total_cmp(&b[0].0))
    });
    let mut result = PageMatches {
        has_text: native.has_text,
        ..Default::default()
    };
    for (key, rects) in hits {
        if result.rects.len() + rects.len() > crate::pdfium::MAX_RECTS {
            break;
        }
        result.rects.extend_from_slice(rects);
        result.groups.push((key, result.rects.len()));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, y: f32) -> Line {
        Line {
            text: text.to_owned(),
            rect: (0.12, y, 0.4, 0.03),
            chars: Vec::new(),
        }
    }

    #[test]
    fn prefer_native_folio_without_dropping_repeated_text_elsewhere() {
        let raw = [line("15", 0.8), line("15", 0.1), line("正文", 0.3)];
        let m = Mixed::new(&raw, vec![line("16", 0.802)]);
        assert_eq!(m.extra.len(), 2);
        assert_eq!(
            m.layer.iter().map(|l| &*l.text).collect::<Vec<_>>(),
            ["15", "正文", "16"]
        );
    }

    #[test]
    fn a_small_native_label_cannot_hide_a_much_wider_scan_row() {
        let raw = [line("1 扫描正文", 0.1)];
        let mut native = line("1", 0.1);
        native.rect.2 = 0.01;
        let m = Mixed::new(&raw, vec![native]);
        assert_eq!(m.extra.len(), 1);
        assert!(m.extra[0].text.contains("扫描正文"));
    }

    #[test]
    fn mixed_hits_keep_source_offsets_and_multiline_groups_together() {
        let native = PageMatches {
            has_text: true,
            rects: vec![(0., 0.7, 0.2, 0.1)],
            groups: vec![(3, 1)],
        };
        let image = PageMatches {
            has_text: true,
            rects: vec![(0., 0.1, 0.2, 0.1), (0., 0.3, 0.2, 0.1)],
            groups: vec![(-1, 2)],
        };
        let hits = combine(native, image);
        assert_eq!(hits.groups, [(-1, 2), (3, 3)]);
        assert_eq!(hits.rects[2].1, 0.7);
    }
}
