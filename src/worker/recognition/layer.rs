//! A temporary page layer uses the same unrotated coordinates and hit testing
//! as native text. The worker checks copy permissions before exposing a layer.
use crate::{
    ocr::Line,
    pdfium::{MAX_COPY_CHARS, MAX_RECTS, MAX_SELECTION_BOXES, paragraph_from_boxes},
    protocol::{Part, PdfError, Point, Rect},
    viewport::{OCR_INDEX, TextMap, words::word_range},
};

pub(in crate::worker) fn is_ocr(index: usize) -> bool {
    index & OCR_INDEX != 0
}

// The word and paragraph helpers both take UTF-16 offsets. Keep an entry
// for each unit, including both halves of a supplementary character and the
// zero-area CRLF between lines. No breaks are added at the page boundaries.
fn length(lines: &[Line]) -> Result<usize, PdfError> {
    let count = lines
        .iter()
        .map(|line| line.text.encode_utf16().count() + 2)
        .sum::<usize>()
        .saturating_sub(2);
    if count > MAX_COPY_CHARS {
        return Err("pdf.selection_limit".into());
    }
    Ok(count)
}

fn text(lines: &[Line]) -> String {
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            out.push_str("\r\n");
        }
        out.push_str(&line.text);
    }
    out
}

fn boxes(lines: &[Line], count: usize) -> Vec<Rect> {
    let mut out = Vec::with_capacity(count);
    for (row, line) in lines.iter().enumerate() {
        if row > 0 {
            out.extend([Rect::default(); 2]);
        }
        let (x, y, w, h) = line.rect;
        let aligned = line.text.chars().count() == line.chars.len();
        // Match OCR Find's proportional fallback when a model did not
        // supply one usable character box per scalar.
        let advance = |c: char| if c >= '\u{2e80}' { 2. } else { 1. };
        let width = line.text.chars().map(advance).sum::<f32>();
        let mut left = 0.;
        for (i, c) in line.text.chars().enumerate() {
            let step = advance(c);
            let rect = line.chars.get(i).copied().filter(|&(u, v, a, b)| {
                aligned && a > 0. && b > 0. && (u + a).is_finite() && (v + b).is_finite()
            });
            out.extend(std::iter::repeat_n(
                rect.unwrap_or((x + left / width * w, y, step / width * w, h)),
                c.len_utf16(),
            ));
            left += step;
        }
    }
    out
}

pub(in crate::worker) fn selection_boxes(lines: &[Line]) -> Result<Option<Vec<Rect>>, PdfError> {
    let n = length(lines)?;
    Ok((n <= MAX_SELECTION_BOXES).then(|| boxes(lines, n)))
}

// An intermediate page in a multi-page selection starts at 0 and/or runs
// through EOF. Any explicit endpoint must come from this kind of layer.
pub(in crate::worker) fn copy_page_range(
    lines: &[Line],
    start: usize,
    end: Option<usize>,
) -> Result<String, PdfError> {
    if (start != 0 && !is_ocr(start)) || end.is_some_and(|i| !is_ocr(i)) {
        return Err("pdf.selection".into());
    }
    let count = length(lines)?;
    let text = text(lines);
    if start == 0 && end.is_none() {
        return Ok(text);
    }
    let start = start & !OCR_INDEX;
    let end = end.map_or(count.saturating_sub(1), |i| i & !OCR_INDEX);
    if start > end || end >= count {
        return Err("pdf.selection".into());
    }
    let units: Vec<_> = text.encode_utf16().collect();
    // Both halves map to the same cell, so a drag can end on its first unit.
    let end = end + usize::from((0xd800..=0xdbff).contains(&units[end]));
    String::from_utf16(&units[start..=end]).map_err(|_| "pdf.selection".into())
}

fn highlight(map: &TextMap, start: usize, end: usize) -> Vec<Rect> {
    let mut rects = Vec::new();
    map.highlight(start, end, &mut rects);
    rects.truncate(MAX_RECTS);
    rects
}

