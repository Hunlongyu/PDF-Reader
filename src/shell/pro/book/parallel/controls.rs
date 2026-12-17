use super::super::super::view::{primary, small_action};
use super::*;
use nsh_core::Checked;

fn note(value: String) -> View {
    view().child(text(value).text_size(px(CONTROL)).text_color(SUBTLE))
}

pub(in crate::shell::pro) fn panel(
    ui: Ui,
    shown: Memo<bool>,
    editing: Signal<bool>,
    header: View,
) -> View {
    let b = ui.pro.book;
    let s = b.parallel;
    let height = signal(300_f32);
    let tools = view()
        .flex_none()
        .on_layout(move |bounds: &Bounds<Points>| height.set(bounds.size.height.0))
        .child(header)
        .child(
            view()
                .px(px(11.))
                .pb(px(8.))
                .gap(px(6.))
                .child(row().child(settings::panel_choices(
                    ui,
                    "pro.parallel.layout",
                    s.layout,
                    [
                        (Layout::Side, "pro.parallel.side"),
                        (Layout::Stacked, "pro.parallel.stacked"),
                        (Layout::Text, "pro.parallel.text"),
                    ],
                    move |style| s.layout.set(style),
                )))
                .child(dynamic(move || {
                    if !shown.get() {
                        return view();
                    }
                    let error = s.error.get();
                    let mut status = view().gap(px(5.));
                    if let Some(key) = error {
                        if let Some(page) = s.failed_page.get() {
                            status =
                                status.child(super::super::super::view::page_link(ui, page + 1));
                        }
                        status = status.child(note(t!(key)));
                    }
                    if b.warning.get() {
                        status = status.child(note(t!("pro.book.cache_warning")));
                    }
                    if let Some(page) = s.current.get() {
                        status = status.child(commands(ui, &page, editing));
                    } else if s.run.get() != Run::Off {
                        status = status.child(
                            row()
                                .justify_between()
                                .child(note(t!("pro.reading")))
                                .child(
                                    small_action("pro.parallel.stop", move || s.stop()).bg(TINT),
                                ),
                        );
                    } else if error.is_none() {
                        status = status.child(note(t!("pro.reading")));
                    }
                    status
                })),
        );
    view()
        .flex_1()
        .min_h(px(0.))
        .child(
            scroll()
                .flex_none()
                .h(move || px(height.get().min((panel::body_height(ui) - 105.).max(85.))))
                .child(tools),
        )
        .child(view().h(px(1.)).bg(LINE))
        .child(dynamic(move || {
            if !shown.get() {
                return view();
            }
            let Some(page) = s.current.get() else {
                return view();
            };
            let layout = s.layout.get();
            if layout == Layout::Side {
                view()
                    .px(px(14.))
                    .py(px(12.))
                    .child(note(t!("pro.parallel.guide")))
            } else {
                navigation(ui, page, layout)
            }
        }))
}

