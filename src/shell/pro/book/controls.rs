use super::super::view::{page_link, primary, small_action};
use super::*;

fn note(message: String) -> View {
    view().child(text(message).text_size(px(CONTROL)).text_color(SUBTLE))
}

pub(in crate::shell::pro) fn controls(ui: Ui, shown: Memo<bool>, editing: Signal<bool>) -> View {
    let b = ui.pro.book;
    view().child(when(shown, move || {
        view()
            .gap(px(8.))
            .child(when(
                move || b.error.get().is_some(),
                move || {
                    text(move || b.error.get().map(|key| t!(key)).unwrap_or_default())
                        .text_size(px(CONTROL))
                        .text_color(INK)
                },
            ))
            .child(when(b.warning, || note(t!("pro.book.cache_warning"))))
            .child(dynamic(move || match b.stage.get() {
                Stage::Setup => setup(ui, editing),
                Stage::Reading => {
                    let total = b.plan.with(|p| p.as_ref().map_or(0, |p| p.pages.len()));
                    row()
                        .gap(px(5.))
                        .child(
                            text(move || {
                                t!("pro.book.reading", done = b.progress.get(), total = total)
                            })
                            .text_color(ACCENT)
                            .text_size(px(BODY))
                            .flex_1(),
                        )
                        .child(small_action("pro.prompt.cancel", move || b.reset()))
                }
                stage => review(ui, stage, editing),
            }))
    }))
}

