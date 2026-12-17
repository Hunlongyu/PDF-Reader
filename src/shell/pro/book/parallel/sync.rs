//! Keep the two scroll directions separate. Layout changes and scroll_to
//! acknowledgements are never interpreted as gestures in the translation pane.
use super::*;

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(super) struct Position {
    pub index: usize,
    pub fraction: Option<f32>,
}

impl Position {
    pub(super) fn row(index: usize) -> Self {
        Self {
            index,
            fraction: None,
        }
    }
}

#[derive(Default)]
struct Track {
    heights: Vec<f32>,
    size: (f32, f32),
    offset: f32,
    target: Option<f32>,
    from_reader: Option<Position>,
    scheduled: bool,
}

impl Track {
    fn aim(&mut self, position: Position) -> Option<f32> {
        let index = position.index;
        let (viewport, content) = self.size;
        let row = *self.heights.get(index)?;
        if viewport <= 0. || row <= 0. || self.heights[..index].contains(&0.) {
            return None;
        }
        let top: f32 = self.heights[..index].iter().sum();
        let pivot = viewport * 0.32;
        let point = position
            .fraction
            .filter(|_| row > viewport / 3.)
            .map_or((row * 0.5).min(pivot), |f| f * row);
        let y = (top + point - pivot).clamp(0., (content - viewport).max(0.));
        self.target = ((self.offset - y).abs() > 1.).then_some(y);
        self.target
    }

    fn observe(&mut self, height: f32, content: f32, offset: f32) -> Option<Position> {
        let changed = self.size != (height, content);
        self.size = (height, content);
        let previous = std::mem::replace(&mut self.offset, offset);
        if changed
            || (previous - offset).abs() < 0.5
            || self.target.take().is_some_and(|t| (t - offset).abs() < 2.)
        {
            return None;
        }
        // Use the same reading point at both ends. Choosing the last visible
        // row at the bottom would suddenly skip most of a screen on the PDF.
        let mut top = 0.;
        let pivot = offset + height * 0.32;
        for (index, &row) in self.heights.iter().enumerate() {
            if row > 0. && top + row > pivot {
                let fraction = (row > height / 3.).then(|| (pivot - top) / row);
                return Some(Position { index, fraction });
            }
            top += row;
        }
        None
    }
}

// Windows reports the user's configured number of lines in one detent.
#[cfg(windows)]
fn notch() -> f32 {
    use windows::Win32::UI::WindowsAndMessaging::{SPI_GETWHEELSCROLLLINES, SystemParametersInfoW};
    static LINES: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *LINES.get_or_init(|| {
        let mut lines = 3_u32;
        // SAFETY: SPI_GETWHEELSCROLLLINES writes one UINT to the output pointer.
        let _ = unsafe {
            SystemParametersInfoW(
                SPI_GETWHEELSCROLLLINES,
                0,
                Some(std::ptr::addr_of_mut!(lines).cast()),
                Default::default(),
            )
        };
        lines.clamp(1, 20) as f32 * 16.
    })
}

#[cfg(not(windows))]
fn notch() -> f32 {
    48.
}

pub(super) fn gestures(ui: Ui, node: View) -> View {
    node.on_pinch(move |e: &PinchEvent| {
        ui.viewport
            .command("parallelZoom", json!(-(1. + e.delta.0).max(0.01).log(1.15)));
    })
    .on_wheel(move |e: &WheelEvent| {
        let delta = e.delta.points(px(16.));
        let (dx, dy) = (delta.x.0, delta.y.0);
        if dx == 0. && dy == 0. {
            return;
        }
        let mods = e.modifiers;
        if dy != 0.
            && (mods.ctrl
                || (ui.preferences.wheel_zoom.get_untracked()
                    && !e.delta.precise()
                    && !mods.shift
                    && !mods.alt))
        {
            ui.viewport.command("parallelZoom", json!(dy / notch()));
        } else {
            // Both papers use one native document transform. There is no
            // second scroll offset to estimate or reconcile at page breaks.
            let pan = if mods.shift { [dx + dy, 0.] } else { [dx, dy] };
            ui.viewport.command("parallelPan", json!(pan));
        }
    })
}