fn commands(ui: Ui, page: &Page, editing: Signal<bool>) -> View {
    let b = ui.pro.book;
    let s = b.parallel;
    let run = s.run.get();
    let error = s.error.get();
    let total = page.rows.len();
    let number = page.number;
    s.changes.get();
    let (done, chars) = b.memory.with(|m| page.summary(m));
    let loading = s.loading.get();
    let mut controls = view().gap(px(5.));
    let mut line = row().justify_between().gap(px(2.)).child(
        text(t!(
            "pro.parallel.progress",
            page = number + 1,
            done = done,
            total = total
        ))
        .text_size(px(CONTROL))
        .text_color(SUBTLE)
        .flex_1(),
    );
    if total == 0 {
        controls = controls.child(note(t!("pro.book.empty")));
    } else if page.partial {
        controls = controls.child(note(t!("pro.book.partial", count = 1)));
    }
    if loading {
        return controls.child(note(t!("pro.reading")));
    }
    if total > 0 && done == total {
        line = line.child(small_action("pro.copy", move || {
            if let Some(p) = s.current.get_untracked() {
                if let Some(answer) = b.memory.with(|m| p.copy(m)) {
                    drop(set_clipboard_text(answer));
                } else {
                    s.error.set(Some("pro.book.limit"));
                }
            }
        }));
    }
    let busy = move || editing.get() || b.clearing.get() || b.workers.get() > 0;
    if run != Run::Off {
        let state = if run == Run::Once {
            "pro.parallel.working"
        } else if done == total
            && s.ahead.get()
            && s.focus
                .with(|f| f.as_ref().is_some_and(|f| f.page + 1 < f.count))
        {
            if s.next.with(|n| {
                n.as_ref()
                    .is_some_and(|p| b.memory.with(|m| p.summary(m).1 == 0))
            }) {
                "pro.parallel.ready"
            } else {
                "pro.parallel.prefetching"
            }
        } else {
            "pro.parallel.following"
        };
        return controls.child(line).child(
            row()
                .justify_between()
                .child(text(t!(state)).text_size(px(CONTROL)).text_color(ACCENT))
                .child(small_action("pro.parallel.stop", move || s.stop()).bg(TINT)),
        );
    }
    if matches!(error, Some("pro.parallel.capacity" | "pro.book.limit")) {
        return controls.child(line);
    }
    // A first translation in split mode has its own page preview and
    // confirmation button in the reading area.
    let preview_in_reader = s.split.get() && done == 0 && total > 0 && error.is_none();
    if done < total && !preview_in_reader {
        line = line.child(
            primary(
                if error.is_some() && s.failed_page.get() == Some(number) {
                    "pro.retry"
                } else {
                    "pro.parallel.once"
                },
                move || s.start(Run::Once),
            )
            .px(px(10.))
            .disabled(busy),
        );
    }
    if !preview_in_reader {
        controls = controls.child(line);
    }
    let multi = s.focus.with(|f| f.as_ref().is_some_and(|f| f.count > 1));
    if multi {
        controls = controls.child(
            row().justify_between().gap(px(4.)).child(preview(s)).child(
                small_action("pro.parallel.follow", move || s.start(Run::Follow))
                    .bg(TINT)
                    .disabled(busy)
                    .disabled_style(|style| style.opacity(0.45)),
            ),
        );
    }
    if multi && (chars == 0 || preview_in_reader) {
        controls = controls.child(note(if s.ahead.get() {
            t!("pro.parallel.ahead_hint")
        } else {
            t!("pro.parallel.follow_hint")
        }));
    } else if chars > 0 && !preview_in_reader {
        let key = if !multi {
            "pro.parallel.cost"
        } else if s.ahead.get() {
            "pro.parallel.ahead_cost"
        } else {
            "pro.parallel.follow_cost"
        };
        controls = controls.child(note(t!(key, chars = chars)));
    }
    controls
}

fn preview(s: Parallel) -> View {
    row()
        .gap(px(6.))
        .h(px(28.))
        .cursor_pointer()
        .role(AccessibilityRole::Switch)
        .label(|| t!("pro.parallel.ahead"))
        .accessibility_state(move || AccessibilityState {
            checked: Some(if s.ahead.get() {
                Checked::True
            } else {
                Checked::False
            }),
            ..Default::default()
        })
        .focus_visible(|style| style.inset_ring(px(2.)).inset_ring_color(ACCENT))
        .on_press(move || s.ahead.set(!s.ahead.get_untracked()))
        .child(
            row()
                .size(px(16.))
                .justify_center()
                .rounded(px(4.))
                .border_1()
                .border_color(move || if s.ahead.get() { ACCENT } else { SUBTLE })
                .bg(move || if s.ahead.get() { TINT } else { BAR })
                .child(when(s.ahead, || icon(Icon::Check, 12., ACCENT))),
        )
        .child(
            text(|| t!("pro.parallel.ahead"))
                .text_size(px(CONTROL))
                .text_color(INK),
        )
}

