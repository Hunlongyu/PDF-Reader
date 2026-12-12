//! Shared geometry for reader-owned dialogs and flyouts.
use super::*;
use nsh_core::element::{Text, modal};

pub(super) const RADIUS: f32 = 6.;
pub(super) const CONTROL_RADIUS: f32 = 4.;
pub(super) const SCRIM: u32 = 0x070b1766;
pub(super) const INSET: f32 = 20.;
pub(super) const HEADER_HEIGHT: f32 = 52.;
pub(super) const RULE: AdaptiveColor = AdaptiveColor::rgb(0xe6e9ef, 0x393d46);

// Native caption buttons are painted above the NSH modal.
const TOP: f32 = tab_layout::STRIP_HEIGHT + 6.;
const BOTTOM: f32 = 12.;

fn bottom_space(height: f32, panel: f32) -> f32 {
    (height - panel - TOP).clamp(BOTTOM, TOP)
}

pub(super) fn available_height() -> f32 {
    window().height.0 - TOP - BOTTOM
}

pub(super) fn surface() -> View {
    view()
        .bg(BAR)
        .rounded(px(RADIUS))
        .border_1()
        .border_color(LINE)
        .shadow_lg()
        .window_drag(false)
}

pub(super) fn menu(width: f32) -> View {
    surface()
        .role(AccessibilityRole::Menu)
        .w(px(width))
        .p(px(5.))
        .on_press(|| {})
}

pub(super) fn menu_item(focused: Signal<Option<usize>>, index: usize) -> View {
    row()
        .h(px(36.))
        .px(px(10.))
        .rounded(px(CONTROL_RADIUS))
        .cursor_pointer()
        .role(AccessibilityRole::Menuitem)
        .bg(move || {
            if focused.get() == Some(index) {
                HOVER
            } else {
                CLEAR
            }
        })
        .active(|s| s.bg(PRESSED))
        .on_mouse_enter(move |_: &MouseEvent| focused.set(Some(index)))
        .on_mouse_leave(move |_: &MouseEvent| focused.set(None))
}

pub(super) fn heading(title: impl IntoReactive<SharedString>) -> Text {
    text(title)
        .text_size(px(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(INK)
}

pub(super) fn header(title: impl IntoReactive<SharedString>) -> View {
    row()
        .flex_none()
        .h(px(HEADER_HEIGHT))
        .pl(px(INSET))
        .pr(px(12.))
        .gap(px(4.))
        .child(heading(title).flex_1())
}

pub(super) fn icon_button(
    glyph: Icon,
    label: impl IntoReactive<SharedString> + Copy,
    press: impl Fn() + 'static,
) -> View {
    action(label, press)
        .rounded(px(CONTROL_RADIUS))
        .child(icon(glyph, 18., INK))
}

pub(super) fn command(
    title: &'static str,
    color: AdaptiveColor,
    press: impl Fn() + 'static,
) -> View {
    row()
        .flex_none()
        .h(px(32.))
        .px(px(13.))
        .justify_center()
        .rounded(px(CONTROL_RADIUS))
        .cursor_pointer()
        .role(AccessibilityRole::Button)
        .label(move || t!(title))
        .focus_visible(|s| s.inset_ring(px(2.)).inset_ring_color(ACCENT))
        .on_press(press)
        .child(
            text(move || t!(title))
                .text_size(px(BODY))
                .text_color(color),
        )
}

pub(super) fn dialog(
    title: &'static str,
    height: f32,
    close: impl Fn() + Copy + 'static,
    panel: View,
) -> Dialog {
    modal()
        .role(AccessibilityRole::Dialog)
        .label(move || t!(title))
        .animation(ModalAnimation::None)
        .auto_focus(false)
        .on_cancel(close)
        .child(
            view()
                .flex_1()
                .px(px(16.))
                .pt(px(TOP))
                .pb(move || px(bottom_space(window().height.0, height)))
                .items_center()
                .justify_center()
                .child(
                    view()
                        .absolute()
                        .inset(px(0.))
                        .bg(rgba(SCRIM))
                        .window_drag(false)
                        .focusable(false)
                        .on_press(close),
                )
                .child(
                    panel
                        .w_full()
                        .h_full()
                        .max_h(px(height))
                        .overflow_hidden()
                        .focusable(false),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialogs_clear_caption_buttons_and_center_when_space_permits() {
        for limit in [properties::PANEL_HEIGHT, settings::PANEL_HEIGHT] {
            for height in [368., 436., 518., 530., 552., 720., 1200.] {
                let bottom = bottom_space(height, limit);
                let panel = (height - TOP - bottom).min(limit);
                let y = TOP + (height - TOP - bottom - panel) / 2.;
                assert!(y > tab_layout::STRIP_HEIGHT && height - y - panel >= BOTTOM);
                assert!(panel >= 310.);
                if height >= limit + 2. * TOP {
                    assert_eq!(y, (height - panel) / 2.);
                }
            }
        }
    }
}