pub(in crate::worker) fn text_at(
    lines: &[Line],
    size: Point,
    at: Point,
    paragraph: bool,
) -> Result<(String, Vec<Rect>), PdfError> {
    let bounds = boxes(lines, length(lines)?);
    // Unlike drag endpoints, double clicks in the margin have no nearest hit.
    let Some(hit) = bounds.iter().position(|&(x, y, w, h)| {
        w > 0. && h > 0. && (x..=x + w).contains(&at.0) && (y..=y + h).contains(&at.1)
    }) else {
        return Ok(Default::default());
    };
    let text = text(lines);
    let range = if paragraph {
        paragraph_from_boxes(&text, hit, &bounds, size)
    } else {
        word_range(&text, hit)
    };
    let Some(range) = range else {
        return Ok(Default::default());
    };
    let rects = highlight(&TextMap::new(bounds, size), range.start, range.end - 1);
    let units: Vec<_> = text.encode_utf16().collect();
    let selected = String::from_utf16(&units[range]).map_err(|_| PdfError::new("pdf.selection"))?;
    Ok((selected, rects))
}

// Dense pages exceed the viewport's map budget. Resolve those gestures
// here, using the very same row grouping and margin tolerance as local drags.
pub(in crate::worker) fn select(
    lines: &[Line],
    size: Point,
    from: Point,
    to: Point,
) -> Result<(String, Vec<Rect>), PdfError> {
    let map = TextMap::new(boxes(lines, length(lines)?), size);
    let Some((a, b)) = map.hit(from, true).zip(map.hit(to, false)) else {
        return Ok(Default::default());
    };
    let (start, end) = (a.min(b), a.max(b));
    let content = copy_page_range(lines, OCR_INDEX | start, Some(OCR_INDEX | end))?;
    Ok((content, highlight(&map, start, end)))
}