// Stacked and translation-only reading replace just the paper. Navigation,
// resizing, the translation queue and the underlying PDF remain mounted.
impl Ui {
    pub(in crate::shell) fn parallel_reader(self) -> View {
        let s = self.pro.book.parallel;
        let visible = computed(move || {
            s.split.get()
                || s.layout.get() != Layout::Side
                    && s.current
                        .with(|p| p.as_ref().is_some_and(|v| !v.rows.is_empty()))
                    && !self.find.get()
        });
        view()
            .absolute()
            .top(px(0.))
            .left(move || {
                px(self.state.with(|st| {
                    let left = st.rail_width as f32;
                    if s.split.get() {
                        left + ((window().width.0 - left - st.panel_width as f32) * 0.5)
                            .floor()
                            .max(0.)
                    } else {
                        left
                    }
                }))
            })
            .right(move || px(self.state.with(|s| s.panel_width as f32)))
            .h(move || {
                px(if visible.get() {
                    panel::body_height(self) + crate::viewport::HEAD
                } else {
                    0.
                })
            })
            .overflow_hidden()
            .child(when(visible, move || {
                view()
                    .flex_1()
                    .min_h(px(0.))
                    .bg(move || if s.split.get() { CLEAR } else { BAR })
                    .on_press(|| {})
                    .child(dynamic(move || {
                        if s.split.get() {
                            return split::reader(self);
                        }
                        let Some(page) = s.current.get() else {
                            return view();
                        };
                        let number = page.number + 1;
                        let count = self.state.with_untracked(|st| st.count);
                        let layout = s.layout.get();
                        let bar = row()
                            .px(px(10.))
                            .h(px(crate::viewport::HEAD))
                            .flex_none()
                            .justify_between()
                            .child(
                                small_action("pro.parallel.previous", move || {
                                    self.viewport.command("page", json!(number - 1))
                                })
                                .disabled(number == 1)
                                .disabled_style(|v| v.opacity(0.4)),
                            )
                            .child(
                                text(format!("{number} / {count}"))
                                    .text_color(SUBTLE)
                                    .text_size(px(CONTROL)),
                            )
                            .child(small_action("pro.parallel.original", move || {
                                s.layout.set(Layout::Side)
                            }))
                            .child(
                                small_action("pro.parallel.next", move || {
                                    self.viewport.command("page", json!(number + 1))
                                })
                                .disabled(number >= count)
                                .disabled_style(|v| v.opacity(0.4)),
                            );
                        let waiting = computed({
                            let page = page.clone();
                            move || {
                                s.changes.get();
                                layout == Layout::Text
                                    && self.pro.book.memory.with(|m| {
                                        !page.rows.iter().any(|row| m.answer(&row.key).is_some())
                                    })
                            }
                        });
                        view()
                            .flex_1()
                            .min_h(px(0.))
                            .child(bar)
                            .child(view().h(px(1.)).bg(LINE))
                            .child(
                                when(waiting, move || {
                                    view().p(px(28.)).child(
                                        text(move || {
                                            if s.run.get() == Run::Off {
                                                t!("pro.parallel.wait")
                                            } else {
                                                t!("pro.parallel.working")
                                            }
                                        })
                                        .text_color(SUBTLE)
                                        .text_size(px(BODY)),
                                    )
                                })
                                .otherwise(move || paragraphs(self, page.clone(), layout)),
                            )
                    }))
            }))
    }
}

