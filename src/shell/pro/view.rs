use super::*;

use crate::shell::panel::body_height;
const PANEL_INSET: f32 = 11.;
const BUTTON_INK: AdaptiveColor = AdaptiveColor::rgb(0xffffff, 0x171b2a);
pub(super) const LANGS: [&str; 8] = ["", "ZH", "EN", "JA", "DE", "FR", "ES", "KO"];

// Only the visible tool follows the foreground workspace. Keep the last
// value otherwise, so revisiting an unchanged answer never reparses Markdown
// or assigns a fresh value to the native input.
pub(super) fn held<T: Clone + PartialEq + 'static>(
    shown: Memo<bool>,
    source: Signal<T>,
) -> Signal<T> {
    let local = signal(source.get_untracked());
    effect(move || {
        if shown.get() {
            source.with(|value| {
                if local.with_untracked(|old| old != value) {
                    local.set(value.clone());
                }
            });
        }
    });
    local
}

#[derive(Clone, Copy)]
pub(super) struct PanelVisible(pub(super) Memo<bool>);

// A background job must not change the height of another book's scroll
// content. Commands still target the live job, never these display values.
#[derive(Clone, Copy)]
struct JobDisplay {
    shown: Memo<bool>,
    busy: Signal<bool>,
    reading: Signal<Option<Reading>>,
    failed_read: Signal<Option<bool>>,
    workers: Signal<usize>,
    error: Signal<Option<&'static str>>,
    partial: Signal<String>,
}

impl JobDisplay {
    fn new(shown: Memo<bool>, job: Job) -> Self {
        Self {
            shown,
            busy: held(shown, job.busy),
            reading: held(shown, job.reading),
            failed_read: held(shown, job.failed_read),
            workers: held(shown, job.workers),
            error: held(shown, job.error),
            partial: held(shown, job.partial),
        }
    }
}

// Menus live in a window overlay, outside the hidden panel's subtree.
pub(super) fn menu_open() -> Signal<bool> {
    let open = signal(false);
    if let Some(PanelVisible(shown)) = use_context() {
        effect(move || {
            if !shown.get() {
                open.set(false);
            }
        });
    }
    open
}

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

fn citations(ui: Ui, sources: Vec<Passage>, skipped: Option<usize>) -> View {
    let mut links = view().gap(px(3.));
    if let Some(count) = skipped {
        links = links.child(
            text(move || t!("pro.fulltext.skipped", count = count))
                .text_size(px(CONTROL))
                .text_color(SUBTLE),
        );
    }
    links.children(
        sources
            .into_iter()
            .enumerate()
            .map(move |(idx, source)| citation(ui, source, Some(idx + 1))),
    )
}

pub(super) fn citation(ui: Ui, source: Passage, number: Option<usize>) -> View {
    let page = source.page.saturating_add(1);
    let title = move || match number {
        Some(n) => format!("[{n}] {}", t!("find.page", page = page)),
        None => t!("find.page", page = page),
    };
    let snippet: String = source.text.chars().take(72).collect();
    row()
        .gap(px(6.))
        .h(px(26.))
        .px(px(6.))
        .rounded(px(5.))
        .cursor_pointer()
        .role(AccessibilityRole::Button)
        .label(title)
        .hover(|s| s.bg(HOVER))
        .on_press(move || ui.viewport.command("showPassage", json!(source)))
        .child(text(title).text_size(px(CONTROL)).text_color(ACCENT))
        .child(
            text(snippet.replace(['\r', '\n'], " "))
                .flex_1()
                .truncate()
                .text_size(px(CONTROL))
                .text_color(SUBTLE),
        )
}

