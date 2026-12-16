//! A recognizer's time steps are not glyph edges. Use the original scan to
//! remove detector padding and locate the gutters between printed CJK cells.
use super::Line;
use qppocr::Image;

// Use the median as paper colour and the more distant tail as ink. This
// works for both polarities and ignores isolated specks on a flat page.
fn contrast(hist: &[usize; 256], area: usize) -> Option<(u8, u8)> {
    let quantile = |percent| {
        let mut n = 0;
        hist.iter()
            .position(|count| {
                n += count;
                n * 100 >= percent * area
            })
            .unwrap() as u8
    };
    let paper = quantile(50);
    let delta = paper
        .abs_diff(quantile(3))
        .max(paper.abs_diff(quantile(97)));
    (delta >= 48).then_some((paper, delta / 3))
}

fn extent(profile: &[usize]) -> Option<(usize, usize)> {
    let min = (*profile.iter().max()? / 32).max(1);
    let start = profile.iter().position(|&n| n >= min)?;
    let end = profile.iter().rposition(|&n| n >= min)? + 1;
    Some((start.saturating_sub(1), (end + 1).min(profile.len())))
}

// A full-width opening bracket has ink on its right half. The opposite
// holds for closing punctuation. Interior punctuation still occupies a cell.
fn advance(c: char, first: bool, last: bool) -> f32 {
    if c.is_ascii()
        || first && "《「『（【〈“‘".contains(c)
        || last && "。！？，、：；》」』）】〉”’".contains(c)
    {
        0.5
    } else {
        1.
    }
}

fn gutter(cols: &[usize], predicted: f32, pitch: f32) -> f32 {
    let center = predicted.round() as usize;
    let radius = (pitch * 0.23) as usize;
    let start = center.saturating_sub(radius);
    let end = (center + radius + 1).min(cols.len());
    let Some(cut) = (start..end).min_by_key(|&i| (cols[i], i.abs_diff(center))) else {
        return predicted;
    };
    // Don't jump between strokes in a touching pair of characters.
    if cols[cut] <= 1 {
        cut as f32 + 0.5
    } else {
        predicted
    }
}

