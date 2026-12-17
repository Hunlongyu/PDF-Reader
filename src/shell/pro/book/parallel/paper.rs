//! Position translations on the unrotated sheet, before rotating both panes.
//! Keep the original row indices even if PDF reading order differs
//! from the spatial order, or one text object supplied several segments.
use super::Page;
use crate::protocol::Rect;

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Block {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub font: f32,
    pub bold: bool,
}

struct Frame {
    index: usize,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    ink: f32,
    center: f32,
    limit: f32,
}

fn median(values: &mut [f32]) -> f32 {
    values.sort_unstable_by(f32::total_cmp);
    values[(values.len() - 1) / 2]
}

fn measure(index: usize, rects: &[Rect], width: f32, height: f32) -> Option<Frame> {
    let (mut left, mut top, mut right, mut bottom) = (width, height, 0.0_f32, 0.0_f32);
    let mut first = 0.;
    let mut sizes = Vec::with_capacity(rects.len());
    for &(x, y, w, h) in rects {
        if ![x, y, w, h].iter().all(|v| v.is_finite()) || w <= 0. || h <= 0. {
            continue;
        }
        let x0 = x.max(0.) * width;
        let x1 = (x + w).min(1.) * width;
        let y0 = y.max(0.) * height;
        let y1 = (y + h).min(1.) * height;
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        left = left.min(x0);
        right = right.max(x1);
        bottom = bottom.max(y1);
        let ink = y1 - y0;
        sizes.push(ink);
        if y0 < top {
            top = y0;
            first = ink;
        }
    }
    if sizes.is_empty() {
        return None;
    }
    let ink = median(&mut sizes).min(width.min(height) * 0.12);
    let center = top + first.min(ink * 1.4).min(bottom - top) * 0.5;
    Some(Frame {
        index,
        left,
        top: (center - ink * 0.6).max(0.),
        right,
        bottom,
        ink,
        center,
        limit: width,
    })
}

// Leave a gutter before the neighboring column. Adjacent fragments of
// a table may already touch, in which case preserve their exact boundary.
fn separate(left: &mut Frame, right: &Frame) {
    let gap = (right.left - left.right).max(0.);
    let gutter = (gap * 0.5).min(left.ink * 0.75);
    left.limit = left.limit.min(right.left - gutter);
}

pub(super) fn layout(page: &Page, width: f32, height: f32) -> Vec<Block> {
    let mut blocks = vec![Block::default(); page.rows.len()];
    if !width.is_finite() || !height.is_finite() || width <= 0. || height <= 0. {
        return blocks;
    }
    let mut frames: Vec<_> = page
        .rows
        .iter()
        .enumerate()
        .filter_map(|(i, row)| measure(i, &row.source.rects, width, height))
        .collect();
    if frames.is_empty() {
        return blocks;
    }
    let body = median(&mut frames.iter().map(|r| r.ink).collect::<Vec<_>>());
    // PDF ink boxes for lines without descenders can be about a quarter
    // shorter than the next line even when the font is identical.
    for row in &mut frames {
        if (0.72..=1.16).contains(&(row.ink / body)) {
            row.ink = body;
            row.top = (row.center - body * 0.6).max(0.);
        }
    }
    let margin = frames.iter().map(|r| r.left).fold(width * 0.06, f32::min);
    frames.sort_by(|a, b| a.top.total_cmp(&b.top).then(a.left.total_cmp(&b.left)));

    // Expand short lines into available paper, never across another column.
    // Only compare nearby rows, including staggered baselines on OCR pages.
    let mut active: Vec<usize> = Vec::new();
    for i in 0..frames.len() {
        let (earlier, rest) = frames.split_at_mut(i);
        let current = &mut rest[0];
        current.limit = (width - margin).max(current.right);
        active.retain(|&j| {
            let other = &mut earlier[j];
            if other.bottom + other.ink < current.top {
                return false;
            }
            let same_line =
                (other.center - current.center).abs() < 0.5 * current.ink.min(other.ink);
            if other.left < current.left && (same_line || other.right <= current.left) {
                separate(other, current);
            } else if current.left < other.left && (same_line || current.right <= other.left) {
                separate(current, other);
            }
            true
        });
        active.push(i);
    }

    // The next block in the same column sets the clipping edge. Split a
    // shared source box in document order so its pieces never overprint.
    let mut start = 0;
    while start < frames.len() {
        let row = &frames[start];
        let mut end = start + 1;
        while end < frames.len() && frames[end].top == row.top && frames[end].left == row.left {
            end += 1;
        }
        let right = frames[start..end]
            .iter()
            .map(|r| r.limit)
            .fold(width, f32::min);
        let stop = frames[end..]
            .iter()
            .find(|next| next.left < right && next.limit > row.left)
            .map_or(height, |next| next.top);
        let width = (right - row.left).max(0.);
        let step = ((stop - row.top) / (end - start) as f32)
            .min((row.bottom - row.top).max(row.ink * 1.35));
        for (offset, part) in frames[start..end].iter().enumerate() {
            let top = row.top + offset as f32 * step;
            let bottom = if start + offset + 1 == end {
                stop
            } else {
                top + step
            };
            let font = part.ink.min(width).min((bottom - top).max(0.) / 1.2);
            let y = (part.center - font * 0.6).min(bottom - font * 1.2).max(top);
            blocks[part.index] = Block {
                x: row.left,
                y,
                width,
                height: (bottom - y).max(0.),
                font: font.min((bottom - y).max(0.) / 1.2),
                bold: part.ink > body * 1.2
                    && page.rows[part.index].source.text.chars().nth(120).is_none(),
            };
        }
        start = end;
    }
    blocks
}