fn services(ui: Ui, tab: Tab, editing: Signal<bool>, shown: Memo<bool>) -> View {
    let p = ui.pro;
    // Global settings can change the engine or remove the instance behind
    // this panel. Discard its pending model edit before showing the dialog.
    effect(move || {
        if !shown.get() || ui.settings.get() {
            editing.set(false);
        } else if tab == Tab::Translate {
            p.automatic.editing.set(editing.get());
        }
    });
    let mut line = row()
        .flex_none()
        .gap(px(4.))
        .h(px(39.))
        .child(config::selector(ui, tab, editing));
    if tab == Tab::Chat {
        line = line.child(when(
            move || {
                shown.get()
                    && p.ai_mode.get() == AiMode::Chat
                    && !editing.get()
                    && p.turns.with(|t| !t.is_empty())
            },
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

fn feedback(ui: Ui, tab: Tab, job: JobDisplay) -> View {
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
                        action(|| t!("pro.dismiss"), move || ui.pro.job(tab).cancel())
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

fn send_button(ui: Ui, tab: Tab, editing: Signal<bool>, job: JobDisplay) -> View {
    let p = ui.pro;
    view().flex_none().child(dynamic(move || {
        if job.busy.get() {
            return small_action("pro.stop", move || p.job(tab).stop()).bg(TINT);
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
            !job.shown.get()
                || editing.get()
                || job.reading.get().is_some()
                || (tab == Tab::Chat
                    && p.preferences.remember.get()
                    && ui.state.with(|s| s.identifying))
                || (tab == Tab::Chat && job.workers.get() >= 2)
                || input.with(|s| s.trim().is_empty())
        })
    }))
}

pub(in crate::shell) fn chat(ui: Ui, shown: Memo<bool>) -> View {
    provide_context(PanelVisible(shown));
    let p = ui.pro;
    p.preferences.restore_when_ready(ui, shown);
    let active = held(shown, p.ai_mode);
    let editing = signal(false);
    view()
        .flex_1()
        .min_h(px(0.))
        .child(
            view()
                .flex_none()
                .px(px(PANEL_INSET))
                .pb(px(8.))
                .gap(px(4.))
                .child(services(ui, Tab::Chat, editing, shown))
                .child(row().child(settings::panel_choices(
                    ui,
                    "pro.tools",
                    active,
                    [
                        (AiMode::Chat, "pro.chat"),
                        (AiMode::Summary, "pro.summary.title"),
                    ],
                    move |active| p.ai_mode.set(active),
                ))),
        )
        .child(dynamic(move || match active.get() {
            AiMode::Chat => conversation(ui, shown, editing),
            AiMode::Summary => summary::panel(ui, shown, editing),
        }))
}

fn conversation(ui: Ui, shown: Memo<bool>, editing: Signal<bool>) -> View {
    let p = ui.pro;
    let composer = element_ref();
    #[cfg(feature = "bench-stages")]
    p.observe_editor(composer, shown);
    let turns = held(shown, p.turns);
    let job = JobDisplay::new(shown, p.chat);
    let JobDisplay {
        partial,
        busy,
        error,
        ..
    } = job;
    let progress = held(shown, p.chat.progress);
    let whole = held(shown, p.whole);
    let excerpt = held(shown, p.excerpt);
    let inset = px(PANEL_INSET);
    let page = signal(None);
    effect(move || {
        if shown.get() {
            page.set(ui.state.with(|s| (s.panel_width >= 272).then_some(s.page)));
        }
    });
    view()
        .flex_1()
        .min_h(px(0.))
        .pb(px(10.))
        .child(
            // The scrollbar overlays the scroll view. Keep the gutter inside
            // it so the thumb uses the panel margin, clear of text and actions.
            p.transcript(shown).flex_1().min_h(px(0.)).child(
                view()
                    .px(inset)
                    .gap(px(12.))
                    .pb(px(12.))
                    .child(when(
                        move || {
                            turns.with(Vec::is_empty)
                                && !busy.get()
                                && partial.with(String::is_empty)
                                && error.get().is_none()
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
                        #[cfg(feature = "bench-stages")]
                        if !turns.with_untracked(Vec::is_empty) {
                            p.observe_answer();
                        }
                        view()
                            .gap(px(14.))
                            .selectable(true)
                            .children(turns.get().into_iter().map(move |turn| {
                                let mut question = view()
                                    .ml(px(18.))
                                    .bg(TINT)
                                    .p(px(10.))
                                    .gap(px(6.))
                                    .rounded(px(9.));
                                if let Some(excerpt) = turn.excerpt {
                                    question = question.child(page_link(ui, excerpt.page)).child(
                                        text(excerpt.text)
                                            .truncate()
                                            .text_size(px(CONTROL))
                                            .text_color(SUBTLE),
                                    );
                                }
                                let finding = signal(false);
                                let answer = view()
                                    .gap(px(7.))
                                    .child(question.child(
                                        text(turn.question).text_size(px(HEADING)).text_color(INK),
                                    ))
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
                                            .child(
                                                tool_button(
                                                    Icon::Search,
                                                    || t!("pro.chat.find"),
                                                    move || finding.update(|v| *v = !*v),
                                                )
                                                .size(px(25.)),
                                            )
                                            .child(copy(turn.answer.clone())),
                                    )
                                    .child(markdown::answer(turn.answer, Some(finding)));
                                if turn.sources.is_empty() {
                                    answer
                                } else {
                                    answer.child(citations(ui, turn.sources, turn.skipped))
                                }
                            }))
                    }))
                    .child(dynamic(move || {
                        let partial = partial.get();
                        if partial.is_empty() {
                            return if busy.get() {
                                view().child(
                                    text(move || match progress.get() {
                                        Some((done, total)) => {
                                            t!("pro.fulltext.progress", done = done, total = total)
                                        }
                                        None => t!("pro.chat.generating"),
                                    })
                                    .text_color(ACCENT)
                                    .text_size(px(BODY)),
                                )
                            } else {
                                view()
                            };
                        }
                        let mut response = view().gap(px(5.));
                        if !busy.get() {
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
                        response.child(markdown::answer(partial, None))
                    }))
                    .child(feedback(ui, Tab::Chat, job)),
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
                .child(when(whole, move || {
                    row()
                        .gap(px(6.))
                        .child(
                            text(|| t!("pro.fulltext.pages"))
                                .text_size(px(CONTROL))
                                .text_color(SUBTLE),
                        )
                        .child(
                            p.editor(p.page_range, element_ref(), |o| &mut o.pages)
                                .flex_1()
                                .min_w(px(0.))
                                .border_1()
                                .border_color(LINE)
                                .px(px(7.))
                                .rounded(px(5.))
                                .h(px(26.))
                                .text_size(px(CONTROL))
                                .text_color(INK)
                                .label(|| t!("pro.fulltext.pages"))
                                .placeholder(|| t!("pro.fulltext.example"))
                                .max_length(128)
                                .readonly(busy)
                                .on_change(move |s: &str| {
                                    if !shown.get_untracked() {
                                        return;
                                    }
                                    p.page_range.set(s.into());
                                    p.chat.error.set(None);
                                })
                                .on_submit(move |_: &str| {
                                    if shown.get_untracked() {
                                        composer.focus();
                                    }
                                }),
                        )
                }))
                .child(dynamic(move || {
                    let Some(excerpt) = excerpt.get() else {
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
                                .disabled(busy)
                                .child(icon(Icon::Close, 13., SUBTLE)),
                        )
                }))
                .child(
                    p.editor(p.question, composer, |o| &mut o.question)
                        .multiline(true)
                        .h(move || px(if body_height(ui) < 344. { 34. } else { 60. }))
                        .bg(BAR)
                        .px(px(3.))
                        .py(px(4.))
                        .text_size(px(HEADING))
                        .text_color(INK)
                        .placeholder(|| t!("pro.chat.send"))
                        .label(|| t!("pro.chat.send"))
                        .readonly(busy)
                        .submit_behavior(SubmitBehavior::Submit)
                        .on_change(move |s: &str| {
                            if !shown.get_untracked() {
                                return;
                            }
                            p.question.set(s.into());
                            if !p.chat.busy.get_untracked() {
                                p.chat.partial.set(String::new());
                            }
                            if p.chat.failed_read.get().is_none() {
                                p.chat.error.set(None);
                            }
                        })
                        .on_submit(move |_: &str| {
                            if shown.get_untracked() && !editing.get_untracked() {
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
                                .disabled(busy)
                                .on_press(move || ui.extract(Tab::Chat, false))
                                .child(icon(Icon::Document, 15., ACCENT))
                                .child(
                                    text(move || match page.get() {
                                        None => t!("pro.chat.attach"),
                                        Some(n) => format!("{} · {n}", t!("pro.chat.attach")),
                                    })
                                    .text_color(ACCENT)
                                    .truncate()
                                    .flex_1()
                                    .text_size(px(CONTROL)),
                                ),
                        )
                        .child(
                            small_action("pro.fulltext", move || {
                                p.chat.cancel();
                                p.excerpt.set(None);
                                p.page_range.set(String::new());
                                p.whole.set(!p.whole.get_untracked());
                                composer.focus();
                            })
                            .disabled(busy)
                            .bg(move || if whole.get() { TINT } else { CLEAR })
                            .hover(|s| s.bg(move || if whole.get() { TINT } else { HOVER })),
                        )
                        .child(chat_settings::prompt_menu(ui, composer))
                        .child(send_button(ui, Tab::Chat, editing, job)),
                ),
        )
        .child(
            text(move || {
                if whole.get() {
                    t!("pro.fulltext.privacy")
                } else if body_height(ui) < 344. {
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

fn language(p: Workspace, source: bool, job: JobDisplay) -> View {
    let current = if source { p.from } else { p.to };
    let selected = held(job.shown, current);
    let trigger = element_ref();
    let open = menu_open();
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
            text(move || language_name(selected.get()))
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
                                    if current.get_untracked() != lang {
                                        p.book.reset();
                                    }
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
        .disabled(job.busy)
}

pub(in crate::shell) fn translation(ui: Ui, shown: Memo<bool>) -> View {
    provide_context(PanelVisible(shown));
    let p = ui.pro;
    let editing = signal(false);
    let job = JobDisplay::new(shown, p.translate);
    let mode = held(shown, p.book.mode);
    let header = move || translation_header(ui, shown, editing, job, mode);
    view().flex_1().min_h(px(0.)).child(
        when(
            move || mode.get() == book::Mode::Parallel,
            move || book::parallel_panel(ui, shown, editing, header()),
        )
        .otherwise(move || {
            // Keep the source, action and output reachable even at minimum height.
            p.translation_scroll(shown)
                .flex_1()
                .min_h(px(0.))
                .child(header())
                .child(
                    view().px(px(PANEL_INSET)).pb(px(10.)).child(
                        when(
                            move || mode.get() == book::Mode::Document,
                            move || book::controls(ui, shown, editing),
                        )
                        .otherwise(move || single_translation(ui, shown, editing, job)),
                    ),
                )
        }),
    )
}

fn translation_header(
    ui: Ui,
    shown: Memo<bool>,
    editing: Signal<bool>,
    job: JobDisplay,
    mode: Signal<book::Mode>,
) -> View {
    let p = ui.pro;
    view()
        .px(px(PANEL_INSET))
        .pb(px(8.))
        .gap(px(8.))
        .child(services(ui, Tab::Translate, editing, shown))
        .child(
            row()
                .flex_none()
                .child(language(p, true, job))
                .child(icon(Icon::Forward, 15., SUBTLE).mx(px(5.)))
                .child(language(p, false, job)),
        )
        .child(row().child(settings::panel_choices(
            ui,
            "pro.translate",
            mode,
            [
                (book::Mode::Single, "pro.book.single"),
                (book::Mode::Document, "pro.book.title"),
                (book::Mode::Parallel, "pro.parallel.title"),
            ],
            move |next| {
                if next != p.book.mode.get_untracked() {
                    ui.cancel_tool(Tab::Translate);
                    if next == book::Mode::Document {
                        p.book.review_shared_answers();
                    }
                    p.book.mode.set(next);
                }
            },
        )))
}

fn single_translation(ui: Ui, shown: Memo<bool>, editing: Signal<bool>, job: JobDisplay) -> View {
    let p = ui.pro;
    let source_page = held(shown, p.source_page);
    let translation = held(shown, p.translation);
    let editor = element_ref();
    #[cfg(feature = "bench-stages")]
    p.observe_editor(editor, shown);
    view()
        .gap(px(8.))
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
                            match source_page.get() {
                                Some(page) => page_link(ui, page),
                                None => view(),
                            }
                        })))
                        .child(
                            small_action("pro.read", move || ui.extract(Tab::Translate, false))
                                .disabled(job.busy),
                        ),
                )
                .child(
                    p.editor(p.source, editor, |o| &mut o.source)
                        .flex_1()
                        .min_h(px(0.))
                        .multiline(true)
                        .bg(BAR)
                        .text_size(px(HEADING))
                        .text_color(INK)
                        .px(px(9.))
                        .py(px(4.))
                        .readonly(move || job.busy.get() && !p.config.auto_translate.get())
                        .placeholder(|| t!("pro.paste"))
                        .label(|| t!("pro.source"))
                        .on_change(move |s: &str| {
                            if shown.get_untracked() {
                                ui.set_translation_source(s, None, true);
                            }
                        }),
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
                .child(send_button(ui, Tab::Translate, editing, job)),
        )
        .child(feedback(ui, Tab::Translate, job))
        .child(
            view()
                .selectable(true)
                .child(when(job.busy, || {
                    text(|| t!("pro.working"))
                        .text_size(px(BODY))
                        .text_color(ACCENT)
                }))
                .child(dynamic(move || {
                    let Some((provider, answer)) = translation.get() else {
                        return view();
                    };
                    #[cfg(feature = "bench-stages")]
                    p.observe_answer();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn returning_to_an_unchanged_answer_does_not_rebuild_it() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let (owner, (shown, source, local, paints)) = nsh_core::element::create_root(|| {
            let shown = signal(true);
            let source = signal("first");
            let local = held(computed(move || shown.get()), source);
            let paints = stored(Vec::new());
            effect(move || paints.with(|values| values.push(local.get())));
            (shown, source, local, paints)
        });
        batch(|| {
            source.set("another book");
            shown.set(false);
        });
        assert_eq!(local.get(), "first");
        batch(|| {
            shown.set(true);
            source.set("first");
        });
        assert_eq!(paints.get(), ["first"]);
        shown.set(false);
        source.set("finished in background");
        shown.set(true);
        assert_eq!(paints.get(), ["first", "finished in background"]);
        owner.dispose();
    }
}
