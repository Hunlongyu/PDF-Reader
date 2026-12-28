//! Native text fields sit above the canvas so IME, clipboard and focus
//! behave identically in the outline and document search bars.
use super::*;

impl Ui {
    pub(super) fn filter_outline(self, query: &str) {
        self.outline_query.set(query.to_owned());
        self.viewport.command("filterOutline", json!(query));
    }
}

pub(super) fn outline_hint(ui: Ui) -> View {
    let anchor = view().absolute().pointer_events(PointerEvents::None);
    let Some((title, y)) = ui.outline_hint.get() else {
        return anchor;
    };
    // The timer belongs to this row and is disposed when the hover changes.
    let target = element_ref();
    let show = signal(false);
    set_timeout(Duration::from_millis(400), move || show.set(true));
    anchor
        .element_ref(&target)
        .left(move || px(ui.state.with(|s| s.rail_width as f32)))
        .top(px(y))
        .size(px(1.))
        .child(when(show, move || {
            overlay()
                .anchor(&target)
                .placement(Placement::Right)
                .offset(px(6.))
                .margin(px(8.))
                .pointer_events(PointerEvents::None)
                .child(hint(title.clone()).max_w(px(420.)))
        }))
}

pub(super) fn outline(ui: Ui) -> View {
    let clear = move || {
        ui.filter_outline("");
        ui.outline_ref.focus();
    };
    row()
        .absolute()
        .top(px(crate::viewport::HEAD))
        .left(px(0.))
        .w(move || px(ui.state.with(|s| s.rail_width as f32)))
        .h(px(crate::viewport::FILTER_HEIGHT))
        .px(px(9.))
        .gap(px(4.))
        .child(
            row()
                .flex_1()
                .min_w(px(0.))
                .h(px(32.))
                .pl(px(9.))
                .pr(px(4.))
                .gap(px(5.))
                .rounded(px(9.))
                .bg(CHROME)
                .on_press(move || ui.outline_ref.focus())
                .child(icon(Icon::Search, 16., SUBTLE))
                .child(
                    input()
                        .element_ref(&ui.outline_ref)
                        .on_focus(move || ui.outline_focused.set(true))
                        .on_blur(move || ui.outline_focused.set(false))
                        .flex_1()
                        .min_w(px(0.))
                        .h(px(28.))
                        .bg(CHROME)
                        .text_size(px(CONTROL))
                        .text_color(INK)
                        .placeholder(|| t!("outline.search"))
                        .label(|| t!("outline.search"))
                        .value(ui.outline_query)
                        .submit_behavior(SubmitBehavior::Submit)
                        .on_change(move |s: &str| ui.filter_outline(s))
                        .on_submit(move |_: &str| ui.send("openMatch")),
                )
                .child(when(
                    move || !ui.outline_query.with(String::is_empty),
                    move || {
                        action(|| t!("outline.clear"), clear)
                            .size(px(24.))
                            .child(icon(Icon::Close, 14., SUBTLE))
                    },
                )),
        )
        .child(when(
            move || ui.state.with(|s| s.outline_folding.is_some()),
            move || {
                let expand = move || ui.state.with(|s| s.outline_folding == Some(true));
                action(
                    move || {
                        if expand() {
                            t!("outline.expand")
                        } else {
                            t!("outline.collapse")
                        }
                    },
                    move || ui.send("foldOutline"),
                )
                .child(
                    when(expand, || icon(Icon::Expand, 18., SUBTLE))
                        .otherwise(|| icon(Icon::Collapse, 18., SUBTLE)),
                )
            },
        ))
}

pub(super) fn option(ui: Ui, flag: Signal<bool>, label: &'static str, short: &'static str) -> View {
    let color = move || if flag.get() { ACCENT } else { SUBTLE };
    action(
        move || t!(label),
        move || {
            flag.set(!flag.get());
            ui.submit_search();
            ui.find_ref.focus();
        },
    )
    .size(move || px(control_size(ui)))
    .bg(move || if flag.get() { TINT } else { CLEAR })
    .child(text(short).text_color(color).text_size(px(14.)))
    .child(when(
        move || short == "ab",
        move || {
            view()
                .absolute()
                .bottom(move || px((control_size(ui) - 18.) / 2.))
                .w(px(16.))
                .h(px(1.4))
                .bg(color)
        },
    ))
}

pub(super) fn find_width(ui: Ui) -> f32 {
    let available = window().width.0
        - ui.state.with(|s| (s.rail_width + s.panel_width) as f32)
        - crate::viewport::SCROLL_TRACK
        - 10.;
    available.clamp(324., if cfg!(feature = "pro") { 510. } else { 470. })
}

pub(super) fn control_size(ui: Ui) -> f32 {
    let controls = if cfg!(feature = "pro") { 8. } else { 7. };
    ((find_width(ui) - 130.) / controls).clamp(26., 34.)
}
