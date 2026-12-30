//! Window chrome. The passive decorations never participate in hit testing.
use super::{
    tab_layout::{HOVER_HEIGHT, INSET_X, INSET_Y, START, STRIP_HEIGHT, TabDrag, TabLayout},
    *,
};

const STRIP_HOVER: AdaptiveColor = AdaptiveColor::rgb(0xf7f8fb, 0x333844);
const SEPARATOR: AdaptiveColor = AdaptiveColor::rgb(0xb7bfcd, 0x535966);
const TIP: AdaptiveColor = AdaptiveColor::rgb(0x252830, 0x111318);
const RIGHT: f32 = 78.; // Plus button, gaps and a strip for dragging.
const RADIUS: f32 = 10.;
const SHOULDER: f32 = 12.;

impl Ui {
    pub(super) fn toggle_tabs(self) {
        if self.password.with(Option::is_some) {
            return;
        }
        self.settings.set(false);
        self.tab_context.set(None);
        self.reveal.set(true);
        self.tab_menu.set(!self.tab_menu.get());
    }
}

// Fill the two small concave corners with the toolbar color, then cut
// out the opposing quarter circles using the window frame color.
fn shoulder(left: bool) -> View {
    let base = view()
        .absolute()
        .bottom(px(0.))
        .size(px(SHOULDER))
        .pointer_events(PointerEvents::None)
        .bg(BAR);
    let cut = view().size_full().bg(CHROME);
    if left {
        base.left(px(-SHOULDER)).child(cut.rounded_br(px(SHOULDER)))
    } else {
        base.right(px(-SHOULDER))
            .child(cut.rounded_bl(px(SHOULDER)))
    }
}

// Keep both shapes on the same top edge and give each half of the gutter.
fn tab_shape() -> View {
    view()
        .absolute()
        .left(px(INSET_X))
        .right(px(INSET_X))
        .top(px(INSET_Y))
        .pointer_events(PointerEvents::None)
}

fn selected_shape() -> View {
    tab_shape()
        .bottom(px(0.))
        .bg(BAR)
        .rounded_t(px(RADIUS))
        .child(shoulder(true))
        .child(shoulder(false))
}

fn label_for(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && ext.eq_ignore_ascii_case("pdf") => stem,
        _ => name,
    }
}

pub(super) fn tab_hint(name: String) -> View {
    view()
        .bg(TIP)
        .rounded(px(popup::RADIUS))
        .max_w(px(344.))
        .px(px(13.))
        .py(px(10.))
        .shadow_md()
        .child(
            text(name)
                .number_of_lines(3)
                .text_size(px(BODY))
                .text_color(rgb(0xffffff)),
        )
}

fn draggable(title: View, ui: Ui, i: usize, layout: TabLayout) -> View {
    let drag = ui.tab_drag;
    // NSH resets the gesture origin on grant. Save the actual press point
    // before claiming, so fast drags and off-center grabs don't jump.
    let origin = stored(0.);
    title
        .claim_touches(TouchClaim::on_move().ask(move |r: &ClaimRequest| {
            let g = r.event.gesture;
            if g.active_touches == 1 && g.delta.x.0.abs() > 6. {
                origin.replace(g.origin.x.0 - desktop::title_bar().left.0);
                r.claim();
            }
        }))
        .keep_touches(true)
        .on_responder_grant(move |e: &ResponderEvent| {
            drag.set(Some(TabDrag {
                from: i,
                first: layout.first,
                origin: origin.get(),
                x: e.page.x.0 - desktop::title_bar().left.0,
            }));
        })
        .on_responder_move(move |e: &ResponderEvent| {
            if let Some(d) = drag.get_untracked() {
                drag.set(Some(TabDrag {
                    x: e.page.x.0 - desktop::title_bar().left.0,
                    ..d
                }));
            }
        })
        .on_responder_terminate(move |_: &ResponderEvent| drag.set(None))
        .on_responder_release(move |e: &ResponderEvent| {
            if let Some(mut d) = drag.get_untracked() {
                drag.set(None);
                d.x = e.page.x.0 - desktop::title_bar().left.0;
                let to = d.target(layout);
                if to != i {
                    ui.first_tab.replace(d.first);
                    ui.viewport.command("moveTab", json!([i, to]));
                }
            }
        })
}

