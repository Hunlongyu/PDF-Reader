use super::*;

use crate::shell::panel::body_height;
const PANEL_INSET: f32 = 11.;
const BUTTON_INK: AdaptiveColor = AdaptiveColor::rgb(0xffffff, 0x171b2a);
pub(super) const LANGS: [&str; 8] = ["", "ZH", "EN", "JA", "DE", "FR", "ES", "KO"];

pub(super) fn small_action(label: &'static str, press: impl Fn() + 'static) -> View {
    popup::command(label, ACCENT, press)
        .px(px(8.))
        .h(px(28.))
        .rounded(px(6.))
        .hover(|s| s.bg(HOVER))
        .active(|s| s.bg(PRESSED))
}

pub(super) fn primary(label: &'static str, press: impl Fn() + 'static) -> View {
    popup::command(label, BUTTON_INK, press)
        .bg(ACCENT)
        .h(px(32.))
        .rounded(px(7.))
        .disabled_style(|s| s.opacity(0.45))
        .hover(|s| s.opacity(0.9))
}

fn copy(value: String) -> View {
    action(
        || t!("pro.copy"),
        move || {
            drop(set_clipboard_text(value.clone()));
        },
    )
    .size(px(25.))
    .child(icon(Icon::Copy, 15., SUBTLE))
}

pub(super) fn page_link(ui: Ui, page: usize) -> View {
    row()
        .cursor_pointer()
        .role(AccessibilityRole::Button)
        .on_press(move || ui.viewport.command("page", json!(page)))
        .child(
            text(move || t!("find.page", page = page))
                .text_size(px(CONTROL))
                .text_color(ACCENT),
        )
}

fn services(ui: Ui, tab: Tab, editing: Signal<bool>) -> View {
    let p = ui.pro;
    // Global settings can change the engine or remove the instance behind
    // this panel. Discard its pending model edit before showing the dialog.
    effect(move || {
        if ui.settings.get() {
            editing.set(false);
        }
    });
    let mut line = row()
        .flex_none()
        .gap(px(4.))
        .h(px(39.))
        .child(config::selector(ui, tab, editing));
    if tab == Tab::Chat {
        line = line.child(when(
            move || !editing.get() && p.turns.with(|t| !t.is_empty()),
            move || small_action("pro.clear", move || ui.clear_chat()),
        ));
    }
    line.child(
        action(move || t!(settings_key(tab)), move || ui.show_services(tab))
            .size(px(28.))
            .child(icon(Icon::Settings, 16., SUBTLE)),
    )
}

fn settings_key(tab: Tab) -> &'static str {
    if tab == Tab::Chat {
        "pro.settings"
    } else {
        "pro.config.translation_settings"
    }
}

fn feedback(ui: Ui, tab: Tab) -> View {
    let job = ui.pro.job(tab);
    view()
        .flex_none()
        .child(when(
            move || tab == Tab::Chat && !job.busy.get() && job.workers.get() >= 2,
            || {
                text(|| t!("pro.chat.stopping"))
                    .text_size(px(CONTROL))
                    .text_color(SUBTLE)
            },
        ))
        .child(when(
            move || job.reading.get().is_some(),
            || {
                text(|| t!("pro.reading"))
                    .text_size(px(CONTROL))
                    .text_color(SUBTLE)
            },
        ))
        .child(dynamic(move || {
            let Some(key) = job.error.get() else {
                return view();
            };
            let mut line = view().gap(px(3.)).pb(px(5.)).child(
                row()
                    .child(
                        text(move || t!(key))
                            .flex_1()
                            .text_size(px(BODY))
                            .text_color(AdaptiveColor::rgb(0xb13e29, 0xffb3a7)),
                    )
                    .child(
                        action(|| t!("pro.dismiss"), move || job.cancel())
                            .size(px(24.))
                            .child(icon(Icon::Close, 14., SUBTLE)),
                    ),
            );
            if matches!(key, "pro.ocr.missing" | "pro.ocr.invalid") {
                line =
                    line.child(row().child(
                        small_action("pro.ocr.title", move || ui.show_tool(Tab::Ocr)).bg(TINT),
                    ));
            } else if matches!(
                key,
                "pro.error.instance"
                    | "pro.error.auth"
                    | "pro.error.endpoint"
                    | "pro.error.model"
                    | "pro.error.keyring"
                    | "pro.error.service"
                    | "pro.error.network"
            ) {
                line = line.child(row().child(
                    small_action(settings_key(tab), move || ui.show_services(tab)).bg(TINT),
                ));
            }
            line
        }))
}