pub(in crate::worker) fn highlight_part(
    lines: &[Line],
    size: Point,
    part: Part,
) -> Result<(usize, Vec<Rect>), PdfError> {
    let map = TextMap::new(boxes(lines, length(lines)?), size);
    let (hit, start, end) = match part {
        Part::Full => (0, 0, usize::MAX),
        Part::Edge { at, first, anchor } => {
            let i = map.hit(at, anchor).ok_or("pdf.selection")?;
            if first { (i, i, usize::MAX) } else { (i, 0, i) }
        }
    };
    Ok((OCR_INDEX | hit, highlight(&map, start, end)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Point = (600., 800.);

    fn row(value: &str, y: f32) -> Line {
        let chars: Vec<_> = value
            .chars()
            .enumerate()
            .map(|(i, _)| (0.1 + i as f32 * 0.04, y, 0.04, 0.03))
            .collect();
        Line {
            text: value.into(),
            rect: (0.1, y, chars.len() as f32 * 0.04, 0.03),
            chars,
        }
    }

    #[test]
    fn forward_reverse_and_cross_page_drags_share_inclusive_offsets() {
        let lines = [row("AB📕", 0.1), row("CD", 0.15)];
        let boxes = selection_boxes(&lines).unwrap().unwrap();
        assert_eq!(boxes.len(), 8);
        assert_eq!(&boxes[4..6], &[Rect::default(); 2]);
        let a = (0.16, 0.11);
        let b = (0.16, 0.16);
        let (selected, rects) = select(&lines, SIZE, a, b).unwrap();
        assert_eq!(selected, "B📕\r\nCD");
        assert_eq!(rects.len(), 2);
        assert!((rects[0].0 - 0.14).abs() < 1e-6 && (rects[0].2 - 0.08).abs() < 1e-6);
        assert_eq!(select(&lines, SIZE, b, a).unwrap(), (selected, rects));
        assert_eq!(select(&lines, SIZE, a, (0.2, 0.11)).unwrap().0, "B📕");
        let edge = |first| Part::Edge {
            at: a,
            first,
            anchor: true,
        };
        let (start, rows) = highlight_part(&lines, SIZE, edge(true)).unwrap();
        assert!(is_ocr(start));
        assert_eq!(rows.len(), 2);
        assert_eq!(copy_page_range(&lines, start, None).unwrap(), "B📕\r\nCD");
        let (end, rows) = highlight_part(&lines, SIZE, edge(false)).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(copy_page_range(&lines, 0, Some(end)).unwrap(), "AB");
        assert_eq!(highlight_part(&lines, SIZE, Part::Full).unwrap().1.len(), 2);
        assert_eq!(copy_page_range(&lines, 0, None).unwrap(), "AB📕\r\nCD");
    }

    #[test]
    fn double_clicks_and_paragraphs_use_the_native_word_and_wrap_rules() {
        let lines = [
            row("📕PDF test", 0.1),
            row("more text", 0.14),
            row("• next", 0.18),
        ];
        let (word, rects) = text_at(&lines, SIZE, (0.16, 0.11), false).unwrap();
        assert_eq!(word, "PDF");
        assert_eq!(rects.len(), 1);
        assert!((rects[0].0 - 0.14).abs() < 1e-6 && (rects[0].2 - 0.12).abs() < 1e-6);
        let (paragraph, rects) = text_at(&lines, SIZE, (0.12, 0.15), true).unwrap();
        assert_eq!(paragraph, "📕PDF test\r\nmore text");
        assert_eq!(rects.len(), 2);
        for at in [(0.28, 0.11), (0.096, 0.11), (0.12, 0.135)] {
            assert_eq!(
                text_at(&lines, SIZE, at, false).unwrap(),
                Default::default()
            );
        }
    }

    #[test]
    fn incomplete_model_geometry_falls_back_within_the_line() {
        let lines = [Line {
            text: "A中B".into(),
            rect: (0.1, 0.3, 0.4, 0.05),
            chars: vec![(0.7, 0.3, 0.1, 0.05)],
        }];
        let (text, rects) = select(&lines, SIZE, (0.22, 0.32), (0.39, 0.32)).unwrap();
        assert_eq!(text, "中");
        assert_eq!(rects.len(), 1);
        let (x, y, w, h) = rects[0];
        assert!((x - 0.2).abs() < 1e-6 && (y - 0.3).abs() < 1e-6);
        assert!((w - 0.2).abs() < 1e-6 && (h - 0.05).abs() < 1e-6);
    }

    #[test]
    fn zoom_and_quarter_turns_keep_measured_character_bounds() {
        use crate::layout::{Layout, Scale};
        let lines = [Line {
            text: "iW".into(),
            rect: (0.1, 0.3, 0.1, 0.05),
            chars: vec![(0.1, 0.3, 0.01, 0.05), (0.11, 0.3, 0.09, 0.05)],
        }];
        let cell = lines[0].chars[1];
        for turn in 0..4 {
            let mut layout = Layout::oriented(1, SIZE, turn);
            layout.resize((900., 700.));
            for scale in [0.5, 3.5] {
                layout.zoom(Scale::Custom(scale), (450., 350.));
                let (x, y, w, h) = layout.rect(0);
                let (u, v, a, b) = layout.display_rect(cell);
                let at = layout.at(0, (x + w * (u + a * 0.5), y + h * (v + b * 0.5)));
                let (text, rects) = select(&lines, layout.document_size(0), at, at).unwrap();
                assert_eq!(text, "W");
                assert_eq!(rects.len(), 1);
                assert!((rects[0].0 - cell.0).abs() < 1e-6 && (rects[0].2 - cell.2).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn native_stale_and_reversed_indices_cannot_read_an_unrelated_layer() {
        let lines = [row("AB", 0.1)];
        for (start, end) in [
            (1, None),
            (OCR_INDEX, Some(0)),
            (OCR_INDEX | 1, Some(OCR_INDEX)),
            (OCR_INDEX, Some(OCR_INDEX | 2)),
            (usize::MAX, None),
        ] {
            assert_eq!(
                copy_page_range(&lines, start, end).unwrap_err().key(),
                "pdf.selection"
            );
        }
    }

    #[test]
    fn large_scans_use_worker_selection_without_sending_the_whole_map() {
        let lines = [Line {
            text: "a".repeat(MAX_SELECTION_BOXES + 1),
            rect: (0., 0.1, 1., 0.05),
            chars: vec![],
        }];
        assert!(selection_boxes(&lines).unwrap().is_none());
        let (text, rects) = select(&lines, SIZE, (0., 0.12), (1., 0.12)).unwrap();
        assert_eq!(text, lines[0].text);
        assert_eq!(rects.len(), 1);
    }
}
