//! One compact menu for saved instances. Opening it never queries a provider.
//! The editable model picker is mounted only for an explicit model change.
use super::*;

#[derive(Clone, Copy)]
enum Target {
    Editor(u64),
    Tool(Tab),
}

impl Target {
    fn label(self, config: Config) -> String {
        match self {
            Self::Editor(id) => config.catalog.with(|c| {
                c.find(id)
                    .map(|i| i.name.clone())
                    .unwrap_or_else(|| t!("pro.config.new"))
            }),
            Self::Tool(tab) => config
                .route(tab)
                .map(|r| r.label)
                .unwrap_or_else(|| t!("pro.config.select")),
        }
    }
}

pub(super) fn editor(ui: Ui, id: u64) -> View {
    trigger(ui, Target::Editor(id), signal(false))
}

pub(in crate::shell::pro) fn selector(ui: Ui, tab: Tab, editing: Signal<bool>) -> View {
    let config = ui.pro.config;
    view().flex_1().min_w(px(0.)).child(dynamic(move || {
        if editing.get()
            && let Some(route) = config.route(tab)
            && !route.deepl()
        {
            let mut form = Form::new(config, route.source);
            form.tool = Some((tab, editing));
            form.model.set(route.connection.model);
            return row()
                .gap(px(2.))
                .child(picker::view(form, ui))
                .child(
                    action(|| t!("pro.config.apply"), move || form.save(ui))
                        .size(px(24.))
                        .child(icon(Icon::Check, 16., ACCENT)),
                )
                .child(
                    action(|| t!("pro.dismiss"), move || editing.set(false))
                        .size(px(24.))
                        .child(icon(Icon::Close, 15., SUBTLE)),
                );
        }
        trigger(ui, Target::Tool(tab), editing)
    }))
}

fn trigger(ui: Ui, target: Target, editing: Signal<bool>) -> View {
    let config = ui.pro.config;
    let open = super::super::view::menu_open();
    let anchor = element_ref();
    row()
        .h(px(32.))
        .flex_grow(1.)
        .min_w(px(0.))
        .px(px(8.))
        .gap(px(4.))
        .bg(BAR)
        .rounded(px(5.))
        .border_1()
        .border_color(LINE)
        .cursor_pointer()
        .hover(|s| s.bg(HOVER))
        .element_ref(&anchor)
        .role(AccessibilityRole::Button)
        .label(move || target.label(config))
        .tooltip(hint(move || target.label(config)))
        .accessibility_state(move || AccessibilityState {
            expanded: Some(open.get()),
            has_popup: true,
            ..Default::default()
        })
        .disabled(move || {
            config.ai_status.get() == SAVING
                || (matches!(target, Target::Editor(_))
                    && config.catalog.with(|c| c.entries.is_empty()))
        })
        .on_press(move || open.set(!open.get()))
        .child(
            text(move || target.label(config))
                .flex_1()
                .min_w(px(0.))
                .truncate()
                .text_size(px(BODY))
                .text_color(INK),
        )
        .child(icon(Icon::Down, 14., SUBTLE))
        .child(when(open, move || {
            let room = signal(250.);
            dropdown(&anchor, open, Align::Start)
                .offset(px(4.))
                .on_position(move |p: &nsh_core::element::OverlayPosition| {
                    room.set((p.available.height.0 - 18.).clamp(60., 300.));
                })
                .child(menu(ui, target, open, editing, room))
        }))
}

fn menu(
    ui: Ui,
    target: Target,
    open: Signal<bool>,
    editing: Signal<bool>,
    room: Signal<f32>,
) -> View {
    let config = ui.pro.config;
    let catalog = config.catalog.get();
    let focus = signal(None::<usize>);
    let current = match target {
        Target::Editor(id) => Some(Source::Ai(id)),
        Target::Tool(tab) => config.route(tab).map(|r| r.source),
    };
    let mut rows = Vec::new();
    let item = |idx, label: String, selected| {
        let color = if selected { ACCENT } else { INK };
        popup::menu_item(focus, idx)
            .flex_none()
            .h(px(34.))
            .gap(px(6.))
            .label(label.clone())
            .child(
                text(label)
                    .text_size(px(BODY))
                    .text_color(color)
                    .flex_1()
                    .truncate(),
            )
            .child(when(move || selected, || icon(Icon::Check, 14., ACCENT)))
    };
    let report = move |result| {
        if let Err(error) = result {
            show_error(t!("pro.config.model"), t!(error));
        }
        open.set(false);
    };
    for entry in &catalog.entries {
        let id = entry.id;
        let selected = current == Some(Source::Ai(id));
        let label = format!("{} · {}", entry.name, entry.connection.model);
        let custom = match target {
            Target::Tool(tab) if selected => catalog.choice(tab).is_some_and(|c| c.model.is_some()),
            _ => false,
        };
        rows.push(
            item(rows.len(), label, selected && !custom).on_press(move || match target {
                Target::Editor(_) => {
                    open.set(false);
                    config.edit(id);
                }
                Target::Tool(tab) => report(config.select(ui, tab, Choice::default_for(id))),
            }),
        );
        if custom {
            rows.push(
                item(rows.len(), target.label(config), true).on_press(move || open.set(false)),
            );
        }
    }
    if let Target::Tool(tab) = target {
        if tab == Tab::Translate && !ui.settings.get_untracked() {
            rows.push(
                item(
                    rows.len(),
                    format!("DeepL · {}", t!("pro.engine.deepl")),
                    current == Some(Source::DeepL),
                )
                .on_press(move || report(config.engine(ui, true))),
            );
        }
        if let Some(Source::Ai(id)) = current
            && let Some(entry) = catalog.find(id)
        {
            let label = t!("pro.config.other_model", name = entry.name.as_str());
            rows.push(rule().my(px(4.)));
            rows.push(
                popup::menu_item(focus, rows.len())
                    .h(px(32.))
                    .flex_none()
                    .label(label.clone())
                    .on_press(move || {
                        open.set(false);
                        editing.set(true);
                    })
                    .child(
                        text(label)
                            .flex_1()
                            .truncate()
                            .text_size(px(BODY))
                            .text_color(ACCENT),
                    ),
            );
        }
        if catalog.entries.is_empty() {
            rows.push(
                item(rows.len(), t!("pro.settings"), false).on_press(move || {
                    open.set(false);
                    ui.show_services(Tab::Chat);
                }),
            );
        }
    }
    popup::menu(282.).child(
        scroll()
            .max_h(move || px(room.get()))
            .child(view().children(rows)),
    )
}