fn send_button(ui: Ui, tab: Tab, editing: Signal<bool>) -> View {
    let p = ui.pro;
    let job = p.job(tab);
    view().flex_none().child(dynamic(move || {
        if job.busy.get() {
            return small_action("pro.stop", move || job.stop()).bg(TINT);
        }
        if let Some(selection) = job.failed_read.get() {
            return primary("pro.retry", move || ui.extract(tab, selection));
        }
        let label = if job.error.get().is_some() || job.partial.with(|s| !s.is_empty()) {
            "pro.retry"
        } else if tab == Tab::Chat {
            "pro.send"
        } else {
            "pro.translate"
        };
        primary(label, move || {
            if tab == Tab::Chat {
                p.send(ui)
            } else {
                p.translate()
            }
        })
        .disabled(move || {
            let input = if tab == Tab::Chat {
                p.question
            } else {
                p.source
            };
            editing.get()
                || job.reading.get().is_some()
                || (tab == Tab::Chat && job.workers.get() >= 2)
                || input.with(|s| s.trim().is_empty())
        })
    }))
}

pub(in crate::shell) fn chat(ui: Ui) -> View {
    let p = ui.pro;
    let composer = element_ref();
    p.preferences.restore_when_ready(ui);
    let inset = px(PANEL_INSET);
    let editing = signal(false);
    let page = move || ui.state.with(|s| s.page);
    let narrow = move || ui.state.with(|s| s.panel_width < 272);
    effect(move || {
        let streaming = p.chat.partial.with(|v| !v.is_empty());
        if p.chat.error.get().is_some()
            || streaming
            || p.chat.busy.get()
            || p.turns.with(|turns| !turns.is_empty())
        {
            set_timeout(Duration::from_millis(32), move || {
                p.chat_scroll.scroll_to_end(false)
            });
        }
    });
    view()
        .flex_1()
        .min_h(px(0.))
        .pb(px(10.))
        .child(services(ui, Tab::Chat, editing).mx(inset))
        .child(
            // The scrollbar overlays the scroll view. Keep the gutter inside
            // it so the thumb uses the panel margin, clear of text and actions.
            scroll()
                .element_ref(&p.chat_scroll)
                .flex_1()
                .min_h(px(0.))
                .child(
                    view()
                        .px(inset)
                        .gap(px(12.))
                        .pb(px(12.))
                        .child(when(
                            move || {
                                p.turns.with(Vec::is_empty)
                                    && !p.chat.busy.get()
                                    && p.chat.partial.with(String::is_empty)
                                    && p.chat.error.get().is_none()
                            },
                            move || {
                                view()
                                    .gap(px(9.))
                                    .px(px(6.))
                                    .pt(move || px((body_height(ui) * 0.12).clamp(8., 82.)))
                                    .child(icon(Icon::Sparkles, 27., ACCENT))
                                    .child(
                                        text(|| t!("pro.chat.start"))
                                            .text_size(px(16.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(INK),
                                    )
                                    .child(
                                        text(|| t!("pro.chat.help"))
                                            .text_size(px(BODY))
                                            .text_color(SUBTLE),
                                    )
                            },
                        ))
                        .child(dynamic(move || {
                            view().gap(px(14.)).selectable(true).children(
                                p.turns.get().into_iter().map(move |turn| {
                                    let mut question = view()
                                        .ml(px(18.))
                                        .bg(TINT)
                                        .p(px(10.))
                                        .gap(px(6.))
                                        .rounded(px(9.));
                                    if let Some(excerpt) = turn.excerpt {
                                        question =
                                            question.child(page_link(ui, excerpt.page)).child(
                                                text(excerpt.text)
                                                    .truncate()
                                                    .text_size(px(CONTROL))
                                                    .text_color(SUBTLE),
                                            );
                                    }
                                    view()
                                        .gap(px(7.))
                                        .child(
                                            question.child(
                                                text(turn.question)
                                                    .text_size(px(HEADING))
                                                    .text_color(INK),
                                            ),
                                        )
                                        .child(
                                            row()
                                                .gap(px(6.))
                                                .child(icon(Icon::Sparkles, 16., ACCENT))
                                                .child(
                                                    text(turn.model)
                                                        .flex_1()
                                                        .truncate()
                                                        .text_size(px(CONTROL))
                                                        .text_color(SUBTLE),
                                                )
                                                .child(copy(turn.answer.clone())),
                                        )
                                        .child(markdown::answer(turn.answer))
                                }),
                            )
                        }))
                        .child(dynamic(move || {
                            let partial = p.chat.partial.get();
                            if partial.is_empty() {
                                return if p.chat.busy.get() {
                                    view().child(
                                        text(|| t!("pro.chat.generating"))
                                            .text_color(ACCENT)
                                            .text_size(px(BODY)),
                                    )
                                } else {
                                    view()
                                };
                            }
                            let mut response = view().gap(px(5.));
                            if !p.chat.busy.get() {
                                response = response.child(
                                    row()
                                        .child(
                                            text(|| t!("pro.chat.incomplete"))
                                                .flex_1()
                                                .text_color(SUBTLE)
                                                .text_size(px(CONTROL)),
                                        )
                                        .child(copy(partial.clone())),
                                );
                            }
                            response.child(markdown::answer(partial))
                        }))
                        .child(feedback(ui, Tab::Chat)),
                ),
        )
        .child(
            view()
                .flex_none()
                .mx(inset)
                .bg(BAR)
                .border_1()
                .border_color(LINE)
                .rounded(px(10.))
                .p(move || px(if body_height(ui) < 344. { 4. } else { 8. }))
                .gap(px(5.))
                .child(dynamic(move || {
                    let Some(excerpt) = p.excerpt.get() else {
                        return view();
                    };
                    row()
                        .gap(px(5.))
                        .bg(TINT)
                        .rounded(px(5.))
                        .pl(px(5.))
                        .child(page_link(ui, excerpt.page))
                        .child(
                            text(format!(
                                "{} · {}",
                                if excerpt.selection {
                                    t!("pro.selection")
                                } else {
                                    t!("pro.page")
                                },
                                excerpt.text
                            ))
                            .truncate()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(CONTROL))
                            .text_color(SUBTLE),
                        )
                        .child(
                            action(|| t!("pro.detach"), move || p.excerpt.set(None))
                                .size(px(24.))
                                .disabled(p.chat.busy)
                                .child(icon(Icon::Close, 13., SUBTLE)),
                        )
                }))
                .child(
                    input()
                        .element_ref(&composer)
                        .multiline(true)
                        .h(move || px(if body_height(ui) < 344. { 34. } else { 60. }))
                        .value(p.question)
                        .bg(BAR)
                        .px(px(3.))
                        .py(px(4.))
                        .text_size(px(HEADING))
                        .text_color(INK)
                        .placeholder(|| t!("pro.chat.send"))
                        .label(|| t!("pro.chat.send"))
                        .readonly(p.chat.busy)
                        .submit_behavior(SubmitBehavior::Submit)
                        .on_change(move |s: &str| {
                            p.question.set(s.into());
                            if !p.chat.busy.get_untracked() {
                                p.chat.partial.set(String::new());
                            }
                            if p.chat.failed_read.get().is_none() {
                                p.chat.error.set(None);
                            }
                        })
                        .on_submit(move |_: &str| {
                            if !editing.get_untracked() {
                                p.send(ui)
                            }
                        }),
                )
                .child(
                    row()
                        .gap(px(3.))
                        .child(
                            row()
                                .flex_1()
                                .min_w(px(0.))
                                .h(px(30.))
                                .rounded(px(6.))
                                .px(px(4.))
                                .gap(px(5.))
                                .cursor_pointer()
                                .hover(|s| s.bg(HOVER))
                                .role(AccessibilityRole::Button)
                                .label(|| t!("pro.chat.attach"))
                                .disabled(p.chat.busy)
                                .on_press(move || ui.extract(Tab::Chat, false))
                                .child(icon(Icon::Document, 15., ACCENT))
                                .child(
                                    text(move || {
                                        if narrow() {
                                            t!("pro.chat.attach")
                                        } else {
                                            let doc = ui.tabs.with(|(paths, i)| {
                                                paths
                                                    .get(*i)
                                                    .and_then(Option::as_deref)
                                                    .map(file_label)
                                                    .unwrap_or_default()
                                            });
                                            format!(
                                                "{} · {} · {}",
                                                t!("pro.chat.attach"),
                                                page(),
                                                doc
                                            )
                                        }
                                    })
                                    .text_color(ACCENT)
                                    .truncate()
                                    .flex_1()
                                    .text_size(px(CONTROL)),
                                ),
                        )
                        .child(chat_settings::prompt_menu(ui, composer))
                        .child(send_button(ui, Tab::Chat, editing)),
                ),
        )
        .child(
            text(move || {
                if body_height(ui) < 344. {
                    t!("pro.privacy.short")
                } else {
                    t!("pro.chat.privacy")
                }
            })
            .mx(inset)
            .mt(px(7.))
            .text_size(px(11.))
            .text_color(SUBTLE),
        )
}

fn language_name(code: &str) -> String {
    if code.is_empty() {
        t!("pro.lang.auto")
    } else {
        t!(format!("pro.lang.{code}").as_str())
    }
}

fn language(p: Workspace, source: bool) -> View {
    let current = if source { p.from } else { p.to };
    let trigger = element_ref();
    let open = signal(false);
    let label = if source {
        "pro.source.lang"
    } else {
        "pro.target.lang"
    };
    row()
        .flex_1()
        .min_w(px(0.))
        .h(px(34.))
        .px(px(6.))
        .rounded(px(6.))
        .bg(BAR)
        .border_1()
        .border_color(LINE)
        .cursor_pointer()
        .hover(|s| s.bg(HOVER))
        .element_ref(&trigger)
        .role(AccessibilityRole::Button)
        .label(move || t!(label))
        .on_press(move || open.set(!open.get()))
        .child(
            text(move || language_name(current.get()))
                .flex_1()
                .truncate()
                .text_color(INK)
                .text_size(px(BODY)),
        )
        .child(icon(Icon::Down, 13., SUBTLE))
        .child(when(open, move || {
            let focus = signal(None::<usize>);
            dropdown(&trigger, open, Align::Start).child(
                popup::menu(130.).children(
                    LANGS
                        .into_iter()
                        .enumerate()
                        .filter(move |(_, lang)| source || !lang.is_empty())
                        .map(move |(i, lang)| {
                            popup::menu_item(focus, i)
                                .h(px(30.))
                                .on_press(move || {
                                    current.set(lang);
                                    let _ = Storage::set_item(
                                        if source { "pro.from" } else { "pro.to" },
                                        lang,
                                    );
                                    p.translation.set(None);
                                    if p.translate.failed_read.get().is_none() {
                                        p.translate.error.set(None);
                                    }
                                    open.set(false);
                                })
                                .child(
                                    text(language_name(lang))
                                        .text_size(px(BODY))
                                        .flex_1()
                                        .text_color(INK),
                                )
                                .child(when(
                                    move || current.get() == lang,
                                    || icon(Icon::Check, 14., ACCENT),
                                ))
                        }),
                ),
            )
        }))
        .disabled(p.translate.busy)
}

pub(in crate::shell) fn translation(ui: Ui) -> View {
    // Keep the source, action and output reachable even at minimum height.
    view().flex_1().min_h(px(0.)).child(
        scroll()
            .flex_1()
            .min_h(px(0.))
            .child(translation_content(ui)),
    )
}

fn translation_content(ui: Ui) -> View {
    let p = ui.pro;
    let editing = p.automatic.editing;
    view()
        .px(px(PANEL_INSET))
        .pb(px(10.))
        .gap(px(8.))
        .child(services(ui, Tab::Translate, editing))
        .child(
            row()
                .flex_none()
                .child(language(p, true))
                .child(icon(Icon::Forward, 15., SUBTLE).mx(px(5.)))
                .child(language(p, false)),
        )
        .child(
            view()
                .min_h(px(66.))
                .h(move || px((body_height(ui) * 0.31).clamp(72., 230.)))
                .rounded(px(9.))
                .border_1()
                .border_color(LINE)
                .bg(BAR)
                .child(
                    row()
                        .flex_none()
                        .pl(px(9.))
                        .pr(px(4.))
                        .h(px(33.))
                        .child(
                            text(|| t!("pro.source"))
                                .text_color(SUBTLE)
                                .text_size(px(CONTROL)),
                        )
                        .child(view().ml(px(6.)).flex_1().child(dynamic(move || {
                            match p.source_page.get() {
                                Some(page) => page_link(ui, page),
                                None => view(),
                            }
                        })))
                        .child(
                            small_action("pro.read", move || ui.extract(Tab::Translate, false))
                                .disabled(p.translate.busy),
                        ),
                )
                .child(
                    input()
                        .flex_1()
                        .min_h(px(0.))
                        .multiline(true)
                        .bg(BAR)
                        .text_size(px(HEADING))
                        .text_color(INK)
                        .px(px(9.))
                        .py(px(4.))
                        .value(p.source)
                        .readonly(move || p.translate.busy.get() && !p.config.auto_translate.get())
                        .placeholder(|| t!("pro.paste"))
                        .label(|| t!("pro.source"))
                        .on_change(move |s: &str| ui.set_translation_source(s, None, true)),
                ),
        )
        .child(
            row()
                .gap(px(6.))
                .flex_none()
                .child(
                    text(move || {
                        if p.config.auto_translate.get() {
                            t!("pro.translate.auto_privacy")
                        } else {
                            t!("pro.translate.privacy")
                        }
                    })
                    .flex_1()
                    .min_w(px(0.))
                    .text_color(SUBTLE)
                    .text_size(px(11.)),
                )
                .child(send_button(ui, Tab::Translate, editing)),
        )
        .child(feedback(ui, Tab::Translate))
        .child(
            view()
                .selectable(true)
                .child(when(p.translate.busy, || {
                    text(|| t!("pro.working"))
                        .text_size(px(BODY))
                        .text_color(ACCENT)
                }))
                .child(dynamic(move || {
                    let Some((provider, answer)) = p.translation.get() else {
                        return view();
                    };
                    view()
                        .gap(px(7.))
                        .pb(px(14.))
                        .child(
                            row()
                                .gap(px(5.))
                                .child(
                                    text(format!("{} · {provider}", t!("pro.output")))
                                        .truncate()
                                        .flex_1()
                                        .text_color(SUBTLE)
                                        .text_size(px(CONTROL)),
                                )
                                .child(copy(answer.clone())),
                        )
                        .child(text(answer).text_color(INK).text_size(px(HEADING)))
                })),
        )
}
