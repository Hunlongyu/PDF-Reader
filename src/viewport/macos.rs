//! AppKit hosts one NSView for the document and its sidebar. NSH owns the
//! surrounding controls, menu positioning and keyboard shortcuts.
use super::{Cursor, Point, Value, Viewport};
use dispatch2::{DispatchQueue, MainThreadBound};
use nsh_platform_macos::{
    ComponentContext as NativeContext, NativeComponent,
    objc2::{
        AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
        rc::{Retained, Weak},
    },
    objc2_app_kit::{
        NSApplication, NSCursor, NSEvent, NSEventModifierFlags as Flags, NSEventType,
        NSGraphicsContext, NSResponder, NSTrackingArea, NSTrackingAreaOptions, NSView,
        NSViewLayerContentsRedrawPolicy,
    },
    objc2_foundation::{NSObject, NSObjectProtocol, NSPoint, NSRect},
};
use std::{
    cell::OnceCell,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

// PDFium replies can arrive off the UI thread or during drawRect:. Schedule
// the next frame on the main queue, and never keep a detached view alive.
struct Redraw {
    view: MainThreadBound<OnceCell<Weak<NSView>>>,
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

    pub(super) fn redraw(&self) {
        if self.redraw.queued.swap(true, Ordering::AcqRel) {
            return;
        }
        let redraw = self.redraw.clone();
        DispatchQueue::main().exec_async(move || {
            let mtm = MainThreadMarker::new().expect("main queue");
            redraw.queued.store(false, Ordering::Release);
            if let Some(view) = redraw.view.get(mtm).get().and_then(Weak::load) {
                view.setNeedsDisplay(true);
            }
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
    pub x: f32,
    pub y: f32,
    pub kind: PointerKind,
    pub clicks: isize,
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
    fn scroll((x, y): Point, dx: f32, dy: f32, precise: bool, flags: Flags) -> Self {
        // AppKit reports motion of the content, in points for trackpads and
        // lines for mice. The shared reader expects changes in scroll offset.
        let unit = if precise { 1. } else { 10. };
        Self {
            x,
            y,
            dx: -dx * unit,
            dy: -dy * unit,
            notches_y: if precise { -dy / 100. } else { -dy },
            ctrl: flags.intersects(Flags::Command | Flags::Control),
            alt: flags.contains(Flags::Option),
            shift: flags.contains(Flags::Shift),
            precise,
        }
    }

    fn pinch((x, y): Point, delta: f32) -> Self {
        // The same anchored zoom as a wheel, with a continuous scale.
        Self {
            x,
            y,
            notches_y: -(1. + delta).max(0.01).log(1.15),
            ctrl: true,
            precise: true,
            ..Self::default()
        }
    }
}

define_class!(
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Viewport]
    #[name = "PDFReaderViewport"]
    struct ReaderView;

    unsafe impl NSObjectProtocol for ReaderView {}

    impl ReaderView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        // A document press ends edits in the toolbar and starts a selection
        // or a pan. Normal key events continue up the NSH responder chain.
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn mouse_down_can_move_window(&self) -> bool {
            false
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            if let Some(context) = NSGraphicsContext::currentContext() {
                let size = self.bounds().size;
                self.ivars().render(&context.CGContext(), (size.width as f32, size.height as f32));
            }
        }

        #[unsafe(method(viewDidChangeBackingProperties))]
        fn backing_changed(&self) {
            // SAFETY: forward NSView's notification when switching displays.
            unsafe { msg_send![super(self), viewDidChangeBackingProperties] }
            self.setNeedsDisplay(true);
        }

        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> Option<Retained<NSView>> {
            let x = (point.x - self.frame().origin.x) as f32;
            if self.takes_event() && !self.ivars().reader.borrow().columns().translation_at(x) {
                // SAFETY: NSView expects a point in its superview's coordinates.
                unsafe { msg_send![super(self), hitTest: point] }
            } else {
                None
            }
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, e: &NSEvent) {
            self.pointer(e, PointerKind::Down);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, e: &NSEvent) {
            self.pointer(e, PointerKind::Move);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, e: &NSEvent) {
            self.pointer(e, PointerKind::Up);
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, e: &NSEvent) {
            self.pointer(e, PointerKind::Move);
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, e: &NSEvent) {
            self.pointer(e, PointerKind::Move);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, e: &NSEvent) {
            self.pointer(e, PointerKind::Leave);
        }

        #[unsafe(method(cancelOperation:))]
        fn cancel(&self, _sender: Option<&NSObject>) {
            self.ivars().handle_pointer(&Pointer {
                x: -1., y: -1., kind: PointerKind::Cancel, clicks: 0, ctrl: false, alt: false,
            });
        }

        #[unsafe(method(cursorUpdate:))]
        fn cursor_update(&self, e: &NSEvent) {
            self.update_cursor(self.point(e));
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll(&self, e: &NSEvent) {
            self.ivars().handle_wheel(&Wheel::scroll(
                self.point(e),
                e.scrollingDeltaX() as f32,
                e.scrollingDeltaY() as f32,
                e.hasPreciseScrollingDeltas(),
                e.modifierFlags(),
            ));
        }

        #[unsafe(method(magnifyWithEvent:))]
        fn magnify(&self, e: &NSEvent) {
            self.ivars().handle_wheel(&Wheel::pinch(self.point(e), e.magnification() as f32));
        }
    }
);

impl ReaderView {
    // Let NSH handle the home page, the context menu (including
    // Control-click) and the back/forward buttons.
    fn takes_event(&self) -> bool {
        if self.ivars().reader.borrow().tabs.current().is_none() {
            return false;
        }
        let Some(e) = NSApplication::sharedApplication(self.mtm()).currentEvent() else {
            return true;
        };
        match e.r#type() {
            NSEventType::RightMouseDown
            | NSEventType::RightMouseUp
            | NSEventType::OtherMouseDown
            | NSEventType::OtherMouseUp => false,
            NSEventType::LeftMouseDown => !e.modifierFlags().contains(Flags::Control),
            _ => true,
        }
    }

    fn point(&self, e: &NSEvent) -> Point {
        let p = self.convertPoint_fromView(e.locationInWindow(), None);
        (p.x as f32, p.y as f32)
    }

    fn pointer(&self, e: &NSEvent, kind: PointerKind) {
        let (x, y) = self.point(e);
        let flags = e.modifierFlags();
        self.ivars().handle_pointer(&Pointer {
            x,
            y,
            kind,
            clicks: if kind == PointerKind::Down {
                e.clickCount()
            } else {
                0
            },
            alt: flags.contains(Flags::Option),
            ctrl: flags.contains(Flags::Control),
        });
        if kind != PointerKind::Leave {
            self.update_cursor((x, y));
        }
    }

    fn update_cursor(&self, point: Point) {
        let reader = self.ivars().reader.borrow();
        if reader.tabs.current().is_none() {
            return;
        }
        let cursor = match reader.cursor(point) {
            Cursor::Pointer => NSCursor::pointingHandCursor(),
            Cursor::Text => NSCursor::IBeamCursor(),
            #[cfg(feature = "pro")]
            Cursor::Crosshair => NSCursor::crosshairCursor(),
            Cursor::Auto | Cursor::Grab => NSCursor::openHandCursor(),
            Cursor::Grabbing => NSCursor::closedHandCursor(),
            #[allow(deprecated)]
            Cursor::EwResize => NSCursor::resizeLeftRightCursor(),
            _ => NSCursor::arrowCursor(),
        };
        if NSCursor::currentCursor() != cursor {
            cursor.set();
        }
    }
}

pub(crate) struct Component(Retained<ReaderView>);

impl Component {
    pub(crate) fn new(native: NativeContext) -> Self {
        let mtm = MainThreadMarker::new().expect("NSH mounts native views on the main thread");
        let redraw = Arc::new(Redraw {
            view: MainThreadBound::new(OnceCell::new(), mtm),
            queued: AtomicBool::new(false),
        });
        let viewport = Viewport::new(ComponentContext {
            native,
            redraw: redraw.clone(),
        });
        let view = mtm.alloc::<ReaderView>().set_ivars(viewport);
        // SAFETY: the subclass ivars are installed before NSView initialization.
        let view: Retained<ReaderView> =
            unsafe { msg_send![super(view), initWithFrame: NSRect::ZERO] };
        redraw.view.get(mtm).get_or_init(|| Weak::new(&view));
        view.setWantsLayer(true);
        view.setLayerContentsRedrawPolicy(NSViewLayerContentsRedrawPolicy::DuringViewResize);
        let tracking = NSTrackingAreaOptions::MouseMoved
            | NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::CursorUpdate
            | NSTrackingAreaOptions::ActiveInKeyWindow
            | NSTrackingAreaOptions::InVisibleRect;
        // SAFETY: the owning view keeps its tracking area for its lifetime.
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::ZERO,
                tracking,
                Some(&view),
                None,
            )
        };
        view.addTrackingArea(&area);
        Self(view)
    }
}

