use super::*;

// Keep the first match on each physical row even when several rows share
// one painted band. Results can wrap around from the last page to page zero.
const EMPTY: u32 = u32::MAX;

#[derive(Clone, Copy, Default, PartialEq)]
struct Axis {
    dpi: f32,
    top: f32,
    thin: f32,
    bold: f32,
    rows: usize,
}

impl Axis {
    fn new(bar: &Bar, dpi: f32) -> Option<Self> {
        let (_, y, w, h) = bar.track;
        let top = ((y + 2.) * dpi).ceil();
        let bottom = ((y + h - 2.) * dpi).floor();
        let bold = (3. * dpi).round().max(1.);
        if bottom - top < bold || w <= 0. {
            return None;
        }
        Some(Self {
            dpi,
            top,
            thin: (2. * dpi).round().max(1.),
            bold,
            rows: (bottom - top - bold) as usize + 1,
        })
    }

    fn start(self) -> f32 {
        self.top + ((self.bold - self.thin) * 0.5).floor()
    }

    fn strip(self, bar: &Bar, y: f32, height: f32) -> Rect {
        let (x, _, w, _) = bar.track;
        let left = (x * self.dpi).round();
        let right = ((x + w) * self.dpi).round();
        (
            left / self.dpi,
            y / self.dpi,
            (right - left) / self.dpi,
            height / self.dpi,
        )
    }
}

struct Band {
    first: usize,
    last: usize,
}

#[derive(Default)]
pub(super) struct Marks {
    rows: Vec<u32>,
    bands: Vec<Band>,
    mapped: usize,
    factor: f32,
    axis: Axis,
    active: Option<(usize, usize)>, // result index and row
}

fn row_for(top: f64, height: f64, (_, y, _, h): Rect, scale: f64) -> usize {
    let center = f64::from((y + h * 0.5).clamp(0., 1.));
    ((top + center * height) * scale).round() as usize
}

impl Marks {
    fn prepare(
        &mut self,
        layout: &Layout,
        bar: &Bar,
        dpi: f32,
        hits: &[(usize, Rect)],
        index: usize,
    ) {
        let (Some(&(page, rect)), Some(axis)) = (hits.get(index), Axis::new(bar, dpi)) else {
            self.active = None;
            return;
        };
        // Search replacement and page-size corrections reset Marks at the
        // source. Neither scrolling nor F3 changes the gold bands.
        if axis != self.axis || self.factor != layout.factor || self.mapped > hits.len() {
            self.axis = axis;
            self.factor = layout.factor;
            self.rows.resize(axis.rows, EMPTY);
            self.rows.fill(EMPTY);
            self.mapped = 0;
            self.active = None;
        }
        if self.mapped == hits.len() && self.active.is_some_and(|(i, _)| i == index) {
            return;
        }
        let scale = (axis.rows - 1) as f64 / layout.total();
        let height = |p: usize| f64::from(layout.pages[p].1) * f64::from(layout.factor);
        let mut changed = false;
        // A page's prefix sum is shared by all its matches.
        for group in hits[self.mapped..].chunk_by(|a, b| a.0 == b.0) {
            let p = group[0].0;
            let top = layout.top(p);
            let h = height(p);
            for &(_, r) in group {
                let slot = &mut self.rows[row_for(top, h, layout.display_rect(r), scale)];
                if *slot == EMPTY {
                    *slot = self.mapped as u32;
                    changed = true;
                }
                self.mapped += 1;
            }
        }
        if changed {
            self.merge();
        }
        let rect = layout.display_rect(rect);
        self.active = Some((index, row_for(layout.top(page), height(page), rect, scale)));
    }

    fn merge(&mut self) {
        self.bands.clear();
        // Fill gaps up to two logical pixels. A sparse match remains a hairline.
        let reach = (self.axis.thin + 2. * self.axis.dpi).floor() as usize;
        for (row, &slot) in self.rows.iter().enumerate() {
            if slot == EMPTY {
                continue;
            }
            if let Some(band) = self.bands.last_mut()
                && row - band.last <= reach
            {
                band.last = row;
            } else {
                self.bands.push(Band {
                    first: row,
                    last: row,
                });
            }
        }
    }

