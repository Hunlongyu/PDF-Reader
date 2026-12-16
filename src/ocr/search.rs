//! Search the local OCR result using the reader's existing hit and preview protocol.
use super::Line;
use crate::protocol::{FindOptions, PageMatches, Preview, Rect};
use unicode_segmentation::UnicodeSegmentation;

// Match the limits for PDFium queries and per-page geometry.
const MAX_RECTS: usize = 8192;
const MAX_QUERY: usize = 16 * 1024;
const MAX_PAGE: usize = 256 * 1024;

pub(super) fn han(c: char) -> bool {
    matches!(c as u32, 0x3400..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x3347f)
}

// Some recognizers insert a space between every pair of Chinese characters.
// Keep word breaks in Latin text, including when a phrase wraps to the next row.
fn compact(text: &str) -> String {
    let mut out = String::new();
    let mut gap = false;
    for c in text.chars() {
        if c.is_whitespace() {
            gap = !out.is_empty();
            continue;
        }
        if gap && !(han(c) && out.ends_with(han)) {
            out.push(' ');
        }
        gap = false;
        out.push(c);
    }
    out
}

// Keep the offsets of visible characters in both the folded search string and
// the original excerpt. Unicode lowercasing can change the UTF-8 byte length.
struct Glyph {
    folded: usize,
    source: i32,
    row: usize,
    rect: Option<Rect>,
    left: f32,
    right: f32,
}

// Fallback for a line without a reliable set of character boxes.
fn advance(c: char) -> f32 {
    if c >= '\u{2e80}' { 2. } else { 1. }
}

fn exact_span(glyphs: &[Glyph]) -> Option<Rect> {
    let mut bounds = glyphs[0].rect?;
    for glyph in &glyphs[1..] {
        let (x, y, w, h) = bounds;
        let (u, v, a, b) = glyph.rect?;
        let left = x.min(u);
        let top = y.min(v);
        bounds = (
            left,
            top,
            (x + w).max(u + a) - left,
            (y + h).max(v + b) - top,
        );
    }
    Some(bounds)
}

fn span((x, y, w, h): Rect, glyphs: &[Glyph]) -> Rect {
    if let Some(bounds) = exact_span(glyphs) {
        return bounds;
    }
    let from = glyphs[0].left;
    let to = glyphs[glyphs.len() - 1].right;
    (x + from * w, y, (to - from) * w, h)
}

// Both Find and previews must count exactly the same normalized bytes.
fn rows(lines: &[Line]) -> impl Iterator<Item = String> {
    lines.iter().scan(MAX_PAGE, |budget, line| {
        *budget = budget.checked_sub(line.text.len() + 1)?;
        Some(compact(&line.text))
    })
}

pub(crate) fn find(lines: &[Line], query: &str, options: FindOptions) -> PageMatches {
    let mut result = PageMatches::default();
    if query.is_empty() || query.len() > MAX_QUERY || query.contains('\0') {
        return result;
    }
    let mut needle = compact(query);
    if needle.is_empty() {
        return result;
    }
    if !options.match_case {
        needle = needle.chars().flat_map(char::to_lowercase).collect();
    }
    let mut text = String::new();
    let mut glyphs = Vec::new();
    let mut base = 0;
    for (row, value) in rows(lines).enumerate() {
        let line = &lines[row];
        if !value.is_empty() && !text.is_empty() && !(text.ends_with(han) && value.starts_with(han))
        {
            text.push(' ');
        }
        let width = value.chars().map(advance).sum::<f32>();
        let mut x = 0.;
        // Whitespace may collapse or disappear, but visible scalars retain
        // their order. Match boxes before folding any case-expanding letters.
        let aligned = !line.chars.is_empty() && line.chars.len() == line.text.chars().count();
        let mut boxes = line
            .text
            .chars()
            .zip(&line.chars)
            .filter_map(|(c, &rect)| (!c.is_whitespace()).then_some(rect));
        for (i, c) in value.char_indices() {
            if !c.is_whitespace() {
                let rect = boxes.next().filter(|&(x, y, w, h)| {
                    aligned && w > 0. && h > 0. && (x + w).is_finite() && (y + h).is_finite()
                });
                glyphs.push(Glyph {
                    folded: text.len(),
                    source: (base + i) as i32,
                    row,
                    rect,
                    left: x / width,
                    right: (x + advance(c)) / width,
                });
            }
            x += advance(c);
            if options.match_case {
                text.push(c);
            } else {
                text.extend(c.to_lowercase());
            }
        }
        // Preview keys count UTF-8 bytes with one newline per normalized row.
        base += value.len() + 1;
    }
    result.has_text = !text.is_empty();
    let words = options.whole_word.then(|| {
        text.split_word_bound_indices()
            .map(|(i, _)| i)
            .chain([text.len()])
            .collect::<Vec<_>>()
    });
    for (start, _) in text.match_indices(&needle) {
        let end = start + needle.len();
        if words.as_ref().is_some_and(|bounds| {
            bounds.binary_search(&start).is_err() || bounds.binary_search(&end).is_err()
        }) {
            continue;
        }
        let first = glyphs.partition_point(|g| g.folded < start);
        let last = glyphs.partition_point(|g| g.folded < end);
        let Some(hit) = glyphs[first..last].first() else {
            continue;
        };
        let before = result.rects.len();
        for run in glyphs[first..last].chunk_by(|a, b| a.row == b.row) {
            if result.rects.len() == MAX_RECTS {
                result.rects.truncate(before);
                return result;
            }
            result.rects.push(span(lines[run[0].row].rect, run));
        }
        // Reserve nonnegative start indices for PDFium text.
        result.groups.push((!hit.source, result.rects.len()));
    }
    result
}

