//! Quick actions only edit the question. They never start a request.
use super::view::{primary, small_action};
use super::*;

const HISTORY: &str = "reader.pro.remember_chat";
const PROMPTS: &str = "reader.pro.prompts.v1";
const BUILTINS: [(&str, &str); 4] = [
    ("pro.prompt.explain", "pro.prompt.explain_text"),
    ("pro.prompt.summarize", "pro.prompt.summarize_text"),
    ("pro.prompt.rewrite", "pro.prompt.rewrite_text"),
    ("pro.prompt.extract", "pro.prompt.extract_text"),
];

#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct Prompt {
    name: String,
    body: String,
}

#[derive(Clone, Copy)]
pub(super) struct Preferences {
    pub(super) remember: Signal<bool>,
    pub(super) has_saved: Signal<bool>,
    prompts: Signal<Vec<Prompt>>,
}

impl Preferences {
    pub(super) fn new() -> Self {
        Self {
            remember: signal(Storage::get_item(HISTORY).as_deref() == Some("true")),
            has_saved: signal(archive::has_saved()),
            prompts: signal(
                Storage::get_item(PROMPTS)
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or_default(),
            ),
        }
    }

    pub(super) fn document(self, ui: Ui) -> Option<Revision> {
        self.remember
            .get()
            .then(|| ui.state.with(|s| s.fingerprint))
            .flatten()
    }

    pub(super) fn migrate(self, ui: Ui) {
        if !crate::perf::isolated()
            && let Some(id) = self.document(ui)
            && let Some(old) = ui.state.with_untracked(|s| s.revision)
            && let Err(key) = archive::migrate(old, id)
        {
            show_error(t!("pro.chat"), t!(key));
        }
    }

    pub(super) fn restore_when_ready(self, ui: Ui, shown: Memo<bool>) {
        // Do not load text from a locked PDF until it has actually opened.
        let checked = std::cell::Cell::new(None);
        effect(move || {
            if !shown.get() {
                return;
            }
            let Some(revision) = self.document(ui) else {
                checked.set(None);
                return;
            };
            if checked.replace(Some(revision)) == Some(revision) {
                return;
            }
            let p = ui.pro;
            if p.turns.with_untracked(Vec::is_empty) && !p.chat.busy.get_untracked() {
                match archive::load(revision) {
                    Ok(turns) if !turns.is_empty() => {
                        p.saved.replace(true);
                        p.turns.set(turns);
                    }
                    Ok(_) => {}
                    Err(key) => show_error(t!("pro.chat"), t!(key)),
                }
            }
        });
    }

    fn save(self, prompts: Vec<Prompt>) -> bool {
        if !storage_mode::can_save()
            || Storage::set_item(PROMPTS, serde_json::to_string(&prompts).unwrap()).is_err()
        {
            show_error(t!("pro.prompts"), t!("pro.config.storage"));
            return false;
        }
        self.prompts.set(prompts);
        true
    }
}

fn prepare_question(draft: &str, prompt: &str) -> String {
    if draft.trim().is_empty() || draft.trim() == prompt {
        prompt.to_owned()
    } else if draft
        .strip_prefix(prompt)
        .is_some_and(|s| s.starts_with('\n'))
    {
        draft.to_owned()
    } else {
        format!("{prompt}\n{draft}")
    }
}