pub(super) fn refine(line: &mut Line, image: &Image, budget: &mut usize) {
    let (x, y, w, h) = line.rect;
    let (iw, ih) = (image.w as f32, image.h as f32);
    let (x0, y0) = ((x * iw).floor() as usize, (y * ih).floor() as usize);
    let width = (((x + w) * iw).ceil().min(iw) as usize).saturating_sub(x0);
    let height = (((y + h) * ih).ceil().min(ih) as usize).saturating_sub(y0);
    let n = line.text.chars().count();
    if height < 8
        || width < height
        || n == 0
        || width * height > *budget
        || (!line.chars.is_empty()
            && (line.chars.len() != n
                || line.chars.windows(2).any(|pair| pair[0].0 >= pair[1].0)
                || line.chars.iter().any(|&(_, top, a, b)| {
                    a <= 0. || b <= 0. || (top + b * 0.5 - y - h * 0.5).abs() > h * 0.25
                })))
    {
        return;
    }
    *budget -= width * height;
    let mut hist = [0usize; 256];
    let mut gray = Vec::with_capacity(width * height);
    for row in y0..y0 + height {
        let i = (row * image.w as usize + x0) * 3;
        for rgb in image.data[i..i + width * 3].as_chunks::<3>().0 {
            let value = (rgb[0] as usize + 2 * rgb[1] as usize + rgb[2] as usize) / 4;
            hist[value] += 1;
            gray.push(value as u8);
        }
    }
    let Some((paper, threshold)) = contrast(&hist, gray.len()) else {
        return;
    };
    let mut cols = vec![0; width];
    let mut rows = vec![0; height];
    let mut vertical = vec![(height, 0); width];
    for (r, row) in gray.chunks_exact(width).enumerate() {
        for (c, &v) in row.iter().enumerate() {
            if v.abs_diff(paper) >= threshold {
                cols[c] += 1;
                rows[r] += 1;
                vertical[c].0 = vertical[c].0.min(r);
                vertical[c].1 = r + 1;
            }
        }
    }
    let (Some((l, r)), Some((t, b))) = (extent(&cols), extent(&rows)) else {
        return;
    };
    if (r - l) * 2 < width || (b - t) * 3 < height {
        return;
    }
    let weights = line
        .text
        .chars()
        .enumerate()
        .map(|(i, c)| advance(c, i == 0, i + 1 == n));
    let pitch = (r - l) as f32 / weights.clone().sum::<f32>();
    let grid = line.text.chars().filter(|&c| super::search::han(c)).count() * 2 >= n
        && (0.55..=1.65).contains(&(pitch / (b - t) as f32));
    if !grid && line.chars.len() != n {
        return;
    }
    let mut predicted = l as f32;
    let mut left = l as f32;
    let mut cells = Vec::with_capacity(n);
    let sloped = line
        .chars
        .first()
        .zip(line.chars.last())
        .is_some_and(|(a, z)| (a.1 - z.1).abs() > h * 0.07);
    for (i, weight) in weights.enumerate() {
        predicted += weight * pitch;
        let right = if i + 1 == n {
            r as f32
        } else if grid {
            gutter(&cols, predicted, pitch * weight)
        } else {
            let (u, _, a, _) = line.chars[i];
            l as f32 + ((u + a - x) / w) * (r - l) as f32
        };
        if right <= left || right > r as f32 {
            return;
        }
        // A long, slightly tilted line has much more vertical extent than
        // the selected word. Follow the local baseline, including neighbours
        // so short glyphs (punctuation, 一) still have a usable hit area.
        let (mut top, mut bottom) = (t, b);
        if sloped {
            let start = (left - pitch).max(l as f32) as usize;
            let end = (right + pitch).ceil().min(r as f32) as usize;
            let (lo, hi) = vertical[start..end]
                .iter()
                .fold((height, 0), |(a, b), &(u, v)| (a.min(u), b.max(v)));
            if hi.saturating_sub(lo) * 3 >= b - t {
                top = lo.saturating_sub(1).max(t);
                bottom = (hi + 1).min(b);
            }
        }
        let top = (y0 + top) as f32 / ih;
        let bottom = (y0 + bottom) as f32 / ih;
        cells.push((
            (x0 as f32 + left) / iw,
            top,
            (right - left) / iw,
            bottom - top,
        ));
        left = right;
    }
    line.chars = cells;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ocr::search;
    use crate::protocol::FindOptions;

    fn sample() -> Line {
        Line {
            text: "星河漫游".into(),
            rect: (0., 0., 1., 1.),
            chars: vec![
                (0., 0., 0.31, 1.),
                (0.31, 0., 0.25, 1.),
                (0.56, 0., 0.25, 1.),
                (0.81, 0., 0.19, 1.),
            ],
        }
    }

    #[test]
    fn search_covers_the_first_two_cells_without_crossing_into_the_third() {
        for paper in [0u8, 255] {
            let mut data = vec![paper; 160 * 60 * 3];
            for x in 12..148 {
                for y in 13..47 {
                    if (x - 12) % 34 < 32 && (x % 10 < 2 || y % 8 < 2) {
                        let off = (y * 160 + x) * 3;
                        data[off..off + 3].fill(255 - paper);
                    }
                }
            }
            let image = qppocr::rgb_from_bytes(160, 60, data).unwrap();
            let mut line = sample();
            refine(&mut line, &image, &mut 9600);
            let result = search::find(&[line], "星河", FindOptions::default());
            let (x, y, w, h) = result.rects[0];
            assert!((10.0..12.0).contains(&(x * 160.)));
            assert!((78.0..80.0).contains(&((x + w) * 160.)));
            assert!((y * 60. - 12.).abs() < 0.1 && (h * 60. - 36.).abs() < 0.1);
        }
    }

    #[test]
    fn unreliable_pixels_or_unsupported_direction_preserve_model_positions() {
        let image = qppocr::rgb_from_bytes(160, 60, vec![240; 160 * 60 * 3]).unwrap();
        let mut line = sample();
        for budget in [0, 9600] {
            let before = line.chars.clone();
            let mut remaining = budget;
            refine(&mut line, &image, &mut remaining);
            assert_eq!(line.chars, before);
        }
        line.chars.reverse();
        let mut remaining = 9600;
        refine(&mut line, &image, &mut remaining);
        assert_eq!(remaining, 9600);
    }
}
