//! The model is always the user's draft. Catalog entries are suggestions,
//! never a constraint on what can be tested or saved.
use super::*;

const ROW: f32 = 31.;
const LOADING: &str = "pro.models.loading";

#[derive(Clone, Copy)]
struct Picker {
    owner: Owner,
    open: Signal<bool>,
    query: Signal<String>,
    names: Signal<Vec<String>>,
    status: Signal<&'static str>,
    pending: Pending,
    cursor: Signal<Option<usize>>,
    scroll: ElementRef,
    input: ElementRef,
}

impl Picker {
    fn load(self, form: Form, ui: Ui) {
        if form.busy() || self.status.get_untracked() == LOADING {
            return;
        }
        let (connection, key) = match form.inputs() {
            Ok(draft) => draft,
            Err(error) => {
                self.status.set(error);
                return;
            }
        };
        let service = ui.pro.config.service_for(form.source, connection, key);
        self.status.set(LOADING);
        self.cursor.set(None);
        // Refresh can be pressed inside a transient overlay. Keep the request
        // tied to the settings page, so closing the overlay doesn't strand it.
        self.owner.run(|| {
            self.pending.run(
                move |cancel| pro_service::list_models(service()?, cancel),
                move |result| match result {
                    Ok(names) => {
                        self.names.set(names);
                        self.status.set("");
                    }
                    Err(error) => self.status.set(error),
                },
            );
        });
    }

    fn show(self, form: Form, ui: Ui) {
        if self.open.get_untracked() || form.busy() {
            return;
        }
        self.query.set(String::new());
        self.cursor.set(None);
        self.open.set(true);
        if self.names.with(Vec::is_empty) {
            self.load(form, ui);
        }
    }

    fn choose(self, form: Form, ui: Ui, name: &str) {
        if !name.is_empty() {
            form.edit(form.model, name);
            if form.tool.is_some() {
                form.save(ui);
            }
        }
        self.open.set(false);
    }

    fn menu(self, form: Form, ui: Ui, anchor: ElementRef, width: Signal<Points>) -> Overlay {
        let room = signal(ROW * 7.);
        let filtered = computed(move || {
            let query = self.query.get().trim().to_lowercase();
            self.names.with(|names| {
                names
                    .iter()
                    .filter(|s| query.is_empty() || s.to_lowercase().contains(&query))
                    .cloned()
                    .collect::<Vec<_>>()
            })
        });
        let count = move || filtered.with(Vec::len);
        let name = move |i| filtered.with(|names| names.get(i).cloned().unwrap_or_default());
        let height = move || px(room.get().min(count() as f32 * ROW));
        for (key, up) in [("up", true), ("down", false)] {
            on_key_with(
                key,
                KeyOptions {
                    when: When::Always,
                    for_focus: true,
                    repeat: true,
                    ..Default::default()
                },
                move |_| {
                    let n = count();
                    if n == 0 {
                        return;
                    }
                    let i = match self.cursor.get() {
                        Some(i) if up => (i + n - 1) % n,
                        Some(i) => (i + 1) % n,
                        None if up => n - 1,
                        None => 0,
                    };
                    self.cursor.set(Some(i));
                    let offset = i as f32 * ROW - (height().0 - ROW) / 2.;
                    self.scroll.scroll_to_offset(px(offset.max(0.)), false);
                },
            );
        }
        on_key_with(
            "enter",
            KeyOptions {
                when: When::Always,
                for_focus: true,
                ..Default::default()
            },
            move |_| {
                if let Some(i) = self.cursor.get() {
                    self.choose(form, ui, &name(i));
                } else if form.tool.is_some() {
                    form.save(ui);
                } else {
                    self.open.set(false);
                }
            },
        );
        for key in ["tab", "shift+tab"] {
            on_key_with(
                key,
                KeyOptions {
                    when: When::Always,
                    pass_through: true,
                    ..Default::default()
                },
                move |_| self.open.set(false),
            );
        }
        let items = list(count, move |at| {
            let id = move || name(at.index());
            let selected = move || form.model.with(|m| m == &id());
            row()
                .h(px(ROW))
                .px(px(9.))
                .rounded(px(4.))
                .cursor_pointer()
                .role(AccessibilityRole::Option)
                .label(id)
                .accessibility_state(move || AccessibilityState {
                    selected: selected(),
                    ..Default::default()
                })
                .bg(move || {
                    if self.cursor.get() == Some(at.index()) {
                        TINT
                    } else {
                        CLEAR
                    }
                })
                .hover(|s| s.bg(HOVER))
                .on_press(move || self.choose(form, ui, &id()))
                .child(
                    text(id)
                        .flex_1()
                        .truncate()
                        .text_size(px(BODY))
                        .text_color(move || if selected() { ACCENT } else { INK }),
                )
                .child(when(selected, || icon(Icon::Check, 14., ACCENT)))
        })
        .element_ref(&self.scroll)
        .estimated_item_size(px(ROW))
        .h(height);
        let status = move || match self.status.get() {
            "" if count() == 0 => t!("pro.models.no_match"),
            "" => t!("pro.models.hint", count = count()),
            key => t!(key),
        };
        let footer = row()
            .pl(px(9.))
            .gap(px(4.))
            .child(
                text(status)
                    .flex_1()
                    .text_size(px(CONTROL))
                    .text_color(SUBTLE),
            )
            .child(
                popup::command("pro.models.refresh", ACCENT, move || {
                    self.input.focus();
                    self.load(form, ui);
                })
                .focusable(false)
                .disabled(move || self.status.get() == LOADING)
                .disabled_style(|s| s.opacity(0.4))
                .hover(|s| s.bg(HOVER)),
            );
        dropdown(&anchor, self.open, Align::Start)
            .offset(px(4.))
            .on_position(move |p: &nsh_core::element::OverlayPosition| {
                room.set((p.available.height.0 - 64.).clamp(ROW, ROW * 7.));
            })
            .child(
                popup::menu(300.)
                    .w(move || px(width.get().0.max(276.)))
                    .role(AccessibilityRole::Listbox)
                    .child(items)
                    .child(when(
                        move || count() > 0,
                        || crate::shell::view().h(px(1.)).my(px(3.)).bg(popup::RULE),
                    ))
                    .child(footer),
            )
    }
}