pub(crate) fn previews(lines: &[Line], starts: &[i32]) -> Vec<Preview> {
    let mut page = String::new();
    for value in rows(lines) {
        page.push_str(&value);
        page.push('\n');
    }
    starts
        .iter()
        .map(|&start| {
            let Ok(offset) = usize::try_from(!start) else {
                return Preview::default();
            };
            let Some((before, after)) = page.split_at_checked(offset) else {
                return Preview::default();
            };
            let left = before.char_indices().rev().nth(4).map_or(0, |(i, _)| i);
            let before = before[left..]
                .rsplit(['\n', '。', '！', '？'])
                .next()
                .unwrap_or_default()
                .trim_start();
            let offset = before.encode_utf16().count() as u32;
            let mut excerpt = before.to_owned();
            excerpt.extend(after.chars().take(53));
            Preview {
                text: compact(&excerpt),
                offset,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str) -> Line {
        Line {
            text: text.into(),
            rect: (0.1, 0.2, 0.8, 0.05),
            chars: vec![],
        }
    }

    #[test]
    fn repeated_hits_keep_their_positions_and_utf16_excerpt_offsets() {
        let lines = [line("🗺图图")];
        let result = find(&lines, "图", FindOptions::default());
        assert_eq!(result.groups, [(!4, 1), (!7, 2)]);
        assert!(result.rects[0].0 < result.rects[1].0);
        let excerpts = previews(&lines, &[!7, !4, 0, 4, !1, i32::MIN]);
        assert_eq!(excerpts[0].text, "🗺图图");
        assert_eq!(excerpts[0].offset, 3);
        assert_eq!(excerpts[1].offset, 2);
        assert!(excerpts[2..].iter().all(|p| p.text.is_empty()));
    }

    #[test]
    fn exact_boxes_follow_visible_scalars_after_spacing_and_case_changes() {
        let mut row = line("  K  中 文");
        row.chars = vec![Rect::default(); row.text.chars().count()];
        row.chars[2] = (0.125, 0.25, 0.125, 0.125);
        row.chars[5] = (0.5, 0.125, 0.0625, 0.25);
        row.chars[7] = (0.75, 0.25, 0.125, 0.25);
        let lines = [row];
        let search = |query| find(&lines, query, FindOptions::default());
        assert_eq!(search("文").rects, [lines[0].chars[7]]);
        assert_eq!(search("中文").rects, [(0.5, 0.125, 0.375, 0.375)]);
        let all = search("k 中文");
        assert_eq!(all.rects, [(0.125, 0.125, 0.75, 0.375)]);
        assert_eq!(all.groups, [(-1, 1)]);
        assert_eq!(previews(&lines, &[-1])[0].text, "K 中文");
    }

    #[test]
    fn missing_or_invalid_character_geometry_falls_back_for_the_run() {
        let mut row = line("abc");
        let search =
            |row: &Line| find(std::slice::from_ref(row), "ab", FindOptions::default()).rects;
        let fallback = search(&row);
        let rect = (0.1, 0.2, 0.01, 0.1);
        row.chars = vec![rect, rect];
        assert_eq!(search(&row), fallback);
        row.chars.push(rect);
        row.chars[1].2 = 0.;
        assert_eq!(search(&row), fallback);
        row.chars[1] = (0.1, 0.2, 0.01, 0.);
        assert_eq!(search(&row), fallback);
    }

    #[test]
    fn options_control_case_and_word_boundaries_independently() {
        let lines = [line("K FIELD field2 field")];
        let mut options = FindOptions::default();
        assert_eq!(find(&lines, "field", options).groups.len(), 3);
        options.whole_word = true;
        let result = find(&lines, "field", options);
        assert_eq!(result.groups.len(), 2);
        let preview = previews(&lines, &[result.groups[0].0]);
        assert_eq!(preview[0].offset, 2);
        options.match_case = true;
        assert_eq!(find(&lines, "field", options).groups.len(), 1);
        assert!(find(&lines, "Field", options).groups.is_empty());
    }

    #[test]
    fn a_wrapped_phrase_has_one_group_and_one_box_per_row() {
        let lines = [
            line("中 文 文"),
            line("档 查找"),
            line("A quick"),
            line("test"),
        ];
        for (query, expected) in [("文档", "文档"), ("quick  test", "quick test")] {
            let result = find(&lines, query, FindOptions::default());
            assert_eq!(result.groups.len(), 1);
            assert_eq!(result.groups[0].1, 2);
            let preview = previews(&lines, &[result.groups[0].0]);
            assert!(preview[0].text.contains(expected));
        }
    }

    #[test]
    fn blank_pages_and_dense_matches_obey_reader_limits() {
        let options = FindOptions::default();
        assert!(!find(&[line("\n ")], "a", options).has_text);
        let lines = [line(&"a".repeat(MAX_RECTS + 1))];
        assert!(find(&lines, "z", options).has_text);
        assert_eq!(find(&lines, "a", options).groups.len(), MAX_RECTS);
        assert!(find(&lines, "", options).rects.is_empty());
    }
}