fn tab(
    ui: Ui,
    i: usize,
    path: Option<&Path>,
    active: usize,
    layout: TabLayout,
    hovered: Signal<Option<usize>>,
    last: bool,
) -> View {
    let name = path.map(file_label).unwrap_or_else(|| t!("tabs.home"));
    let selected = i == active;
    let dragging = computed(move || ui.tab_drag.get().is_some_and(|d| d.from == i));
    let offset = computed(move || ui.tab_drag.get().map_or(Some(0.), |d| d.offset(layout, i)));
    let mut cell = row()
        .relative()
        .h(px(STRIP_HEIGHT))
        .w(px(layout.width))
        .flex_none()
        .window_drag(false)
        .translate_x(move || px(offset.get().unwrap_or(0.)))
        .opacity(move || f32::from(offset.get().is_some()))
        .z_index(move || {
            if dragging.get() {
                2
            } else {
                i32::from(!selected)
            }
        })
        .bg(move || if dragging.get() { CHROME } else { CLEAR })
        .on_context_menu(move |e: &ContextMenuEvent| tab_context::open(ui, i, e.page_position))
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(Some(i)))
        .on_mouse_leave(move |_: &MouseEvent| {
            if hovered.get_untracked() == Some(i) {
                hovered.set(None);
            }
        })
        .on_mouse_up(move |e: &MouseEvent| {
            if e.button == Some(MouseButton::Middle) {
                ui.viewport.command("close", json!(i));
            }
        });
    if selected {
        cell = cell.child(selected_shape());
    } else {
        // Let the hover pill cover the cutout of a neighboring shoulder.
        cell = cell.child(
            tab_shape()
                .h(px(HOVER_HEIGHT))
                .rounded(px(RADIUS))
                .bg(move || {
                    if dragging.get() {
                        BAR
                    } else if ui.tab_drag.get().is_none()
                        && (hovered.get() == Some(i) || tab_context::targets(ui, i))
                    {
                        STRIP_HOVER
                    } else {
                        CLEAR
                    }
                })
                .transition_colors()
                .duration(110.)
                .ease_out(),
        );
        if !last && i + 1 != active {
            cell = cell.child(
                view()
                    .absolute()
                    .right(px(-1.))
                    .top(px((STRIP_HEIGHT - 16.) / 2.))
                    .w(px(2.))
                    .h(px(16.))
                    .rounded_full()
                    .pointer_events(PointerEvents::None)
                    .bg(move || {
                        if ui.tab_drag.get().is_some()
                            || hovered.get().is_some_and(|j| j == i || j == i + 1)
                            || tab_context::targets(ui, i)
                            || tab_context::targets(ui, i + 1)
                        {
                            CLEAR
                        } else {
                            SEPARATOR
                        }
                    }),
            );
        }
    }
    let title = label_for(&name).to_owned();
    let close_label = t!("tabs.close_named", name = name);
    cell.child(
        row()
            .flex_1()
            .min_w(px(0.))
            .h(px(STRIP_HEIGHT))
            .pl(px(INSET_X + 8.))
            .gap(px(8.))
            .role(AccessibilityRole::Tab)
            .accessibility_state(AccessibilityState {
                selected,
                ..Default::default()
            })
            .label(name.clone())
            .tooltip(tab_hint(name))
            .rounded(px(RADIUS))
            .focus_visible(|s| s.inset_ring(px(2.)).inset_ring_color(ACCENT))
            .cursor(move || {
                if dragging.get() {
                    Cursor::Grabbing
                } else {
                    Cursor::Pointer
                }
            })
            .on_press(move || ui.viewport.command("tab", json!(i)))
            .when(layout.count > 1, |title| draggable(title, ui, i, layout))
            .child(if path.is_some() {
                icon(Icon::Document, 16., if selected { ACCENT } else { SUBTLE }).into_element()
            } else {
                logo().size(px(16.)).into_element()
            })
            .child(
                caption(title)
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .text_color(INK),
            ),
    )
    .child(
        action(
            || t!("tabs.close"),
            move || ui.viewport.command("close", json!(i)),
        )
        .label(close_label)
        .group()
        .size(px(24.))
        .mr(px(INSET_X + 3.))
        .hover(|s| s.bg(CLEAR))
        .active(|s| s.bg(CLEAR))
        .child(
            row()
                .size(px(16.))
                .rounded_full()
                .justify_center()
                .group_hover(|s| s.bg(PRESSED))
                .group_active(|s| s.bg(AdaptiveColor::rgb(0xc7cedb, 0x5b6475)))
                .child(icon(Icon::Close, 16., INK)),
        ),
    )
}