fn navigation(ui: Ui, page: Rc<Page>, layout: Layout) -> View {
    let b = ui.pro.book;
    let s = b.parallel;
    let sync = sync::Sync::new(ui, &page);
    let mut list = view().px(px(10.));
    for (i, item) in page.rows.iter().enumerate() {
        let key = item.key;
        let id = page.id;
        let preview = item.source.text.chars().take(60).collect::<String>();
        let active = move || s.position.get().index == i;
        list = list.child(
            row()
                .gap(px(6.))
                .h(px(32.))
                .px(px(6.))
                .rounded(px(5.))
                .on_layout(move |bounds: &Bounds<Points>| sync.measure(i, bounds.size.height.0))
                .cursor_pointer()
                .role(AccessibilityRole::Button)
                .label(move || t!("pro.parallel.locate", index = i + 1))
                .bg(move || if active() { TINT } else { CLEAR })
                .hover(|v| v.bg(HOVER))
                .on_press(move || {
                    s.position.set(Position::row(i));
                    ui.viewport.command("parallelScroll", json!([id, i]));
                })
                .child(
                    text((i + 1).to_string())
                        .w(px(25.))
                        .text_color(SUBTLE)
                        .text_size(px(CONTROL)),
                )
                .child(
                    text(move || {
                        s.changes.get();
                        b.memory
                            .with(|m| m.answer(&key))
                            .map(|a| a.chars().take(60).collect::<String>())
                            .unwrap_or_else(|| {
                                if layout == Layout::Stacked {
                                    preview.clone()
                                } else {
                                    t!("pro.parallel.pending")
                                }
                            })
                    })
                    .text_size(px(BODY))
                    .text_color(move || if active() { ACCENT } else { INK })
                    .flex_1()
                    .truncate(),
                ),
        );
    }
    view()
        .flex_1()
        .min_h(px(0.))
        .child(
            view()
                .px(px(15.))
                .py(px(7.))
                .child(note(t!("pro.parallel.list"))),
        )
        .child(sync.scroll().child(list))
}

fn paragraphs(ui: Ui, page: Rc<Page>, layout: Layout) -> View {
    let b = ui.pro.book;
    let s = b.parallel;
    let sync = sync::Sync::new(ui, &page);
    let mut body = view().px(move || {
        let columns = ui.state.with(|s| (s.rail_width + s.panel_width) as f32);
        px(((window().width.0 - columns - 720.) * 0.5).max(18.))
    });
    for (index, row) in page.rows.iter().enumerate() {
        let key = row.key;
        let source = row.source.text.clone();
        let id = page.id;
        let active = move || layout != Layout::Text && s.position.get().index == index;
        let mut item = view()
            .px(px(9.))
            .py(px(9.))
            .gap(px(6.))
            .rounded(px(6.))
            .on_layout(move |bounds: &Bounds<Points>| sync.measure(index, bounds.size.height.0))
            .bg(move || if active() { TINT } else { CLEAR })
            .hover(|style| style.bg(HOVER))
            .cursor_pointer()
            .role(AccessibilityRole::Button)
            .label(move || t!("pro.parallel.locate", index = index + 1))
            .focus_visible(|style| style.inset_ring(px(2.)).inset_ring_color(ACCENT))
            .on_press(move || {
                if let Some(page) = s.current.get_untracked().filter(|p| p.id == id) {
                    s.position.set(Position::row(index));
                    s.layout.set(Layout::Side);
                    ui.viewport
                        .command("showPassage", json!(&page.rows[index].source));
                }
            });
        if layout == Layout::Stacked {
            item = item.child(
                text(source.clone())
                    .text_size(px(HEADING))
                    .text_color(SUBTLE),
            );
        }
        let answer = computed(move || {
            s.changes.get();
            b.memory.with(|m| m.answer(&key))
        });
        item = item.child(
            text(move || {
                if let Some(value) = answer.get() {
                    value.to_string()
                } else {
                    t!("pro.parallel.pending")
                }
            })
            .text_color(move || if answer.get().is_some() { INK } else { SUBTLE })
            .text_size(px(18.)),
        );
        body = body.child(item);
    }
    view()
        .flex_1()
        .min_h(px(0.))
        .child(sync.scroll().child(body))
}