    pub(super) fn hit(&self, bar: &Bar, p: Point) -> Option<usize> {
        let (index, current) = self.active?;
        if !contains(bar.track, p) {
            return None;
        }
        let axis = self.axis;
        let y = p.1 * axis.dpi;
        let at = axis.top + current as f32;
        if (at..at + axis.bold).contains(&y) {
            return Some(index);
        }
        // The thumb is above the bands, except for the current orange line.
        if contains(bar.thumb, p) {
            return None;
        }
        // Search only a few pixels around the pointer. Even a single band
        // covering the entire document jumps to the nearest underlying match.
        let center = y - axis.start() - axis.thin * 0.5;
        let radius = axis.thin * 0.5 + 2. * axis.dpi;
        let first = (center - radius).ceil() as usize;
        let end = (((center + radius).floor() + 1.) as usize).min(axis.rows);
        (first..end)
            .filter(|&r| self.rows[r] != EMPTY)
            .min_by(|&a, &b| {
                (center - a as f32)
                    .abs()
                    .total_cmp(&(center - b as f32).abs())
            })
            .map(|row| {
                if row == current {
                    index
                } else {
                    self.rows[row] as usize
                }
            })
    }
}

impl Search {
    // Paint the cached bands once, then let the caller draw the thumb and
    // finally the orange line. The thumb never splits a whole long band.
    pub(super) fn draw_marks(
        &mut self,
        c: &Canvas,
        layout: &Layout,
        bar: &Bar,
        dark: bool,
    ) -> Option<Rect> {
        let marks = &mut self.marks;
        marks.prepare(layout, bar, c.dpi, &self.hits, self.index);
        let (_, current) = marks.active?;
        let axis = marks.axis;
        let gold = if dark { 0xffc545 } else { 0xe9a000 };
        for &Band { first, last } in &marks.bands {
            if first == last && first == current {
                continue;
            }
            let h = (last - first) as f32 + axis.thin;
            // A long solid run should stay quieter than the current match.
            let alpha = if h >= 6. * axis.dpi { 0.40 } else { 1. };
            c.tint(axis.strip(bar, axis.start() + first as f32, h), gold, alpha);
        }
        Some(axis.strip(bar, axis.top + current as f32, axis.bold))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar() -> Bar {
        Bar::new((700., 0., SCROLL_TRACK, 507.), false, 0., 20000.).unwrap()
    }

    fn center(marks: &Marks, row: usize) -> f32 {
        let axis = marks.axis;
        (axis.start() + row as f32 + axis.thin * 0.5) / axis.dpi
    }

    #[test]
    fn marks_follow_mixed_page_heights_and_wrapped_search_without_scrolling() {
        let mut layout = Layout::new(2, (100., 100.));
        layout.update(vec![(1, (100., 400.))]);
        let hits = [(1, (0., 0.4, 0., 0.2)), (0, (0., 0.4, 0., 0.2))];
        let mut marks = Marks::default();
        let mut bar = bar();
        bar.track.3 = 107.;
        marks.prepare(&layout, &bar, 1., &hits[..1], 0);
        let last = marks.active.unwrap().1;
        assert!((59..=61).contains(&last));
        layout.y = layout.max_y();
        marks.prepare(&layout, &bar, 1., &hits, 0);
        assert_eq!(marks.rows[last], 0);
        assert_eq!(marks.bands.len(), 2);
        bar.track.3 = 207.;
        marks.prepare(&layout, &bar, 1., &hits, 0);
        assert_eq!(marks.rows[marks.active.unwrap().1], 0);
        assert_eq!(marks.rows[last], EMPTY);
    }

    #[test]
    fn painted_marks_target_the_original_search_index_after_wrap_zoom_and_resize() {
        let mut layout = Layout::new(10, (480., 600.));
        layout.update(vec![(2, (480., 1200.)), (5, (490., 1800.))]);
        let mut bar = bar();
        let r = (0.12, 0.45, 0.1, 0.04);
        let hits = [(7, r), (9, r), (1, r), (3, r)];
        let mut marks = Marks::default();
        for dpi in [1., 1.25, 1.5, 2.] {
            layout.factor += 0.3;
            bar.track.3 += 7.;
            marks.prepare(&layout, &bar, dpi, &hits, 1);
            assert_eq!(marks.bands.len(), 4);
            for (band, index) in marks.bands.iter().zip([2, 3, 0, 1]) {
                assert_eq!(band.first, band.last);
                let y = center(&marks, band.first);
                assert_eq!(marks.hit(&bar, (707., y)), Some(index));
                assert_eq!(marks.hit(&bar, (699., y)), None);
                assert_eq!(marks.hit(&bar, (707., y + 8.)), None);
            }
        }
        assert_eq!(marks.hit(&bar, (707., bar.track.3)), None);
        assert!(Marks::default().hit(&bar, (707., 100.)).is_none());
        marks.prepare(&layout, &bar, 2., &[], 0);
        assert_eq!(marks.hit(&bar, (707., 100.)), None);
    }

    #[test]
    fn shared_rows_keep_the_active_hit_and_leave_the_thumb_draggable() {
        let layout = Layout::new(100, (600., 800.));
        let bar = bar();
        let hit = (0., 0.5, 0.1, 0.01);
        let hits = [(1, hit), (1, hit), (3, hit)];
        let mut marks = Marks::default();
        marks.prepare(&layout, &bar, 1., &hits, 1);
        assert_eq!(marks.bands.len(), 2);
        let active = center(&marks, marks.bands[0].first);
        let split = center(&marks, marks.bands[1].first);
        assert_eq!(marks.hit(&bar, (707., active)), Some(1));
        assert_eq!(marks.hit(&bar, (707., split)), None);
        assert_eq!(marks.hit(&bar, (701., split)), Some(2));
        assert_eq!(marks.hit(&bar, (713., split)), Some(2));
        marks.prepare(&layout, &bar, 1., &hits, 2);
        assert_eq!(marks.hit(&bar, (701., active)), Some(0));
        assert_eq!(marks.hit(&bar, (707., split)), Some(2));
    }

    #[test]
    fn later_results_bridge_bands_and_leave_separate_matches_clickable() {
        let layout = Layout::new(1, (600., 1200.));
        let bar = bar();
        let hits = [0.2, 0.214, 0.8, 0.207].map(|y| (0, (0., y, 0.1, 0.)));
        for dpi in [1., 1.25, 1.5, 2.] {
            let mut marks = Marks::default();
            marks.prepare(&layout, &bar, dpi, &hits[..3], 2);
            assert_eq!(marks.bands.len(), 3);
            marks.prepare(&layout, &bar, dpi, &hits, 2);
            assert_eq!(marks.bands.len(), 2);
            let start = center(&marks, marks.bands[0].first);
            let end = center(&marks, marks.bands[0].last);
            assert_eq!(marks.hit(&bar, (707., start)), Some(0));
            assert_eq!(marks.hit(&bar, (707., (start + end) * 0.5)), Some(3));
            assert_eq!(marks.hit(&bar, (707., end)), Some(1));
            for step in 0..=40 {
                assert!(
                    marks
                        .hit(&bar, (707., start + (end - start) * step as f32 / 40.))
                        .is_some()
                );
            }
            assert_eq!(marks.hit(&bar, (707., 300.)), None);
        }
    }

    #[test]
    fn dense_marks_merge_and_keep_the_whole_band_interactive() {
        let mut marks = Marks::default();
        let layout = Layout::new(200_000, (612., 792.));
        let hits: Vec<_> = (0..MAX_MATCHES)
            .map(|i| (i * 2, (0., 0.5, 0., 0.1)))
            .collect();
        let mut bar = bar();
        marks.prepare(&layout, &bar, 2., &hits, 50_000);
        assert_eq!(marks.rows.len(), 1001);
        assert_eq!(marks.bands.len(), 1);
        let band = &marks.bands[0];
        assert_eq!((band.first, band.last), (0, 1000));
        assert_eq!(marks.hit(&bar, (701., center(&marks, 0))), Some(0));
        assert_eq!(marks.hit(&bar, (707., center(&marks, 500))), Some(50_000));
        assert!(marks.hit(&bar, (707., center(&marks, 1000))).unwrap() > 99_900);
        assert_eq!(marks.hit(&bar, (707., 16.)), None);
        let side = marks.hit(&bar, (701., 16.)).unwrap();
        bar.thumb.1 = 200.;
        marks.prepare(&layout, &bar, 2., &hits, 90_000);
        assert_eq!(marks.hit(&bar, (707., 16.)), Some(side));
        assert_eq!(marks.hit(&bar, (707., 215.)), None);
        assert_eq!(marks.hit(&bar, (707., center(&marks, 900))), Some(90_000));
        assert_eq!(marks.bands.len(), 1);
    }
}