#[derive(Clone, Copy)]
pub(super) struct Sync {
    node: ElementRef,
    track: Stored<Track>,
    reader: Parallel,
    id: u64,
}

impl Sync {
    pub(super) fn new(ui: Ui, page: &Page) -> Self {
        let node = element_ref();
        let track = stored(Track {
            heights: vec![0.; page.rows.len()],
            ..Default::default()
        });
        let reader = ui.pro.book.parallel;
        let id = page.id;
        let sync = Self {
            node,
            track,
            reader,
            id,
        };
        watch_scroll(
            move || node.node(),
            move |e| {
                let size = (e.size.height.0, e.content_size.height.0);
                if size.0 <= 0. || !sync.live() {
                    return;
                }
                let (resized, position) =
                    track.with(|t| (t.size != size, t.observe(size.0, size.1, e.offset.y.0)));
                if resized {
                    sync.realign();
                } else if let Some(p) = position
                    && reader.position.get_untracked() != p
                {
                    track.with(|t| t.from_reader = Some(p));
                    reader.position.set(p);
                    ui.viewport
                        .command("parallelScroll", json!([id, p.index, p.fraction]));
                }
            },
        );
        effect(move || {
            let p = reader.position.get();
            if track.with(|t| t.from_reader.take()) != Some(p) {
                sync.align(p);
            }
        });
        sync
    }

    pub(super) fn scroll(self) -> Scroll {
        scroll().element_ref(&self.node).flex_1().min_h(px(0.))
    }

    fn live(self) -> bool {
        self.reader
            .current
            .with_untracked(|v| v.as_ref().is_some_and(|p| p.id == self.id))
    }

    fn align(self, position: Position) {
        if self.live()
            && let Some(y) = self.track.with(|t| t.aim(position))
        {
            self.node.scroll_to(point(px(0.), px(y)), false);
        }
    }

    fn realign(self) {
        if !self
            .track
            .with(|t| std::mem::replace(&mut t.scheduled, true))
        {
            set_timeout(Duration::ZERO, move || {
                self.track.with(|t| t.scheduled = false);
                self.align(self.reader.position.get_untracked());
            });
        }
    }

    pub(super) fn measure(self, index: usize, height: f32) {
        if height > 0.
            && self
                .track
                .with(|t| std::mem::replace(&mut t.heights[index], height) != height)
        {
            self.realign();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resizes_and_scroll_commands_do_not_feed_back_into_the_pdf() {
        let mut t = Track {
            heights: vec![40., 160., 40., 60.],
            ..Default::default()
        };
        assert_eq!(t.observe(100., 300., 0.), None);
        assert_eq!(t.aim(Position::row(2)), Some(188.));
        assert_eq!(t.observe(100., 300., 188.), None);
        let progress = t.observe(100., 300., 120.).unwrap();
        assert_eq!(
            progress,
            Position {
                index: 1,
                fraction: Some(0.7)
            }
        );
        assert_eq!(t.observe(100., 300., 0.).unwrap().index, 0);
        assert_eq!(t.aim(progress), Some(120.));
        assert_eq!(t.observe(220., 320., 16.), None);
        assert_eq!(t.aim(Position::row(3)), Some(100.));
        assert_eq!(t.aim(Position::row(7)), None);
    }

    #[test]
    fn scrollbar_at_bottom_keeps_the_row_under_the_reading_point() {
        let mut t = Track {
            heights: vec![50.; 16],
            ..Default::default()
        };
        t.observe(500., 800., 0.);
        assert_eq!(t.observe(500., 800., 300.), Some(Position::row(9)));
    }
}
