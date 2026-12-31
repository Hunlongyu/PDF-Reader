//! NSH wheel curves for the three custom-painted scroll regions.
//! Use an offset from the start of the gesture to preserve f64 PDF positions.
use super::*;
use nsh_core::{
    geometry::{Point as Offset, Points, point, px},
    scroll::wheel_glide::{Glide, Notches},
};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Area {
    Page,
    Rail,
    Results,
}
pub(super) struct Motion {
    area: Area,
    start: Instant,
    origin: f64,
    last: f64,
    curve: Glide,
    target: Offset<Points>,
}
fn vertical(y: f32) -> Offset<Points> {
    point(px(0.), px(y))
}
impl Motion {
    fn turn(
        previous: Option<Self>,
        area: Area,
        y: f64,
        max: f64,
        dy: f32,
        count: f32,
        now: Instant,
    ) -> Self {
        let old = previous.filter(|m| m.area == area && m.last == y);
        let (start, origin) = old.as_ref().map_or((now, y), |m| (m.start, m.origin));
        let time = now.duration_since(start).as_secs_f64() * 1000.;
        let (curve, target) = Glide::notch(
            old.map(|m| (m.curve, m.target)),
            vertical((y - origin) as f32),
            vertical(dy),
            Notches::new(count, time),
            time,
            |from, delta| {
                vertical((from.y.0 + delta.y.0).clamp(-origin as f32, (max - origin) as f32))
            },
        );
        Self {
            area,
            start,
            origin,
            last: y,
            curve,
            target,
        }
    }
    fn sample(&self, now: Instant) -> (f64, bool) {
        let ms = now.duration_since(self.start).as_secs_f64() * 1000.;
        (
            self.origin + f64::from(self.curve.value(self.target, ms).y.0),
            ms < self.curve.end(),
        )
    }
}
impl Reader {
    fn wheel_bounds(&self, area: Area) -> Option<(f64, f64)> {
        match area {
            Area::Page => self.layout.as_ref().map(|l| (l.y, l.max_y())),
            Area::Rail => Some((self.rail_scroll.into(), self.rail_max().into())),
            Area::Results => Some((self.search.scroll.into(), self.results_max().into())),
        }
    }
    pub(super) fn start_wheel(&mut self, area: Area, dy: f32, count: f32) {
        let Some((y, max)) = self.wheel_bounds(area) else {
            return;
        };
        if area == Area::Page {
            crate::perf::start(self.epoch, "scroll");
        }
        self.glide = Some(Motion::turn(
            self.glide.take(),
            area,
            y,
            max,
            dy,
            count,
            Instant::now(),
        ));
        self.advance_wheel();
    }
    pub(super) fn advance_wheel(&mut self) {
        let Some(mut m) = self.glide.take() else {
            return;
        };
        let Some((y, max)) = self.wheel_bounds(m.area) else {
            return;
        };
        if y != m.last {
            return;
        }
        let (value, more) = m.sample(Instant::now());
        let value = value.clamp(0., max);
        match m.area {
            Area::Page => {
                if let Some(l) = self.layout.as_mut() {
                    l.scroll_to(value)
                }
            }
            Area::Rail => self.rail_scroll = value as f32,
            Area::Results => self.search.scroll_to(value as f32),
        }
        if more {
            m.last = self.wheel_bounds(m.area).unwrap().0;
            self.glide = Some(m);
            if !self.wheel_frame {
                self.wheel_frame = true;
                self.cx.emit("wheelFrame", Value::Null);
            }
        }
    }
}
#[test]
fn tall_document_preserves_fractional_origin_and_clamps_at_edges() {
    let now = Instant::now();
    let y = 100_000_000.125;
    let m = Motion::turn(None, Area::Page, y, y + 5., 120., 1., now);
    assert_eq!(m.sample(now + Duration::from_secs(2)), (y + 5., false));
    let m = Motion::turn(None, Area::Rail, 3., 100., -90., 1., now);
    assert_eq!(m.sample(now + Duration::from_secs(2)), (0., false));
}
