//! Restore through NSH's opening path. On Windows 0.9 the generic
//! restore_bounds path sizes the frame before WM_DPICHANGED and Windows
//! scales it again. The opening path sizes the client on its final display.
use super::*;
use nsh_core::desktop::{Display, WindowPlacement, WindowPosition, WindowState};
use serde::Serialize;

pub(super) const FALLBACK: (i32, i32) = (1080, 760);
pub(super) const MIN_SIZE: Size<Points> = size(px(580.), px(370.));
const KEY: &str = "reader.window.v1";

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Saved {
    display: u64,
    offset: Point<Points>,
    content: Size<Points>,
    mode: WindowMode,
}

pub(super) struct Launch {
    pub content: Size<Points>,
    pub position: WindowPosition,
    pub mode: WindowMode,
}

impl Saved {
    fn new(
        screen: &Display,
        origin: Point<Points>,
        content: Size<Points>,
        mode: WindowMode,
    ) -> Self {
        let work = screen.visible_bounds.origin;
        Self {
            display: screen.id.0,
            offset: point(origin.x - work.x, origin.y - work.y),
            content,
            mode,
        }
    }

    fn read() -> Option<Self> {
        Storage::get_item(KEY).and_then(|raw| serde_json::from_str(&raw).ok())
    }
}

// Earlier releases kept the visible frame in absolute screen points.
fn legacy(placement: WindowPlacement, screens: &[Display]) -> Option<Saved> {
    let bounds = placement.bounds;
    let screen = screens
        .iter()
        .filter(|s| s.visible_bounds.intersects(&bounds))
        .max_by(|a, b| {
            let overlap = |d: &Display| {
                let area = bounds.intersect(&d.visible_bounds).size;
                area.width.0 * area.height.0
            };
            overlap(a).total_cmp(&overlap(b))
        })?;
    // The Windows hidden title bar leaves one physical pixel on each
    // edge of the visible frame. New records use the measured client.
    let frame = px(2. / screen.scale_factor);
    let content = size(bounds.size.width - frame, bounds.size.height - frame);
    Some(Saved::new(screen, bounds.origin, content, placement.mode))
}

pub(super) fn launch() -> Launch {
    let screens = desktop::displays();
    let saved = Saved::read().or_else(|| {
        let raw = Storage::get_item("nsh.window:main")?;
        legacy(serde_json::from_str(&raw).ok()?, &screens)
    });
    opening(&screens, saved)
}

fn opening(screens: &[Display], saved: Option<Saved>) -> Launch {
    let primary = screens.iter().find(|s| s.primary).or(screens.first());
    let centered = || Launch {
        content: primary.map_or(size(px(FALLBACK.0 as f32), px(FALLBACK.1 as f32)), |d| {
            let area = d.visible_bounds.size;
            size(
                px((area.width.0 * 0.72).round().clamp(MIN_SIZE.width.0, 1280.)),
                px((area.height.0 * 0.84)
                    .round()
                    .clamp(MIN_SIZE.height.0, 900.)),
            )
        }),
        position: WindowPosition::Center,
        mode: WindowMode::Normal,
    };
    let Some(saved) = saved else {
        return centered();
    };
    if saved.content.width.0.round() < MIN_SIZE.width.0
        || saved.content.height.0.round() < MIN_SIZE.height.0
    {
        return centered();
    }
    let target = screens.iter().find(|d| d.id.0 == saved.display);
    let Some(screen) = target.or(primary) else {
        return centered();
    };
    let area = screen.visible_bounds;
    // open_at also fits the visible frame inside the work area.
    let content = size(
        saved.content.width.min(area.size.width),
        saved.content.height.min(area.size.height),
    );
    let at = |start: Points, offset: Points, room: Points, length: Points| {
        start + offset.max(px(0.)).min(room - length)
    };
    let position = if target.is_some() {
        WindowPosition::At(point(
            at(
                area.origin.x,
                saved.offset.x,
                area.size.width,
                content.width,
            ),
            at(
                area.origin.y,
                saved.offset.y,
                area.size.height,
                content.height,
            ),
        ))
    } else {
        WindowPosition::Center
    };
    Launch {
        content,
        position,
        mode: saved.mode,
    }
}

fn snapshot(state: WindowState, screen: &Display, previous: Option<Saved>) -> Option<Saved> {
    if state.minimized {
        return None;
    }
    if state.mode == WindowMode::Normal {
        return Some(Saved::new(
            screen,
            state.bounds.origin,
            state.content_bounds.size,
            state.mode,
        ));
    }
    // Maximize and full screen change the visible rectangle. Keep the
    // normal client size for the Restore button, even across restarts.
    let mut saved = previous.or_else(|| legacy(state.placement, std::slice::from_ref(screen)))?;
    saved.display = screen.id.0;
    saved.mode = state.mode;
    Some(saved)
}