pub(super) fn prompt_menu(ui: Ui, composer: ElementRef) -> View {
    let p = ui.pro;
    let anchor = element_ref();
    let open = view::menu_open();
    action(|| t!("pro.prompts"), move || open.set(!open.get()))
        .size(px(28.))
        .element_ref(&anchor)
        .disabled(p.chat.busy)
        .child(icon(Icon::Prompt, 17., ACCENT))
        .child(when(open, move || {
            let focus = signal(None);
            let room = signal(230.);
            let custom = p.preferences.prompts.get();
            let commands = BUILTINS
                .into_iter()
                .map(|(title, body)| (t!(title), t!(body)))
                .chain(custom.into_iter().map(|item| (item.name, item.body)));
            let entries = commands.enumerate().map(move |(i, (label, prompt))| {
                popup::menu_item(focus, i)
                    .h(px(32.))
                    .flex_none()
                    .label(label.clone())
                    .on_press(move || {
                        open.set(false);
                        if p.chat.busy.get_untracked() {
                            return;
                        }
                        p.question
                            .update(|draft| *draft = prepare_question(draft, &prompt));
                        p.chat.partial.set(String::new());
                        if p.chat.failed_read.get_untracked().is_none() {
                            p.chat.error.set(None);
                        }
                        composer.focus();
                    })
                    .child(
                        text(label)
                            .flex_1()
                            .truncate()
                            .text_size(px(BODY))
                            .text_color(INK),
                    )
            });
            dropdown(&anchor, open, Align::End)
                .offset(px(4.))
                .on_position(move |pos: &nsh_core::element::OverlayPosition| {
                    room.set((pos.available.height.0 - 24.).clamp(62., 270.));
                })
                .child(
                    popup::menu(182.).child(
                        scroll()
                            .max_h(move || px(room.get()))
                            .child(view().pr(px(5.)).children(entries)),
                    ),
                )
        }))
}

fn history_settings(ui: Ui) -> View {
    let prefs = ui.pro.preferences;
    let confirm = signal(false);
    view()
        .child(settings::switch_with(
            "pro.history.keep",
            "pro.history.hint",
            prefs.remember,
            move |enable| {
                if !storage_mode::can_save()
                    || Storage::set_item(HISTORY, enable.to_string()).is_err()
                {
                    show_error(t!("pro.chat"), t!("pro.config.storage"));
                    return;
                }
                confirm.set(false);
                prefs.remember.set(enable);
                if enable {
                    prefs.migrate(ui);
                }
            },
        ))
        .child(when(prefs.has_saved, move || {
            row().justify_end().child(dynamic(move || {
                if !confirm.get() {
                    return small_action("pro.history.clear", move || confirm.set(true));
                }
                row()
                    .gap(px(6.))
                    .child(small_action("pro.prompt.cancel", move || {
                        confirm.set(false)
                    }))
                    .child(primary("pro.history.confirm", move || {
                        if let Err(key) = archive::clear_all() {
                            show_error(t!("pro.chat"), t!(key));
                            return;
                        }
                        ui.pro.clear_session();
                        ui.viewport.command("clearPassage", json!(true));
                        ui.pro.deferred.with(|waiting| {
                            if let Some(doc) = waiting {
                                doc.clear_chat();
                            }
                        });
                        ui.panel.clear_suspended_chats(None);
                        prefs.has_saved.set(false);
                    }))
            }))
        }))
}

fn editor(prefs: Preferences, editing: Signal<Option<usize>>, index: usize) -> View {
    let prompts = prefs.prompts.get_untracked();
    let item = prompts.get(index);
    let name = signal(item.map(|v| v.name.clone()).unwrap_or_default());
    let body = signal(item.map(|v| v.body.clone()).unwrap_or_default());
    let error = signal(false);
    let save = move || {
        let name = name.get_untracked().trim().to_owned();
        let body = body.get_untracked().trim().to_owned();
        if name.is_empty() || body.is_empty() {
            return;
        }
        if prompts
            .iter()
            .enumerate()
            .any(|(i, v)| i != index && v.name == name)
            || BUILTINS.iter().any(|(key, _)| t!(*key) == name)
        {
            error.set(true);
            return;
        }
        let mut next = prompts.clone();
        let item = Prompt { name, body };
        if index == next.len() {
            next.push(item)
        } else {
            next[index] = item;
        }
        if prefs.save(next) {
            editing.set(None);
        }
    };
    view()
        .gap(px(7.))
        .child(
            field()
                .label(|| t!("pro.prompt.name"))
                .placeholder(|| t!("pro.prompt.name"))
                .value(name)
                .max_length(32)
                .on_change(move |s: &str| {
                    name.set(s.into());
                    error.set(false);
                }),
        )
        .child(
            field()
                .multiline(true)
                .h(px(72.))
                .py(px(6.))
                .label(|| t!("pro.prompt.body"))
                .placeholder(|| t!("pro.prompt.body"))
                .value(body)
                .max_length(4096)
                .on_change(move |s: &str| body.set(s.into())),
        )
        .child(when(error, || {
            text(|| t!("pro.prompt.duplicate"))
                .text_color(ACCENT)
                .text_size(px(CONTROL))
        }))
        .child(
            row()
                .justify_end()
                .gap(px(6.))
                .child(small_action("pro.prompt.cancel", move || editing.set(None)))
                .child(primary("pro.config.save", save).disabled(move || {
                    name.with(|s| s.trim().is_empty()) || body.with(|s| s.trim().is_empty())
                })),
        )
}

