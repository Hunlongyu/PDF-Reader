//! The GTK widget accepts document input only. NSH's capture controller
//! handles the window shortcuts, context menu and back/forward buttons.
use super::{Cursor, Dc, Point, Value, Viewport};
use nsh_platform_linux::{
    ComponentContext as NativeContext, NativeComponent,
    gtk4::{self as gtk, gdk, glib, prelude::*},
};
use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

struct Redraw {
    area: glib::SendWeakRef<gtk::DrawingArea>,
    queued: AtomicBool,
}

#[derive(Clone)]
pub(crate) struct ComponentContext {
    native: NativeContext,
    redraw: Arc<Redraw>,
}

impl ComponentContext {
    pub(super) fn emit(&self, name: &str, data: Value) {
        self.native.emit(name, data);
    }

    // Workers can finish several tiles at once. Always defer invalidation
    // to GTK's main loop, even if requested during the current snapshot.
    pub(super) fn redraw(&self) {
        if self.redraw.queued.swap(true, Ordering::AcqRel) {
            return;
        }
        let redraw = self.redraw.clone();
        glib::idle_add_full(glib::Priority::HIGH_IDLE, move || {
            redraw.queued.store(false, Ordering::Release);
            if let Some(area) = redraw.area.upgrade() {
                area.queue_draw();
            }
            glib::ControlFlow::Break
        });
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum PointerKind {
    Down,
    Move,
    Up,
    Leave,
    Cancel,
}

pub(super) struct Pointer {
    pub kind: PointerKind,
    pub x: f32,
    pub y: f32,
    pub clicks: i32,
    pub ctrl: bool,
    pub alt: bool,
}

#[derive(Default)]
pub(super) struct Wheel {
    pub x: f32,
    pub y: f32,
    pub dx: f32,
    pub dy: f32,
    pub notches_y: f32,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub precise: bool,
}

impl Wheel {
    fn scroll((x, y): Point, dx: f32, dy: f32, precise: bool, state: gdk::ModifierType) -> Self {
        // Surface units are logical pixels. A physical wheel reports
        // notches, including fractional steps on high-resolution mice.
        let unit = if precise { 1. } else { 90. };
        Self {
            x,
            y,
            dx: dx * unit,
            dy: dy * unit,
            notches_y: if precise { dy / 100. } else { dy },
            ctrl: state.contains(gdk::ModifierType::CONTROL_MASK),
            alt: state.contains(gdk::ModifierType::ALT_MASK),
            shift: state.contains(gdk::ModifierType::SHIFT_MASK),
            precise,
        }
    }

    fn pinch((x, y): Point, previous: f64, scale: f64) -> Self {
        // GTK gives cumulative scale, but the reader applies each delta.
        Self {
            x,
            y,
            notches_y: -((scale / previous) as f32).log(1.15),
            ctrl: true,
            precise: true,
            ..Self::default()
        }
    }
}

struct ReaderView {
    viewport: Viewport,
    cursor: Cell<Option<&'static str>>,
}

impl ReaderView {
    fn cursor_name(&self) -> Option<&'static str> {
        let reader = self.viewport.reader.borrow();
        if reader.tabs.current().is_none() || reader.mouse == (-1., -1.) {
            None
        } else {
            Some(match reader.cursor(reader.mouse) {
                Cursor::Pointer => "pointer",
                Cursor::Text => "text",
                #[cfg(feature = "pro")]
                Cursor::Crosshair => "crosshair",
                Cursor::Auto | Cursor::Grab => "grab",
                Cursor::Grabbing => "grabbing",
                Cursor::EwResize => "ew-resize",
                _ => "default",
            })
        }
    }

    fn update_cursor(&self) {
        let name = self.cursor_name();
        if self.cursor.replace(name) == name {
            return;
        }
        let area = self.viewport.reader.borrow().cx.redraw.area.upgrade();
        if let Some(area) = area {
            area.set_cursor_from_name(name);
        }
    }

    fn pointer(&self, kind: PointerKind, x: f64, y: f64, clicks: i32, state: gdk::ModifierType) {
        if self.viewport.reader.borrow().tabs.current().is_none() {
            return;
        }
        self.viewport.handle_pointer(&Pointer {
            x: x as f32,
            y: y as f32,
            kind,
            clicks,
            ctrl: state.contains(gdk::ModifierType::CONTROL_MASK),
            alt: state.contains(gdk::ModifierType::ALT_MASK),
        });
        self.update_cursor();
    }

    fn install_pointer(self: &Rc<Self>, area: &gtk::DrawingArea) {
        let motion = gtk::EventControllerMotion::new();
        let view = self.clone();
        motion.connect_enter(move |c, x, y| {
            view.pointer(PointerKind::Move, x, y, 0, c.current_event_state());
        });
        let view = self.clone();
        motion.connect_motion(move |c, x, y| {
            view.pointer(PointerKind::Move, x, y, 0, c.current_event_state());
        });
        let view = self.clone();
        motion.connect_leave(move |c| {
            view.pointer(PointerKind::Leave, -1., -1., 0, c.current_event_state());
        });
        area.add_controller(motion);

        let click = gtk::GestureClick::new();
        click.set_button(gdk::BUTTON_PRIMARY);
        let view = self.clone();
        click.connect_pressed(move |c, count, x, y| {
            if view
                .viewport
                .reader
                .borrow()
                .columns()
                .translation_at(x as f32)
            {
                return;
            }
            if let Some(widget) = c.widget() {
                widget.grab_focus();
            }
            view.pointer(PointerKind::Down, x, y, count, c.current_event_state());
        });
        // Mouse motion is already handled above. A touch sequence reports
        // its coordinates on the gesture instead.
        let view = self.clone();
        click.connect_update(move |c, sequence| {
            if sequence.is_some()
                && let Some((x, y)) = c.point(sequence)
            {
                view.pointer(PointerKind::Move, x, y, 0, c.current_event_state());
            }
        });
        let view = self.clone();
        click.connect_released(move |c, _, x, y| {
            view.pointer(PointerKind::Up, x, y, 0, c.current_event_state());
        });
        // GTK stops counting clicks at the drag threshold. Only a real
        // sequence cancellation should end a selection before release.
        let view = self.clone();
        click.connect_cancel(move |c, _| {
            view.pointer(PointerKind::Cancel, -1., -1., 0, c.current_event_state());
        });
        area.add_controller(click);
    }

    fn anchor(&self) -> Option<Point> {
        let reader = self.viewport.reader.borrow();
        reader.tabs.current()?;
        // Scroll and touchpad pinch events have no position in GTK 4.
        Some(if reader.mouse == (-1., -1.) {
            (
                (reader.columns().document_end() + reader.rail()) / 2.,
                reader.size.1 / 2.,
            )
        } else {
            reader.mouse
        })
    }

    fn install_scroll(self: &Rc<Self>, area: &gtk::DrawingArea) {
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        let view = self.clone();
        scroll.connect_scroll(move |c, dx, dy| {
            let Some(anchor) = view.anchor() else {
                return glib::Propagation::Proceed;
            };
            let handled = view.viewport.handle_wheel(&Wheel::scroll(
                anchor,
                dx as f32,
                dy as f32,
                c.unit() == gdk::ScrollUnit::Surface,
                c.current_event_state(),
            ));
            if handled {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        area.add_controller(scroll);

        let zoom = gtk::GestureZoom::new();
        let last = Rc::new(Cell::new(1.));
        let initial = last.clone();
        zoom.connect_begin(move |c, _| {
            initial.set(1.);
            c.set_state(gtk::EventSequenceState::Claimed);
        });
        let view = self.clone();
        zoom.connect_scale_changed(move |c, scale| {
            if !scale.is_finite() || scale <= 0. {
                return;
            }
            let Some(mut anchor) = view.anchor() else {
                return;
            };
            if c.current_event()
                .is_some_and(|event| event.event_type() == gdk::EventType::TouchUpdate)
                && let Some((x, y)) = c.bounding_box_center()
            {
                anchor = (x as f32, y as f32);
            }
            view.viewport
                .handle_wheel(&Wheel::pinch(anchor, last.replace(scale), scale));
        });
        area.add_controller(zoom);
    }
}

pub(crate) struct Component {
    area: gtk::DrawingArea,
    view: Rc<ReaderView>,
}

impl Component {
    pub(crate) fn new(native: NativeContext) -> Self {
        let area = gtk::DrawingArea::new();
        area.set_focusable(true);
        let view = Rc::new(ReaderView {
            viewport: Viewport::new(ComponentContext {
                native,
                redraw: Arc::new(Redraw {
                    area: area.downgrade().into(),
                    queued: AtomicBool::new(false),
                }),
            }),
            cursor: Cell::new(None),
        });
        view.install_pointer(&area);
        view.install_scroll(&area);
        let drawing = view.clone();
        area.set_draw_func(move |area, context, width, height| {
            // A GTK snapshot may use a Cairo recording surface with a
            // device scale of one even on a fractional-scale display.
            let scale = area
                .native()
                .and_then(|n| n.surface())
                .map_or_else(|| area.scale_factor() as f32, |s| s.scale() as f32);
            drawing
                .viewport
                .render(&Dc { context, scale }, (width as f32, height as f32));
            // A tile may add a link under a stationary pointer. GTK widget
            // properties must be changed outside the snapshot callback.
            if drawing.cursor.get() != drawing.cursor_name() {
                let view = Rc::downgrade(&drawing);
                glib::idle_add_local_once(move || {
                    if let Some(view) = view.upgrade() {
                        view.update_cursor();
                    }
                });
            }
        });
        Self { area, view }
    }
}

impl NativeComponent for Component {
    fn widget(&self) -> gtk::Widget {
        self.area.clone().upcast()
    }

    fn set_prop(&mut self, name: &str, value: Option<&Value>) {
        self.view.viewport.apply_prop(name, value);
        if name == "altPan" {
            self.view.update_cursor();
        }
    }

    fn command(&mut self, name: &str, args: &Value) {
        self.view.viewport.run_command(name, args);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_keeps_fractional_steps_and_touchpad_pixels() {
        let mouse = Wheel::scroll((4., 5.), 0., -0.5, false, gdk::ModifierType::CONTROL_MASK);
        assert_eq!((mouse.dy, mouse.notches_y), (-45., -0.5));
        assert!(mouse.ctrl && !mouse.precise);
        let pad = Wheel::scroll((1., 2.), 3., -10., true, gdk::ModifierType::SHIFT_MASK);
        assert_eq!((pad.dx, pad.dy, pad.notches_y), (3., -10., -0.1));
        assert!(pad.shift && pad.precise);
    }

    #[test]
    fn pinch_applies_the_change_since_the_previous_frame() {
        let wheel = Wheel::pinch((10., 12.), 1.25, 1.5);
        assert_eq!((wheel.x, wheel.y), (10., 12.));
        assert!((1.15_f32.powf(-wheel.notches_y) - 1.2).abs() < 1e-5);
    }
}