pub(super) fn remember(window: desktop::WindowRef, windowed_mode: Stored<WindowMode>) {
    let last = std::cell::Cell::new(Saved::read());
    let limited = std::cell::Cell::new(true);
    effect(move || {
        let Some(state) = window.state() else { return };
        // F11 enters full screen natively, bypassing the toolbar. Follow the
        // actual window from its first report, including a maximized launch.
        if !state.minimized && state.mode != WindowMode::FullScreen {
            windowed_mode.replace(state.mode);
        }
        // Windows uses the thicker maximized frame to enforce minimum
        // tracking height during Restore. Apply the minimum only to the
        // normal frame so restoring a small window doesn't add a border.
        let normal = state.mode == WindowMode::Normal;
        if !state.minimized && limited.replace(normal) != normal {
            let mut attrs = WindowAttributes::default();
            attrs.min_size = Some(normal.then_some(MIN_SIZE));
            window.set(attrs);
        }
        let Some(screen) = state.display.and_then(desktop::display) else {
            return;
        };
        if let Some(saved) = snapshot(state, &screen, last.get())
            && last.get() != Some(saved)
            && let Ok(raw) = serde_json::to_string(&saved)
            && Storage::set_item(KEY, raw).is_ok()
        {
            last.set(Some(saved));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::desktop::DisplayId;

    fn monitor(id: u64, x: f32, width: f32, height: f32) -> Display {
        let work = Bounds::new(point(px(x), px(32.)), size(px(width), px(height)));
        Display::new(DisplayId(id), work, work, id == 1)
    }

    #[test]
    fn fresh_window_centers_with_room_for_the_desktop() {
        for (w, h) in [(1024., 640.), (1366., 720.), (3840., 2100.)] {
            let launch = opening(&[monitor(1, 0., w, h)], None);
            assert_eq!(launch.position, WindowPosition::Center);
            assert_eq!(launch.mode, WindowMode::Normal);
            assert!((580.0..w).contains(&launch.content.width.0));
            assert!((370.0..h).contains(&launch.content.height.0));
        }
    }

    #[test]
    fn position_follows_the_screen_and_falls_back_if_disconnected() {
        let main = monitor(1, 0., 1920., 1032.);
        let side = monitor(2, -1440., 1440., 900.);
        let content = size(px(850.), px(610.));
        let saved = Saved::new(
            &side,
            point(px(-1340.), px(112.)),
            content,
            WindowMode::Normal,
        );
        let moved = monitor(2, 1920., 1440., 900.);
        let launch = opening(&[main.clone(), moved], Some(saved));
        assert_eq!(
            launch.position,
            WindowPosition::At(point(px(2020.), px(112.)))
        );
        assert_eq!(launch.content, content);
        let disconnected = opening(&[main], Some(saved));
        assert_eq!(disconnected.position, WindowPosition::Center);
        assert_eq!(disconnected.content, content);
    }

    #[test]
    fn smaller_work_area_keeps_window_reachable() {
        let large = monitor(1, 0., 1920., 1032.);
        let smaller = monitor(1, 0., 1024., 700.);
        let saved = Saved::new(
            &large,
            point(px(950.), px(230.)),
            size(px(910.), px(780.)),
            WindowMode::Normal,
        );
        let launch = opening(&[smaller], Some(saved));
        assert_eq!(launch.content, size(px(910.), px(700.)));
        assert_eq!(
            launch.position,
            WindowPosition::At(point(px(114.), px(32.)))
        );
    }

    #[test]
    fn maximized_and_minimized_windows_preserve_normal_size() {
        let screen = monitor(1, 0., 1920., 1032.);
        let frame = Bounds::new(point(px(140.), px(185.)), size(px(902.), px(602.)));
        let placement = WindowPlacement::new(WindowMode::Normal, frame);
        let mut state = WindowState::new(frame, placement);
        state.content_bounds.size = size(px(900.), px(600.));
        let normal = snapshot(state, &screen, None).unwrap();
        state.mode = WindowMode::Maximized;
        state.content_bounds = screen.visible_bounds;
        let full = snapshot(state, &screen, Some(normal)).unwrap();
        assert_eq!(full.mode, WindowMode::Maximized);
        assert_eq!(full.content, normal.content);
        assert_eq!(full.offset, normal.offset);
        state.minimized = true;
        assert!(snapshot(state, &screen, Some(full)).is_none());
    }

    #[test]
    fn earlier_frames_use_the_matching_monitors_scale_once() {
        let mut side = monitor(2, 1920., 1440., 900.);
        side.scale_factor = 1.25;
        let frame = Bounds::new(point(px(1970.), px(90.)), size(px(782.4), px(556.8)));
        let placement = WindowPlacement::new(WindowMode::Normal, frame);
        let screens = [monitor(1, 0., 1920., 1032.), side];
        let launch = opening(&screens, legacy(placement, &screens));
        assert_eq!(launch.position, WindowPosition::At(frame.origin));
        assert_eq!((launch.content.width.0 * 1.25).round(), 976.);
        assert_eq!((launch.content.height.0 * 1.25).round(), 694.);
    }
}