pub(super) fn settings(ui: Ui) -> View {
    let prefs = ui.pro.preferences;
    let editing = signal(None);
    let deleting = signal(None);
    view()
        .gap(px(8.))
        .child(history_settings(ui))
        .child(view().h(px(1.)).bg(popup::RULE))
        .child(
            row()
                .child(
                    text(|| t!("pro.prompts"))
                        .flex_1()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(BODY))
                        .text_color(INK),
                )
                .child(when(
                    move || editing.get().is_none(),
                    move || {
                        small_action("pro.prompt.new", move || {
                            deleting.set(None);
                            editing.set(Some(prefs.prompts.with_untracked(Vec::len)));
                        })
                        .bg(TINT)
                    },
                )),
        )
        .child(
            text(|| t!("pro.prompt.hint"))
                .text_size(px(CONTROL))
                .text_color(SUBTLE),
        )
        .child(dynamic(move || {
            if let Some(index) = editing.get() {
                return editor(prefs, editing, index);
            }
            let removing = deleting.get();
            view().children(
                prefs
                    .prompts
                    .get()
                    .into_iter()
                    .enumerate()
                    .map(move |(i, item)| {
                        let controls = if removing == Some(i) {
                            row()
                                .gap(px(5.))
                                .child(small_action("pro.prompt.cancel", move || {
                                    deleting.set(None)
                                }))
                                .child(
                                    small_action("pro.config.confirm_delete", move || {
                                        let mut next = prefs.prompts.get_untracked();
                                        next.remove(i);
                                        if prefs.save(next) {
                                            deleting.set(None);
                                        }
                                    })
                                    .bg(TINT),
                                )
                        } else {
                            row()
                                .child(
                                    action(
                                        || t!("pro.prompt.edit"),
                                        move || {
                                            deleting.set(None);
                                            editing.set(Some(i));
                                        },
                                    )
                                    .child(icon(
                                        Icon::Edit,
                                        16.,
                                        SUBTLE,
                                    )),
                                )
                                .child(
                                    action(
                                        || t!("pro.config.delete"),
                                        move || deleting.set(Some(i)),
                                    )
                                    .child(icon(
                                        Icon::Trash,
                                        16.,
                                        SUBTLE,
                                    )),
                                )
                        };
                        row()
                            .gap(px(6.))
                            .child(
                                text(item.name)
                                    .truncate()
                                    .flex_1()
                                    .text_size(px(BODY))
                                    .text_color(INK),
                            )
                            .child(controls)
                    }),
            )
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_keeps_a_draft_and_is_not_repeated_on_a_second_press() {
        assert_eq!(prepare_question(" ", "解释"), "解释");
        let draft = prepare_question("保留单位\n和数字", "解释");
        assert_eq!(draft, "解释\n保留单位\n和数字");
        assert_eq!(prepare_question(&draft, "解释"), draft);
        assert_eq!(prepare_question("解释", "解释"), "解释");
    }
}
