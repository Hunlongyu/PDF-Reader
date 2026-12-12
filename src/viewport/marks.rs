use super::*;

// One bin per physical row, independent of document length. Search replies
// append in reading order starting at the current page and can wrap around.
#[derive(Default)]
pub(super) struct Marks {
    rows: Vec<bool>,
    mapped: usize,
    factor: f32,
}

fn row_for(layout: &Layout, scale: f64, (page, (_, y, _, h)): (usize, Rect)) -> usize {
    let center = f64::from((y + h * 0.5).clamp(0., 1.));
    let height = f64::from(layout.pages[page].1) * f64::from(layout.factor);
    ((layout.top(page) + center * height) * scale).round() as usize
}

impl Marks {
    fn update(&mut self, layout: &Layout, rows: usize, hits: &[(usize, Rect)]) -> f64 {
        // Search replacement and page-size corrections reset this cache at
        // the source. Scrolling and changing the current hit keep it intact.
        if self.rows.len() != rows || self.factor != layout.factor {
            self.rows.resize(rows, false);
            self.rows.fill(false);
            self.mapped = 0;
            self.factor = layout.factor;
        }
        let scale = (rows - 1) as f64 / layout.total();
        for &hit in &hits[self.mapped..] {
            self.rows[row_for(layout, scale, hit)] = true;
        }
        self.mapped = hits.len();
        scale
    }

    // Leave a little track visible even for a query matching every line.
    fn visible(&self, current: usize, spacing: usize) -> impl Iterator<Item = usize> + '_ {
        let mut next = 0;
        self.rows.iter().enumerate().filter_map(move |(row, &hit)| {
            if hit && row >= next && row.abs_diff(current) >= spacing {
                next = row + spacing;
                Some(row)
            } else {
                None
            }
        })
    }
}

impl Search {
    pub(super) fn draw_marks(&mut self, c: &Canvas, layout: &Layout, bar: &Bar, dark: bool) {
        let Some(&hit) = self.hits.get(self.index) else {
            return;
        };
        let (x, y, w, h) = bar.track;
        let dpi = c.dpi;
        let top = ((y + 2.) * dpi).ceil();
        let bottom = ((y + h - 2.) * dpi).floor();
        let bold = (3. * dpi).round().max(1.);
        if bottom - top < bold || w <= 0. {
            return;
        }
        let rows = (bottom - top - bold) as usize + 1;
        let scale = self.marks.update(layout, rows, &self.hits);
        let current = row_for(layout, scale, hit);
        let left = (x * dpi).round();
        let right = ((x + w) * dpi).round();
        let thin = (2. * dpi).round().max(1.);
        let spacing = (4. * dpi).round() as usize;
        let gold = if dark { 0xffc545 } else { 0xe9a000 };
        let (tx, ty, tw, th) = bar.thumb;
        let line = |l: f32, r: f32, at: f32, height: f32, color| {
            if r > l {
                c.fill((l / dpi, at / dpi, (r - l) / dpi, height / dpi), color);
            }
        };
        for row in self.marks.visible(current, spacing) {
            let at = top + row as f32 + ((bold - thin) * 0.5).floor();
            if at + thin > ty * dpi && at < (ty + th) * dpi {
                // The thumb stays legible over dense matches.
                line(left, (tx * dpi).round(), at, thin, gold);
                line(((tx + tw) * dpi).round(), right, at, thin, gold);
            } else {
                line(left, right, at, thin, gold);
            }
        }
        line(
            left,
            right,
            top + current as f32,
            bold,
            if dark { 0xff802e } else { 0xd64e00 },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_follow_mixed_page_heights_and_wrapped_search_without_scrolling() {
        let mut layout = Layout::new(2, (100., 100.));
        layout.update(vec![(1, (100., 400.))]);
        let hits = [(1, (0., 0.4, 0., 0.2)), (0, (0., 0.4, 0., 0.2))];
        let mut marks = Marks::default();
        let scale = marks.update(&layout, 101, &hits[..1]);
        let last = row_for(&layout, scale, hits[0]);
        assert!((59..=61).contains(&last));
        layout.y = layout.max_y();
        marks.update(&layout, 101, &hits);
        assert!(marks.rows[last]);
        assert_eq!(marks.rows.iter().filter(|&&v| v).count(), 2);
        let scale = marks.update(&layout, 201, &hits);
        assert!(marks.rows[row_for(&layout, scale, hits[0])]);
        assert!(!marks.rows[last]);
    }

    #[test]
    fn dense_marks_leave_space_for_the_thumb_and_active_match() {
        let mut marks = Marks::default();
        let layout = Layout::new(200_000, (612., 792.));
        let hits: Vec<_> = (0..MAX_MATCHES)
            .map(|i| (i * 2, (0., 0.5, 0., 0.1)))
            .collect();
        marks.update(&layout, 1001, &hits);
        assert_eq!(marks.rows.len(), 1001);
        let visible: Vec<_> = marks.visible(500, 8).collect();
        assert!(visible.len() <= 126);
        assert!(visible.windows(2).all(|p| p[1] - p[0] >= 8));
        assert!(visible.iter().all(|r| r.abs_diff(500) >= 8));
        assert!(marks.rows[0] && marks.rows[1000]);
    }
}