#[cfg(test)]
mod tests {
    use super::super::page::Row;
    use super::*;
    use crate::protocol::Passage;

    fn page(lines: &[&[Rect]]) -> Page {
        Page {
            id: 1,
            number: 0,
            partial: false,
            rows: lines
                .iter()
                .map(|rects| Row {
                    source: Passage {
                        page: 0,
                        text: "Sample".into(),
                        rects: rects.to_vec(),
                    },
                    key: [0; 32],
                })
                .collect(),
        }
    }

    fn close(a: f32, b: f32) {
        assert!((a - b).abs() < 0.001, "{a} vs {b}");
    }

    fn within(blocks: &[Block], width: f32, height: f32) {
        for (i, a) in blocks.iter().enumerate() {
            assert!(a.font > 0. && a.font * 1.2 <= a.height + 0.001);
            assert!(a.x >= 0. && a.y >= 0. && a.width > 0.);
            assert!(a.x + a.width <= width + 0.001 && a.y + a.height <= height + 0.001);
            for b in &blocks[..i] {
                assert!(
                    a.x + a.width <= b.x + 0.001
                        || b.x + b.width <= a.x + 0.001
                        || a.y + a.height <= b.y + 0.001
                        || b.y + b.height <= a.y + 0.001
                );
            }
        }
    }

    #[test]
    fn atlas_ocr_sample_keeps_line_centers_and_heading_scale() {
        // The 612 x 792 scan in scripts/make-ocr-sample.py, with a native
        // folio and two OCR lines grouped into one paragraph.
        let line = |y: f32, h: f32| (60. / 612., y / 792., 0.48, h / 792.);
        let p = page(&[
            &[line(54., 20.)],
            &[line(120., 24.)],
            &[line(178., 15.), line(212., 15.)],
            &[line(286., 15.)],
            &[(290. / 612., 735. / 792., 0.03, 0.017)],
        ]);
        for scale in [0.5, 1., 2.] {
            let blocks = layout(&p, 612. * scale, 792. * scale);
            within(&blocks, 612. * scale, 792. * scale);
            for (block, center) in blocks.iter().zip([64., 132., 185.5, 293.5]) {
                close(block.x, 60. * scale);
                close(block.y + block.font * 0.6, center * scale);
            }
            assert!(blocks[1].bold && !blocks[2].bold);
            assert!(blocks[1].font > blocks[2].font);
            assert!(blocks[2].width > 0.48 * 612. * scale);
            assert!(blocks[2].height > 2. * blocks[2].font * 1.2);
        }
    }

    #[test]
    fn columns_in_arbitrary_reading_order_keep_their_gutter_and_next_baseline() {
        let p = page(&[
            &[(0.55, 0.21, 0.32, 0.025)],
            &[(0.08, 0.29, 0.35, 0.02)],
            &[(0.08, 0.20, 0.21, 0.02), (0.08, 0.23, 0.30, 0.02)],
            &[(0.55, 0.29, 0.33, 0.02)],
        ]);
        let b = layout(&p, 600., 800.);
        within(&b, 600., 800.);
        close(b[0].x, 330.);
        close(b[2].x, 48.);
        assert!(b[2].x + b[2].width < b[0].x && b[2].width > 180.);
        close(b[2].y + b[2].height, b[1].y);
        close(b[0].y + b[0].height, b[3].y);
    }

    #[test]
    fn body_lines_use_one_size_and_keep_their_own_centers() {
        let p = page(&[
            &[(0.08, 0.1, 0.50, 0.020)],
            &[(0.08, 0.2, 0.40, 0.015)],
            &[(0.08, 0.3, 0.50, 0.020)],
        ]);
        let lines = layout(&p, 700., 1000.);
        close(lines[0].font, lines[1].font);
        close(lines[1].y + lines[1].font * 0.6, 207.5);
    }

    #[test]
    fn split_text_objects_share_space_without_covering_the_next_paragraph() {
        let shared = [(0.08, 0.20, 0.8, 0.022)];
        let p = page(&[&shared, &shared, &shared, &[(0.08, 0.23, 0.7, 0.02)]]);
        let b = layout(&p, 600., 800.);
        within(&b, 600., 800.);
        assert!(b[0].y < b[1].y && b[1].y < b[2].y && b[2].y < b[3].y);
    }

    #[test]
    fn invalid_rows_keep_indices_without_invalid_geometry() {
        let p = page(&[&[(0.1, 0.2, 0.6, 0.02)], &[], &[(0., f32::NAN, 1., 1.)]]);
        let b = layout(&p, 600., 800.);
        assert_eq!(b.len(), 3);
        within(&b[..1], 600., 800.);
        assert!(b[1].height == 0. && b[2].height == 0.);
        assert!(layout(&p, f32::INFINITY, 800.).iter().all(|b| b.font == 0.));
        assert!(layout(&page(&[]), 600., 800.).is_empty());
    }
}