fn setup(ui: Ui, editing: Signal<bool>) -> View {
    let b = ui.pro.book;
    view()
        .gap(px(8.))
        .child(row().child(settings::panel_choices(
            ui,
            "pro.book.scope",
            b.scope,
            [
                (Scope::Pages, "pro.fulltext.pages"),
                (Scope::Chapter, "pro.book.chapter"),
                (Scope::All, "pro.book.all"),
            ],
            move |scope| {
                b.scope.set(scope);
                b.error.set(None);
            },
        )))
        .child(dynamic(move || match b.scope.get() {
            Scope::All => note(t!("pro.book.all_pages", count = ui.state.with(|s| s.count))),
            Scope::Pages => view().child(
                input()
                    .value(b.range)
                    .h(px(32.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(LINE)
                    .bg(BAR)
                    .text_size(px(BODY))
                    .text_color(INK)
                    .label(|| t!("pro.fulltext.pages"))
                    .placeholder(|| t!("pro.book.example"))
                    .max_length(256)
                    .on_change(move |s: &str| {
                        b.range.set(s.into());
                        b.error.set(None);
                    }),
            ),
            Scope::Chapter => chapters(ui, b.chapter, b.error, "pro.book.no_chapters"),
        }))
        .child(
            text(|| t!("pro.book.terms"))
                .text_size(px(CONTROL))
                .text_color(SUBTLE),
        )
        .child(
            input()
                .value(b.terms)
                .h(px(66.))
                .multiline(true)
                .px(px(8.))
                .py(px(6.))
                .rounded(px(6.))
                .border_1()
                .border_color(LINE)
                .bg(BAR)
                .text_size(px(BODY))
                .text_color(INK)
                .label(|| t!("pro.book.terms"))
                .placeholder(|| t!("pro.book.term_example"))
                .max_length(65536)
                .on_change(move |s: &str| {
                    b.terms.set(s.into());
                    b.error.set(None);
                }),
        )
        .child(note(t!("pro.book.local")))
        .child(
            row()
                .gap(px(6.))
                .child(
                    text(move || {
                        if b.save.get() {
                            t!("pro.book.saving")
                        } else {
                            t!("pro.book.memory")
                        }
                    })
                    .text_size(px(CONTROL))
                    .text_color(SUBTLE)
                    .flex_1()
                    .min_w(px(0.)),
                )
                .child(
                    primary("pro.book.prepare", move || {
                        if let Err(key) = b.prepare(ui) {
                            b.error.set(Some(key))
                        }
                    })
                    .px(px(12.))
                    .disabled(move || editing.get() || b.clearing.get() || b.workers.get() > 0),
                ),
        )
}

pub(in crate::shell::pro) fn chapters(
    ui: Ui,
    index: Signal<usize>,
    error: Signal<Option<&'static str>>,
    empty: &'static str,
) -> View {
    let b = ui.pro.book;
    b.request_chapters(ui);
    let expanded = signal(false);
    let block = signal(index.get_untracked() / 6);
    effect(move || {
        b.chapters.with(|_| ());
        block.set(index.get() / 6);
    });
    view().child(dynamic(move || {
        b.chapters.with(|chapters| {
            let Some(items) = chapters else {
                return note(t!("pro.reading"));
            };
            let Some(selected) = items.get(index.get()) else {
                return note(t!(empty));
            };
            let mut panel = view().gap(px(4.)).child(
                row()
                    .bg(BAR)
                    .rounded(px(6.))
                    .p(px(7.))
                    .cursor_pointer()
                    .role(AccessibilityRole::Button)
                    .label(|| t!("pro.book.chapter"))
                    .on_press(move || expanded.set(!expanded.get()))
                    .child(
                        text(format!(
                            "{}  ·  {}–{}",
                            selected.title,
                            selected.start + 1,
                            selected.end + 1
                        ))
                        .text_size(px(BODY))
                        .text_color(INK)
                        .truncate()
                        .flex_1(),
                    )
                    .child(icon(Icon::Down, 14., SUBTLE)),
            );
            if expanded.get() {
                let first = block.get() * 6;
                for (i, c) in items.iter().enumerate().skip(first).take(6) {
                    panel = panel.child(
                        row()
                            .h(px(29.))
                            .px(px(5.))
                            .cursor_pointer()
                            .role(AccessibilityRole::Button)
                            .hover(|s| s.bg(HOVER))
                            .on_press(move || {
                                index.set(i);
                                expanded.set(false);
                                error.set(None);
                            })
                            .child(
                                text(c.title.clone())
                                    .text_color(INK)
                                    .text_size(px(CONTROL))
                                    .flex_1()
                                    .truncate(),
                            )
                            .child(
                                text(format!("{}–{}", c.start + 1, c.end + 1))
                                    .text_color(SUBTLE)
                                    .text_size(px(CONTROL)),
                            ),
                    );
                }
                if items.len() > 6 {
                    panel = panel.child(pager(block, items.len().div_ceil(6)));
                }
            }
            panel
        })
    }))
}

pub(in crate::shell::pro) fn pager(index: Signal<usize>, count: usize) -> View {
    row()
        .justify_between()
        .child(
            small_action("pro.book.prev", move || {
                index.update(|i| *i = i.saturating_sub(1))
            })
            .disabled(move || index.get() == 0)
            .disabled_style(|s| s.opacity(0.4)),
        )
        .child(
            text(move || format!("{} / {count}", index.get() + 1))
                .text_color(SUBTLE)
                .text_size(px(CONTROL)),
        )
        .child(
            small_action("pro.book.next", move || {
                index.update(|i| *i = (*i + 1).min(count.saturating_sub(1)))
            })
            .disabled(move || index.get() + 1 >= count)
            .disabled_style(|s| s.opacity(0.4)),
        )
}

fn review(ui: Ui, stage: Stage, editing: Signal<bool>) -> View {
    let b = ui.pro.book;
    let Some((label, count, orders, reused, chars, outputs, missing, scope)) = b.plan.with(|v| {
        let p = v.as_ref()?;
        let scope = match b.scope.get_untracked() {
            Scope::All => t!("pro.book.all"),
            Scope::Pages => b.range.get_untracked(),
            Scope::Chapter => b.chapters.with_untracked(|items| {
                items
                    .as_ref()
                    .and_then(|v| v.get(b.chapter.get_untracked()))
                    .filter(|c| p.pages.first() == Some(&c.start) && p.pages.last() == Some(&c.end))
                    .map(|c| format!("{} ({}–{})", c.title, c.start + 1, c.end + 1))
                    .unwrap_or_else(|| {
                        t!(
                            "find.page",
                            page = format!("{}–{}", p.pages[0] + 1, p.pages.last().unwrap() + 1)
                        )
                    })
            }),
        };
        let (remaining, chars) = p.remaining();
        Some((
            p.label.clone(),
            p.pages.len(),
            if stage == Stage::Review {
                remaining
            } else {
                p.requests()
            },
            if stage == Stage::Review {
                p.reused + p.done
            } else {
                p.reused
            },
            chars,
            p.outputs(),
            p.missing,
            scope,
        ))
    }) else {
        return view();
    };
    let mut content = view()
        .gap(px(7.))
        .child(
            text(t!("pro.book.range", scope = scope, count = count))
                .text_color(INK)
                .text_size(px(BODY)),
        )
        .child(note(label));
    if missing > 0 {
        content = content.child(note(t!("pro.book.partial", count = missing)));
    }
    if stage == Stage::Review {
        content = content
            .child(note(t!(
                "pro.book.size",
                chars = chars,
                count = orders,
                reused = reused
            )))
            .child(note(t!("pro.book.cost")));
    }
    let mut actions = row().justify_end().gap(px(5.));
    if stage == Stage::Complete {
        content = content.child(note(t!(
            "pro.book.complete",
            count = outputs,
            reused = reused
        )));
        actions = actions
            .child(small_action("pro.book.new", move || b.reset()))
            .child(
                small_action("pro.book.copy_all", move || {
                    let text = b.plan.with(|p| b.memory.with(|m| p.as_ref()?.combined(m)));
                    if let Some(s) = text {
                        drop(set_clipboard_text(s))
                    } else {
                        b.error.set(Some("pro.book.limit"))
                    }
                })
                .bg(TINT),
            );
    } else {
        if stage != Stage::Review {
            content = content.child(
                text(move || {
                    let done = b.progress.get();
                    let page = b
                        .plan
                        .with(|p| p.as_ref().and_then(Plan::current).map_or(1, |j| j.page + 1));
                    t!(
                        "pro.book.progress",
                        done = done,
                        total = orders,
                        page = page
                    )
                })
                .text_size(px(CONTROL))
                .text_color(ACCENT),
            );
        }
        actions = actions.child(small_action("pro.prompt.cancel", move || b.reset()));
        actions = match stage {
            Stage::Running => {
                actions.child(small_action("pro.book.pause", move || b.pause()).bg(TINT))
            }
            Stage::Pausing => actions.child(
                text(|| t!("pro.book.pausing"))
                    .text_size(px(CONTROL))
                    .text_color(SUBTLE),
            ),
            Stage::Failed if b.error.get_untracked() == Some("pro.book.limit") => actions,
            _ => {
                let title = match stage {
                    Stage::Paused => "pro.book.resume",
                    Stage::Failed => "pro.retry",
                    _ => "pro.book.send",
                };
                actions.child(
                    primary(title, move || b.start(ui))
                        .px(px(12.))
                        .disabled(move || editing.get() || b.workers.get() > 0),
                )
            }
        };
    }
    content = content.child(actions);
    if stage != Stage::Review || b.progress.get_untracked() > 0 || reused > 0 {
        content = content
            .child(pager(b.index, outputs))
            .child(dynamic(move || {
                let index = b.index.get();
                b.progress.get();
                let result = b
                    .plan
                    .with(|v| b.memory.with(|m| v.as_ref()?.result(m, index)));
                let Some((page, answer)) = result else {
                    return note(t!("pro.book.limit"));
                };
                let mut line = row().justify_between().child(page_link(ui, page + 1));
                if !answer.is_empty() {
                    let copy = answer.clone();
                    line = line.child(small_action("pro.copy", move || {
                        drop(set_clipboard_text(copy.clone()))
                    }));
                }
                view().gap(px(5.)).child(line).child(
                    view().selectable(true).child(
                        text(if answer.is_empty() {
                            t!("pro.book.pending")
                        } else {
                            answer
                        })
                        .text_size(px(HEADING))
                        .text_color(INK),
                    ),
                )
            }));
    }
    content
}

pub(in crate::shell::pro) fn cache_settings(ui: Ui) -> View {
    let b = ui.pro.book;
    let confirm = signal(false);
    let status = signal(None::<&'static str>);
    let current = move || {
        ui.state.with(|s| {
            s.fingerprint
                .filter(|_| !s.identifying && s.count > 0 && !ui.home.get())
        })
    };
    let busy = move || {
        b.clearing.get()
            || b.workers.get() > 0
            || matches!(
                b.stage.get(),
                Stage::Reading | Stage::Running | Stage::Pausing
            )
    };
    let clear = move |doc| {
        if busy() {
            return;
        }
        confirm.set(false);
        b.clearing.set(true);
        status.set(None);
        let dir = storage_mode::translation_dir();
        ui.pro.owner.run(|| {
            spawn(async move {
                let ok = blocking(move || dir.is_some_and(|path| cache::clear(&path, doc).is_ok()))
                    .await
                    .unwrap_or(false);
                b.clearing.set(false);
                status.try_set(Some(if ok {
                    "pro.book.cleared"
                } else {
                    "pro.book.cache_warning"
                }));
            })
        });
    };
    view()
        .gap(px(7.))
        .child(settings::switch_with(
            "pro.book.cache",
            "pro.book.cache_hint",
            b.save,
            move |next| {
                if !storage_mode::can_save() || Storage::set_item(CACHE, next.to_string()).is_err()
                {
                    show_error(t!("pro.translate"), t!("pro.config.storage"));
                    return;
                }
                b.writer
                    .replace(Arc::new(AtomicBool::new(true)))
                    .store(false, Ordering::Release);
                b.save.set(next);
                if b.stage.get_untracked() == Stage::Reading {
                    b.reset();
                }
            },
        ))
        .child(dynamic(move || {
            let line = row().gap(px(6.)).justify_end();
            if confirm.get() {
                return line
                    .child(small_action("pro.prompt.cancel", move || {
                        confirm.set(false)
                    }))
                    .child(primary("pro.book.confirm", move || clear(None)).disabled(busy));
            }
            line.child(
                small_action("pro.book.clear_current", move || {
                    if let Some(doc) = current() {
                        clear(Some(doc))
                    }
                })
                .disabled(move || busy() || current().is_none())
                .disabled_style(|s| s.opacity(0.45)),
            )
            .child(small_action("pro.book.clear_all", move || confirm.set(true)).disabled(busy))
        }))
        .child(
            text(move || status.get().map(|key| t!(key)).unwrap_or_default())
                .text_size(px(CONTROL))
                .text_color(SUBTLE),
        )
}