pub(super) fn strip(ui: Ui) -> View {
    let trigger = action(
        move || ui.key_hint("mod+shift+a", t!("tabs.menu_hint")),
        move || ui.toggle_tabs(),
    )
    .element_ref(&ui.tab_menu_trigger)
    .window_drag(false)
    .size(px(HOVER_HEIGHT))
    .mr(px(INSET_X))
    .bg(move || if ui.tab_menu.get() { BAR } else { CLEAR })
    .hover(|s| s.bg(STRIP_HOVER))
    .accessibility_state(move || AccessibilityState {
        has_popup: true,
        expanded: Some(ui.tab_menu.get()),
        ..Default::default()
    })
    .child(icon(Icon::Down, 16., INK));
    row()
        .h(px(STRIP_HEIGHT))
        .flex_none()
        .pl(|| px(desktop::title_bar().left.0 + 6.))
        .pr(|| px(desktop::title_bar().right.0 + 8.))
        .bg(CHROME)
        .window_drag(true)
        .child(trigger)
        .child(dynamic(move || {
            let (paths, active) = ui.tabs.get();
            if paths.is_empty() {
                ui.first_tab.replace(0);
                return row()
                    .relative()
                    .w(px(170.))
                    .h(px(STRIP_HEIGHT))
                    .pl(px(14.))
                    .gap(px(9.))
                    .child(selected_shape())
                    .child(logo().size(px(16.)))
                    .child(text(TITLE).text_size(px(CONTROL)).text_color(INK));
            }
            let bar = desktop::title_bar();
            let space = window().width.0 - bar.left.0 - bar.right.0 - START - RIGHT;
            let layout = TabLayout::new(space, paths.len(), active, ui.first_tab.get());
            ui.first_tab.replace(layout.first);
            // Never let an old gesture address a rebuilt strip (resize, open, close).
            cleanup(move || {
                ui.tab_drag.try_set(None);
            });
            let hovered = signal(None::<usize>);
            let mut group = row()
                .relative()
                .h(px(STRIP_HEIGHT))
                .flex_none()
                .window_drag(false)
                .role(AccessibilityRole::Tablist);
            let end = layout.first + layout.count;
            for (i, path) in paths.iter().enumerate().take(end).skip(layout.first) {
                group = group.child(tab(
                    ui,
                    i,
                    path.as_deref(),
                    active,
                    layout,
                    hovered,
                    i + 1 == end,
                ));
            }
            if layout.overflow {
                let total = paths.len();
                let next =
                    computed(move || ui.tab_drag.get().and_then(|d| d.scroll_to(layout, total)));
                effect(move || {
                    if let Some(first) = next.get() {
                        // Owned by this effect. Leaving the edge or releasing cancels the timer.
                        set_timeout(Duration::from_millis(260), move || {
                            if let Some(d) = ui.tab_drag.get_untracked() {
                                ui.tab_drag.set(Some(TabDrag { first, ..d }));
                            }
                        });
                    }
                });
                // Keep the original cells mounted for pointer capture. Only add
                // the previously hidden neighbors exposed by edge scrolling.
                let leading = computed(move || ui.tab_drag.get().map_or(layout.first, |d| d.first));
                group = group.child(dynamic(move || {
                    let first = leading.get();
                    let mut extra = view()
                        .absolute()
                        .inset(px(0.))
                        .pointer_events(PointerEvents::None);
                    for i in
                        (first..first + layout.count).filter(|i| !(layout.first..end).contains(i))
                    {
                        extra = extra.child(
                            view()
                                .absolute()
                                .left(px((i as f32 - layout.first as f32) * layout.width))
                                .child(tab(
                                    ui,
                                    i,
                                    paths[i].as_deref(),
                                    active,
                                    layout,
                                    hovered,
                                    i + 1 == first + layout.count,
                                )),
                        );
                    }
                    extra
                }));
            }
            group
        }))
        .child(
            action(
                move || ui.key_hint("mod+t", t!("tabs.home_hint")),
                move || ui.show_home(),
            )
            .window_drag(false)
            .ml(px(INSET_X))
            .size(px(HOVER_HEIGHT))
            .hover(|s| s.bg(STRIP_HOVER))
            .child(icon(Icon::Plus, 18., INK)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captions_keep_distinct_stems_and_only_strip_a_pdf_suffix() {
        for (name, expected) in [
            ("手册.v2.PDF", "手册.v2"),
            ("file.pdf.pdf", "file.pdf"),
            (".pdf", ".pdf"),
            ("Leaf", "Leaf"),
        ] {
            assert_eq!(label_for(name), expected);
        }
    }
}