impl NativeComponent for Component {
    fn view(&self) -> Retained<NSView> {
        Retained::into_super(self.0.clone())
    }

    fn set_prop(&mut self, name: &str, value: Option<&Value>) {
        self.0.ivars().apply_prop(name, value);
    }

    fn command(&mut self, name: &str, args: &Value) {
        self.0.ivars().run_command(name, args);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_converts_lines_and_points_without_losing_direction() {
        let mouse = Wheel::scroll((3., 4.), 1., -2., false, Flags::Command);
        assert_eq!((mouse.dx, mouse.dy, mouse.notches_y), (-10., 20., 2.));
        assert!(mouse.ctrl && !mouse.precise);
        let touch = Wheel::scroll((3., 4.), -4., 12., true, Flags::empty());
        assert_eq!((touch.dx, touch.dy), (4., -12.));
        assert!(touch.precise && !touch.ctrl);
    }

    #[test]
    fn pinch_preserves_pointer_and_relative_scale() {
        let wheel = Wheel::pinch((170., 80.), 0.25);
        assert_eq!((wheel.x, wheel.y), (170., 80.));
        assert!((1.15_f32.powf(-wheel.notches_y) - 1.25).abs() < 1e-5);
        assert!(wheel.ctrl && wheel.precise);
    }
}