pub(super) fn view(form: Form, ui: Ui) -> View {
    let picker = Picker {
        owner: Owner::current(),
        open: signal(false),
        query: signal(String::new()),
        names: signal(Vec::new()),
        status: signal(""),
        pending: Pending::new(),
        cursor: signal(None),
        scroll: element_ref(),
        input: element_ref(),
    };
    let busy = computed(move || form.busy());
    effect(move || {
        // Lists can be tenant-specific even for two keys at the same URL.
        form.endpoint.with(|_| ());
        form.key.with(|_| ());
        ui.pro.config.proxy.with(|_| ());
        busy.get();
        picker.pending.cancel();
        picker.names.set(Vec::new());
        picker.status.set("");
        picker.open.set(false);
    });
    if form.tool.is_some() {
        set_timeout(Duration::from_millis(32), move || picker.input.focus());
    }
    let anchor = element_ref();
    let width = signal(px(300.));
    let field = crate::shell::field()
        .element_ref(&picker.input)
        .flex_1()
        .min_w(px(0.))
        .pr(px(32.))
        .role(AccessibilityRole::Combobox)
        .accessibility_state(move || AccessibilityState {
            expanded: Some(picker.open.get()),
            has_popup: true,
            ..Default::default()
        })
        .label(|| t!("pro.config.model"))
        .placeholder(|| t!("pro.models.placeholder"))
        .auto_correct(false)
        .disabled(busy)
        .value(form.model)
        .on_focus(move || picker.show(form, ui))
        .on_press(move || picker.show(form, ui))
        .on_change(move |value: &str| {
            form.edit(form.model, value);
            picker.show(form, ui);
            picker.query.set(value.to_owned());
            picker.cursor.set(None);
            picker.scroll.scroll_to_offset(px(0.), false);
        })
        .on_submit(move |_: &str| {
            if picker.open.get_untracked() {
                picker.open.set(false);
            } else {
                form.save(ui);
            }
        });
    row()
        .flex_1()
        .min_w(px(0.))
        .element_ref(&anchor)
        .on_layout(move |b: &Bounds<Points>| width.set(b.size.width))
        .child(field)
        .child(
            action(
                || t!("pro.models.show"),
                move || {
                    if picker.open.get_untracked() {
                        picker.open.set(false);
                    } else {
                        picker.input.focus();
                        picker.show(form, ui);
                    }
                },
            )
            .absolute()
            .right(px(2.))
            .size(px(26.))
            .rounded(px(4.))
            .focusable(false)
            .disabled(busy)
            .child(icon(Icon::Down, 15., SUBTLE)),
        )
        .child(when(picker.open, move || {
            picker.menu(form, ui, anchor, width)
        }))
}
