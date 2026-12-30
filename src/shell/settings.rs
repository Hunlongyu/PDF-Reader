//! Application preferences. Mount only the selected page while the dialog is open.
use super::*;
#[cfg(windows)]
use crate::update::Status;
use nsh_core::Checked;
use popup::{CONTROL_RADIUS, RADIUS, RULE};

const ZOOM_KEY: &str = "reader.default_zoom";
const CHAPTERS_KEY: &str = "reader.default_chapters";
const WHEEL_KEY: &str = "reader.wheel_zoom";
const PREVIEW_KEY: &str = "reader.show_link_preview";
const LINKS_KEY: &str = "reader.web_links";
const POSITIONS_KEY: &str = "reader.remember_positions";
const RESTORE_KEY: &str = "reader.restore_tabs";
const ZOOMS: [(&str, &str); 4] = [
    ("auto", "settings.zoom.auto"),
    ("100", "settings.zoom.actual"),
    ("width", "settings.zoom.width"),
    ("page", "settings.zoom.page"),
];
const THEMES: [(Appearance, &str, &str); 3] = [
    (Appearance::System, "settings.system", "system"),
    (Appearance::Light, "settings.theme.light", "light"),
    (Appearance::Dark, "settings.theme.dark", "dark"),
];
const RAIL: AdaptiveColor = AdaptiveColor::rgb(0xf5f6fa, 0x1e2128);
const MUTED: AdaptiveColor = AdaptiveColor::rgb(0x626b7d, 0xaab1c0);
const OFF: AdaptiveColor = AdaptiveColor::rgb(0xc1c6d0, 0x535967);
const PANEL_WIDTH: f32 = 800.;
// Leave room for the additional Pro toolbar switches.
pub(super) const PANEL_HEIGHT: f32 = if cfg!(feature = "pro") { 692. } else { 528. };
// Keep regular row spacing whenever the navigation and controls still fit.
const COMPACT_HEIGHT: f32 = 460.;

fn compact() -> bool {
    popup::available_height() < COMPACT_HEIGHT
}

fn row_height() -> Points {
    px(if compact() { 46. } else { 60. })
}

#[derive(Clone, Copy)]
pub(super) struct Preferences {
    pub toolbar: Signal<toolbar::Profile>,
    storage: storage_mode::Choice,
    pub zoom: Signal<&'static str>,
    pub chapters: Signal<bool>,
    pub wheel_zoom: Signal<bool>,
    pub link_preview: Signal<bool>,
    pub web_links: Signal<bool>,
    pub positions: Signal<bool>,
    pub restore: Signal<bool>,
}

fn zoom_key(value: Option<&str>) -> &'static str {
    ZOOMS
        .iter()
        .find(|(k, _)| Some(*k) == value)
        .map_or("auto", |pair| pair.0)
}

impl Preferences {
    pub(super) fn load() -> Self {
        let enabled = |key, fallback| {
            signal(
                Storage::get_item(key)
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(fallback),
            )
        };
        Self {
            toolbar: signal(toolbar::Profile::load()),
            storage: storage_mode::Choice::new(),
            zoom: signal(zoom_key(Storage::get_item(ZOOM_KEY).as_deref())),
            chapters: enabled(CHAPTERS_KEY, crate::viewport::DEFAULT_CHAPTERS),
            wheel_zoom: enabled(WHEEL_KEY, false),
            link_preview: enabled(PREVIEW_KEY, true),
            web_links: enabled(LINKS_KEY, true),
            positions: enabled(POSITIONS_KEY, true),
            restore: enabled(RESTORE_KEY, true),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    General,
    Reading,
    #[cfg(feature = "pro")]
    Stats,
    Toolbar,
    #[cfg(feature = "pro")]
    Ai,
    #[cfg(feature = "pro")]
    Translation,
    #[cfg(feature = "pro")]
    Ocr,
    #[cfg(feature = "pro")]
    Proxy,
    Privacy,
    Shortcuts,
    About,
}

impl Page {
    fn title(self) -> String {
        t!(match self {
            Self::General => "settings.general",
            Self::Reading => "settings.reading",
            #[cfg(feature = "pro")]
            Self::Stats => "pro.stats.title",
            Self::Toolbar => "settings.toolbar",
            #[cfg(feature = "pro")]
            Self::Ai => "pro.settings",
            #[cfg(feature = "pro")]
            Self::Translation => "pro.translate",
            #[cfg(feature = "pro")]
            Self::Ocr => "pro.ocr.title",
            #[cfg(feature = "pro")]
            Self::Proxy => "pro.proxy.title",
            Self::Privacy => "settings.privacy",
            Self::Shortcuts => "settings.shortcuts",
            Self::About => "settings.about",
        })
    }
    fn content(self, ui: Ui) -> View {
        match self {
            Self::General => general(ui),
            Self::Reading => reading(ui),
            #[cfg(feature = "pro")]
            Self::Stats => stats::page(ui),
            Self::Toolbar => toolbar_settings(ui.preferences.toolbar),
            #[cfg(feature = "pro")]
            Self::Ai => pro::ai_settings(ui),
            #[cfg(feature = "pro")]
            Self::Translation => pro::translation_settings(ui),
            #[cfg(feature = "pro")]
            Self::Ocr => pro::ocr_settings(ui),
            #[cfg(feature = "pro")]
            Self::Proxy => pro::proxy_settings(ui),
            Self::Privacy => privacy(ui),
            Self::Shortcuts => shortcuts(ui),
            Self::About => about(ui.update),
        }
    }
}

fn narrow() -> bool {
    window().width.0 < 680.
}

fn nav_item(current: Signal<Page>, target: Page, glyph: Icon) -> View {
    let selected = move || current.get() == target;
    let color = move || if selected() { ACCENT } else { INK };
    row()
        .flex_none()
        .h(|| {
            px(if cfg!(feature = "pro") {
                ((popup::available_height() - popup::HEADER_HEIGHT - 58.) / 11.).clamp(18., 41.)
            } else if compact() {
                36.
            } else {
                41.
            })
        })
        .px(|| px(if narrow() { 9. } else { 13. }))
        .gap(|| px(if narrow() { 8. } else { 11. }))
        .rounded(px(CONTROL_RADIUS))
        .cursor_pointer()
        .label(move || target.title())
        .role(AccessibilityRole::Tab)
        .accessibility_state(move || AccessibilityState {
            selected: selected(),
            ..Default::default()
        })
        .bg(move || if selected() { TINT } else { CLEAR })
        .hover(|s| s.bg(move || if selected() { TINT } else { HOVER }))
        .focus_visible(|s| s.inset_ring(px(2.)).inset_ring_color(ACCENT))
        .on_press(move || {
            if !selected() {
                current.set(target)
            }
        })
        .child(icon(glyph, 18., color))
        .child(
            text(move || {
                #[cfg(feature = "pro")]
                if target == Page::Ai {
                    return t!("pro.tools");
                }
                #[cfg(feature = "pro")]
                if target == Page::Ocr && i18n::display_locale().language() != "zh" {
                    return t!("pro.ocr.short");
                }
                #[cfg(feature = "pro")]
                if target == Page::Stats && i18n::display_locale().language() != "zh" {
                    return t!("pro.stats.short");
                }
                target.title()
            })
            .text_size(px(HEADING))
            .text_color(color),
        )
}

fn rail(current: Signal<Page>, update: Updater) -> View {
    let rail = view()
        .flex_none()
        .w(|| px(if narrow() { 138. } else { 164. }))
        .bg(RAIL)
        .pb(|| px(if compact() { 8. } else { 12. }))
        .px(px(12.))
        .gap(px(4.))
        .role(AccessibilityRole::Tablist)
        .child(
            row()
                .h(px(popup::HEADER_HEIGHT))
                .flex_none()
                .pl(|| px(if narrow() { 9. } else { 13. }))
                .child(popup::heading(|| t!("settings.title"))),
        )
        .child(nav_item(current, Page::General, Icon::Settings))
        .child(nav_item(current, Page::Reading, Icon::Document));
    #[cfg(feature = "pro")]
    let rail = rail.child(nav_item(current, Page::Stats, Icon::Stats));
    let rail = rail.child(nav_item(current, Page::Toolbar, Icon::Results));
    #[cfg(feature = "pro")]
    let rail = rail
        .child(nav_item(current, Page::Ai, Icon::Sparkles))
        .child(nav_item(current, Page::Translation, Icon::Translate))
        .child(nav_item(current, Page::Ocr, Icon::Ocr))
        .child(nav_item(current, Page::Proxy, Icon::Proxy));
    rail.child(nav_item(current, Page::Privacy, Icon::Shield))
        .child(nav_item(current, Page::Shortcuts, Icon::Keyboard))
        .child(view().flex_1())
        .child(nav_item(current, Page::About, Icon::Info).child(when(
            move || update.needs_attention(),
            || view().w(px(7.)).h(px(7.)).rounded_full().bg(ACCENT),
        )))
}

pub(super) fn dialog(ui: Ui) -> Dialog {
    let first = Page::General;
    #[cfg(feature = "pro")]
    let first = match ui.pro.settings_requested.replace(None) {
        Some(panel::Tab::Chat) => Page::Ai,
        Some(panel::Tab::Translate) => Page::Translation,
        Some(panel::Tab::Ocr) => Page::Ocr,
        _ if ui.stats.requested.replace(false) => Page::Stats,
        _ => first,
    };
    let page = signal(first);
    let close = move || ui.settings.set(false);
    let margin = || px(if narrow() { 16. } else { 24. });
    let detail =
        move || {
            view()
                .flex_1()
                .min_w(px(0.))
                .child(popup::header(move || page.get().title()).pl(margin).child(
                    popup::icon_button(Icon::Close, || t!("settings.close"), close),
                ))
                .child(dynamic(move || {
                    let content = page.get().content(ui);
                    scroll().flex_1().min_h(px(0.)).child(
                        view()
                            .px(margin)
                            .pb(|| px(if compact() { 8. } else { 16. }))
                            .child(content),
                    )
                }))
        };
    // SplitView collapses to one column below 600pt. Keep navigation
    // reachable in compact windows without pushing a second navigation stack.
    let compact_width =
        computed(|| horizontal_size_class() == nsh_core::platform::SizeClass::Compact);
    let panel = popup::surface()
        .max_w(px(PANEL_WIDTH))
        .child(dynamic(move || {
            let body = view().flex_row().flex_1().min_h(px(0.));
            if compact_width.get() {
                body.child(rail(page, ui.update)).child(detail())
            } else {
                body.child(
                    nsh_base::split_view()
                        .flex_1()
                        .sidebar_width(
                            nsh_base::SplitColumnWidth::new()
                                .min(px(138.))
                                .ideal(px(164.))
                                .max(px(196.)),
                        )
                        .sidebar(rail(page, ui.update).w_full().h_full())
                        .detail(detail().h_full()),
                )
            }
        }));
    popup::dialog("settings.title", PANEL_HEIGHT, close, panel)
}

fn rule() -> View {
    view().h(px(1.)).flex_none().bg(RULE)
}

fn label(title: &'static str, detail: &'static str) -> View {
    let mut result = view().min_w(px(0.)).gap(px(5.)).child(
        text(move || t!(title))
            .text_size(px(HEADING))
            .text_color(INK),
    );
    if !detail.is_empty() {
        result = result.child(
            text(move || t!(detail))
                .text_size(px(CONTROL))
                .text_color(MUTED),
        );
    }
    result
}

fn entry(title: &'static str, detail: &'static str, control: View) -> View {
    row()
        .min_h(row_height)
        .py(|| px(if compact() { 3. } else { 9. }))
        .gap(px(12.))
        .justify_between()
        .child(label(title, detail).flex_1())
        .child(control)
}

pub(super) fn checked(value: bool) -> AccessibilityState {
    AccessibilityState {
        checked: Some(if value { Checked::True } else { Checked::False }),
        ..Default::default()
    }
}

fn switch(
    title: &'static str,
    detail: &'static str,
    value: Signal<bool>,
    key: &'static str,
) -> View {
    switch_with(title, detail, value, move |next| {
        save_choice(value, next, key, next.to_string());
    })
}

pub(super) fn switch_with(
    title: &'static str,
    detail: &'static str,
    value: Signal<bool>,
    set: impl Fn(bool) + 'static,
) -> View {
    entry(title, detail, thumb(move || value.get()))
        .role(AccessibilityRole::Switch)
        .label(move || t!(title))
        .accessibility_state(move || checked(value.get()))
        .cursor_pointer()
        .rounded(px(CONTROL_RADIUS))
        .focus_visible(|s| s.inset_ring(px(2.)).inset_ring_color(ACCENT))
        .on_press(move || set(!value.get()))
}

pub(super) fn thumb(enabled: impl Fn() -> bool + Copy + 'static) -> View {
    row()
        .flex_none()
        .w(px(36.))
        .h(px(20.))
        .px(px(3.))
        .rounded_full()
        .transition_colors()
        .duration(105.)
        .bg(move || if enabled() { ACCENT } else { OFF })
        .child(
            view()
                .size(px(14.))
                .rounded_full()
                .bg(move || {
                    if enabled() {
                        BAR
                    } else {
                        AdaptiveColor::rgb(0xffffff, 0xe3e7f0)
                    }
                })
                .ml(move || px(if enabled() { 16. } else { 0. })),
        )
}

fn tool_row(current: Signal<toolbar::Profile>, i: usize, tool: toolbar::Tool) -> View {
    let (glyph, label) = tool.label();
    let control = row()
        .flex_1()
        .h_full()
        .gap(px(9.))
        .pr(px(9.))
        .child(icon(glyph, 18., SUBTLE))
        .child(
            text(move || t!(label))
                .flex_1()
                .text_size(px(BODY))
                .text_color(INK),
        );
    let control = if tool.always_visible() {
        control.child(
            text(|| t!("settings.toolbar.always_visible"))
                .text_size(px(CONTROL))
                .text_color(MUTED),
        )
    } else {
        let enabled = move || current.with(|p| p.0[i].1);
        control
            .role(AccessibilityRole::Switch)
            .label(move || t!(label))
            .accessibility_state(move || checked(enabled()))
            .cursor_pointer()
            .rounded(px(CONTROL_RADIUS))
            .focus_visible(|s| s.inset_ring(px(2.)).inset_ring_color(ACCENT))
            .on_press(move || {
                let mut profile = current.get_untracked();
                profile.0[i].1 = !profile.0[i].1;
                profile.set(current);
            })
            .child(thumb(enabled))
    };
    let shift = move |by: isize, glyph, title: &'static str| {
        popup::icon_button(
            glyph,
            move || t!(title, name = t!(label)),
            move || {
                let mut profile = current.get_untracked();
                if let Some(other) = profile.neighbor(i, by) {
                    profile.0.swap(i, other);
                    profile.set(current);
                }
            },
        )
        .disabled(current.get_untracked().neighbor(i, by).is_none())
    };
    row()
        .flex_none()
        .h(px(36.))
        .child(control)
        .child(shift(-1, Icon::Up, "settings.toolbar.earlier"))
        .child(shift(1, Icon::Down, "settings.toolbar.later"))
}

fn toolbar_settings(current: Signal<toolbar::Profile>) -> View {
    use toolbar::{Profile, Zone};
    let order = computed(move || current.get().0.map(|(tool, _)| tool));
    let mut editor = view().child(
        row()
            .gap(px(12.))
            .mb(px(8.))
            .child(
                text(|| t!("settings.toolbar.hint"))
                    .flex_1()
                    .text_size(px(CONTROL))
                    .text_color(MUTED),
            )
            .child(
                popup::command("settings.toolbar.reset", ACCENT, move || {
                    Profile::default().set(current)
                })
                .bg(TINT)
                .hover(|s| s.bg(HOVER))
                .disabled(move || current.get() == Profile::default())
                .disabled_style(|s| s.opacity(0.55)),
            ),
    );
    for (zone, title) in [
        (Zone::Left, "settings.toolbar.left"),
        (Zone::Center, "settings.toolbar.center"),
        (Zone::Right, "settings.toolbar.right"),
    ] {
        editor = editor
            .child(rule())
            .child(
                text(move || t!(title))
                    .mt(px(8.))
                    .text_size(px(CONTROL))
                    .text_color(MUTED),
            )
            .child(dynamic(move || {
                view().children(
                    order
                        .get()
                        .into_iter()
                        .enumerate()
                        .filter(move |(_, tool)| tool.zone() == zone)
                        .map(move |(i, tool)| tool_row(current, i, tool)),
                )
            }));
    }
    editor
}

fn save_choice<T: 'static>(current: Signal<T>, value: T, key: &str, stored: impl Into<String>) {
    current.set(value);
    let _ = Storage::set_item(key, stored);
}

pub(super) fn choices<T: Copy + PartialEq + 'static, const N: usize>(
    title: &'static str,
    current: Signal<T>,
    items: [(T, &'static str); N],
    select: impl Fn(T) + Copy + 'static,
) -> View {
    sized_choices(title, current, items, select, || {
        px(if N == 2 { 90. } else { 69. })
    })
}

pub(super) fn panel_choices<T: Copy + PartialEq + 'static, const N: usize>(
    ui: Ui,
    title: &'static str,
    current: Signal<T>,
    items: [(T, &'static str); N],
    select: impl Fn(T) + Copy + 'static,
) -> View {
    // Reserve the resize handle, panel insets and the radio group padding.
    let width = computed(move || {
        ui.state
            .with(|s| ((s.panel_width as f32 - 33.).min(354.) / N as f32).max(60.))
    });
    sized_choices(title, current, items, select, move || px(width.get()))
}

fn sized_choices<T: Copy + PartialEq + 'static, const N: usize>(
    title: &'static str,
    current: Signal<T>,
    items: [(T, &'static str); N],
    select: impl Fn(T) + Copy + 'static,
    width: impl Fn() -> Points + Copy + 'static,
) -> View {
    row()
        .flex_none()
        .role(AccessibilityRole::Radiogroup)
        .label(move || t!(title))
        .bg(HOVER)
        .p(px(3.))
        .rounded(px(RADIUS))
        .children(items.into_iter().map(move |(value, name)| {
            let chosen = move || current.get() == value;
            row()
                .justify_center()
                .w(width)
                .h(px(30.))
                .rounded(px(CONTROL_RADIUS))
                .cursor_pointer()
                .label(move || t!(name))
                .role(AccessibilityRole::Radio)
                .accessibility_state(move || checked(chosen()))
                .bg(move || if chosen() { BAR } else { CLEAR })
                .hover(|s| s.bg(move || if chosen() { BAR } else { PRESSED }))
                .focus_visible(|s| s.inset_ring(px(2.)).inset_ring_color(ACCENT))
                .on_press(move || select(value))
                .child(
                    text(move || t!(name))
                        .text_size(move || px(if width().0 < 69. { CONTROL } else { BODY }))
                        .text_color(move || if chosen() { ACCENT } else { INK }),
                )
        }))
}

// Small native previews share the reader's window, sidebar and paper colors.
// The system choice splits one preview into its light and dark halves.
fn preview(scheme: Appearance) -> View {
    let left_dark = scheme == Appearance::Dark;
    let right_dark = scheme != Appearance::Light;
    let half = |dark: bool, left: bool| {
        let (frame, bar, canvas, rail, thumb) = if dark {
            (0x1b1e25, 0x30343e, 0x17191e, 0x292c34, 0x848da2)
        } else {
            (0xd6dbe5, 0xffffff, 0xe8ecf3, 0xf5f7fb, 0xc1c8d9)
        };
        let title = row().h(px(13.)).px(px(6.)).items_end().bg(rgb(frame));
        let title = if left {
            title.child(view().h(px(9.)).w_full().rounded_t(px(3.)).bg(rgb(bar)))
        } else {
            title
        };
        let mut body = row().flex_1().bg(rgb(canvas));
        if left {
            body = body.child(
                view()
                    .w(px(16.))
                    .h_full()
                    .pt(px(6.))
                    .gap(px(4.))
                    .items_center()
                    .bg(rgb(rail))
                    .children(
                        (0..3).map(move |_| view().size(px(8.)).rounded(px(1.)).bg(rgb(thumb))),
                    ),
            );
        }
        view()
            .flex_1()
            .h_full()
            .child(title)
            .child(view().h(px(7.)).bg(rgb(bar)))
            .child(body)
    };
    row()
        .h(|| px(if compact() { 50. } else { 78. }))
        .rounded(px(2.))
        .overflow_hidden()
        .pointer_events(PointerEvents::None)
        .child(half(left_dark, true))
        .child(half(right_dark, false))
        .child(
            row()
                .absolute()
                .inset(px(0.))
                .pl(px(16.))
                .pt(px(28.))
                .justify_center()
                .child(
                    view()
                        .w(px(54.))
                        .h_full()
                        .rounded_t(px(2.))
                        .bg(rgb(0xffffff))
                        .p(px(7.))
                        .gap(px(4.))
                        .child(view().w(px(24.)).h(px(4.)).rounded_full().bg(rgb(0x8697de)))
                        .children([38., 32., 38., 25.].map(|width| {
                            view()
                                .w(px(width))
                                .h(px(3.))
                                .rounded_full()
                                .bg(rgb(0xdde1ea))
                        })),
                ),
        )
}

fn general(ui: Ui) -> View {
    let storage = ui.preferences.storage;
    let options = THEMES.map(move |(value, name, key)| {
        let selected = move || ui.scheme.get() == value;
        view()
            .flex_1()
            .min_w(px(0.))
            .gap(|| px(if compact() { 3. } else { 7. }))
            .rounded(px(RADIUS))
            .cursor_pointer()
            .group()
            .label(move || t!(name))
            .role(AccessibilityRole::Radio)
            .accessibility_state(move || checked(selected()))
            .focus_visible(|s| s.inset_ring(px(2.)).inset_ring_color(ACCENT))
            .on_press(move || {
                ui.scheme.set(value);
                set_color_scheme(value);
                let _ = Storage::set_item(SCHEME_KEY, key);
            })
            .child(
                view()
                    .border_2()
                    .rounded(px(RADIUS))
                    .p(px(2.))
                    .border_color(move || if selected() { ACCENT } else { CLEAR })
                    .group_hover(|s| s.border_color(move || if selected() { ACCENT } else { OFF }))
                    .child(preview(value))
                    .child(when(selected, || {
                        row()
                            .absolute()
                            .right(px(7.))
                            .bottom(px(7.))
                            .size(px(18.))
                            .rounded_full()
                            .justify_center()
                            .bg(ACCENT)
                            .child(icon(Icon::Check, 13., BAR))
                    })),
            )
            .child(
                row().justify_center().pb(px(3.)).child(
                    text(move || t!(name))
                        .text_size(px(BODY))
                        .text_color(move || if selected() { ACCENT } else { INK }),
                ),
            )
    });
    view()
        .child(label("settings.theme", ""))
        .child(
            row()
                .role(AccessibilityRole::Radiogroup)
                .label(|| t!("settings.theme"))
                .mt(|| px(if compact() { 4. } else { 10. }))
                .mb(|| px(if compact() { 5. } else { 14. }))
                .gap(px(10.))
                .children(options),
        )
        .child(rule())
        .child(entry(
            "settings.language",
            "",
            choices(
                "settings.language",
                ui.language,
                [
                    (Language::System, "settings.system"),
                    (Language::Chinese, "settings.language.zh"),
                    (Language::English, "settings.language.en"),
                ],
                move |language| ui.set_language(language),
            ),
        ))
        .child(rule())
        .child(entry(
            "settings.engine",
            "settings.engine.detail",
            choices(
                "settings.engine",
                ui.engine,
                web_search::ENGINES.map(|e| (e, e.name)),
                move |engine| save_choice(ui.engine, engine, web_search::ENGINE_KEY, engine.key),
            ),
        ))
        .child(rule())
        .child(dynamic(move || {
            let allowed = ui.preferences.web_links.get();
            switch(
                "settings.preview",
                if allowed {
                    "settings.preview.detail"
                } else {
                    "settings.preview.disabled"
                },
                ui.preferences.link_preview,
                PREVIEW_KEY,
            )
            .disabled(!allowed)
            .disabled_style(|s| s.opacity(0.68))
        }))
        .child(rule())
        .child(dynamic(move || {
            let detail = if storage.busy.get() {
                "settings.storage.saving"
            } else if storage.pending() {
                "settings.storage.restart"
            } else {
                "settings.storage.detail"
            };
            entry(
                "settings.storage",
                detail,
                choices(
                    "settings.storage",
                    storage.selected,
                    [
                        #[cfg(windows)]
                        (false, "settings.storage.appdata"),
                        #[cfg(unix)]
                        (false, "settings.storage.system"),
                        (true, "settings.storage.portable"),
                    ],
                    move |portable| storage.choose(ui, portable),
                )
                .disabled(storage.busy),
            )
        }))
        .child(association())
}

#[cfg(unix)]
fn association() -> View {
    view()
}

#[cfg(windows)]
const DEFAULT_APPS_URL: &str = if cfg!(feature = "pro") {
    "ms-settings:defaultapps?registeredAppUser=Hunlongyu.PDFReaderPro"
} else {
    "ms-settings:defaultapps?registeredAppUser=Hunlongyu.PDFReader"
};

#[cfg(windows)]
fn association() -> View {
    view().child(rule()).child(entry(
        "settings.association",
        "settings.association.detail",
        update_button("settings.association.open", || {
            spawn(async {
                if !open_url(DEFAULT_APPS_URL).await {
                    let _ = open_url("ms-settings:defaultapps").await;
                }
            });
        }),
    ))
}

fn reading(ui: Ui) -> View {
    view()
        .child(label("settings.zoom", "settings.zoom.detail"))
        .child(
            row()
                .mt(|| px(if compact() { 7. } else { 12. }))
                .mb(|| px(if compact() { 8. } else { 19. }))
                .child(choices(
                    "settings.zoom",
                    ui.preferences.zoom,
                    ZOOMS,
                    move |zoom| save_choice(ui.preferences.zoom, zoom, ZOOM_KEY, zoom),
                )),
        )
        .child(rule())
        .child(switch(
            "settings.sidebar",
            "settings.sidebar.detail",
            ui.default_sidebar,
            SIDEBAR_KEY,
        ))
        .child(rule())
        .child(entry(
            "settings.sidebar.content",
            "",
            choices(
                "settings.sidebar.content",
                ui.preferences.chapters,
                crate::viewport::SIDEBAR_VIEWS,
                move |chapters| {
                    save_choice(
                        ui.preferences.chapters,
                        chapters,
                        CHAPTERS_KEY,
                        chapters.to_string(),
                    )
                },
            ),
        ))
        .child(rule())
        .child(switch(
            "settings.wheel",
            "settings.wheel.detail",
            ui.preferences.wheel_zoom,
            WHEEL_KEY,
        ))
}

fn privacy(ui: Ui) -> View {
    let option =
        move |name: &'static str, detail: &'static str, value: Signal<bool>, key: &'static str| {
            dynamic(move || {
                let allowed = ui.remember_recent.get();
                switch_with(
                    name,
                    if allowed {
                        detail
                    } else {
                        "settings.resume.disabled"
                    },
                    value,
                    move |next| {
                        save_choice(value, next, key, next.to_string());
                        ui.flush_reading();
                    },
                )
                .disabled(!allowed)
                .disabled_style(|s| s.opacity(0.58))
            })
        };
    view()
        .child(switch_with(
            "settings.history",
            "settings.history.detail",
            ui.remember_recent,
            move |next| {
                save_choice(ui.remember_recent, next, REMEMBER_KEY, next.to_string());
                if !next {
                    ui.send("forgetPending");
                }
                ui.flush_reading();
            },
        ))
        .child(rule())
        .child(option(
            "settings.position",
            "settings.position.detail",
            ui.preferences.positions,
            POSITIONS_KEY,
        ))
        .child(rule())
        .child(option(
            "settings.restore",
            "settings.restore.detail",
            ui.preferences.restore,
            RESTORE_KEY,
        ))
        .child(rule())
        .child(
            row()
                .min_h(row_height)
                .justify_between()
                .gap(px(10.))
                .child(
                    view()
                        .gap(px(5.))
                        .flex_1()
                        .child(
                            text(move || {
                                ui.recent.with(|files| {
                                    t!("settings.history.count", count = files.paths().len())
                                })
                            })
                            .text_size(px(HEADING))
                            .text_color(INK),
                        )
                        .child(
                            text(|| t!("settings.history.clear_detail"))
                                .text_size(px(CONTROL))
                                .text_color(MUTED),
                        ),
                )
                .child(when(
                    move || ui.recent.with(|files| !files.paths().is_empty()),
                    move || tab_menu::clear_recent(ui),
                )),
        )
        .child(rule())
        .child(switch(
            "settings.links",
            "settings.links.detail",
            ui.preferences.web_links,
            LINKS_KEY,
        ))
}

fn shortcut(title: &'static str, key: impl IntoReactive<SharedString>) -> View {
    row()
        .h(px(43.))
        .justify_between()
        .border_b_1()
        .border_color(RULE)
        .child(text(move || t!(title)).text_size(px(BODY)).text_color(INK))
        .child(text(key).text_size(px(BODY)).text_color(MUTED))
}

fn shortcuts(ui: Ui) -> View {
    let error = signal("");
    view()
        .child(
            row()
                .justify_between()
                .child(
                    text(move || {
                        if error.get().is_empty() {
                            t!("settings.keys.help")
                        } else {
                            t!(error.get())
                        }
                    })
                    .flex_1()
                    .text_size(px(CONTROL))
                    .text_color(MUTED),
                )
                .child(popup::command("settings.keys.reset", ACCENT, move || {
                    shortcuts::save(ui, error, Default::default())
                })),
        )
        .children(shortcuts::COMMANDS.iter().map(move |&(title, key)| {
            row()
                .h(px(43.))
                .justify_between()
                .border_b_1()
                .border_color(RULE)
                .child(text(move || t!(title)).text_size(px(BODY)).text_color(INK))
                .child(
                    nsh_base::shortcut_input()
                        .value(move || {
                            ui.shortcuts.with(|map| {
                                SharedString::from(
                                    map.get(key).cloned().unwrap_or_else(|| key.into()),
                                )
                            })
                        })
                        .placeholder(|| SharedString::from(t!("settings.keys.empty")))
                        .accessibility_label(move || SharedString::from(t!(title)))
                        .h(px(32.))
                        .min_w(px(120.))
                        .px(px(8.))
                        .justify_center()
                        .rounded(px(6.))
                        .bg(TINT)
                        .text_color(INK)
                        .text_size(px(CONTROL))
                        .on_change(move |value: &SharedString| {
                            let mut map = ui.shortcuts.get_untracked();
                            map.insert(key.into(), value.to_string());
                            shortcuts::save(ui, error, map)
                        }),
                )
        }))
        .children([
            shortcut("settings.shortcuts.back", || {
                t!("settings.shortcuts.mouse_back")
            }),
            shortcut("settings.shortcuts.forward", || {
                t!("settings.shortcuts.mouse_forward")
            }),
            shortcut("settings.shortcuts.zoom", || t!("settings.shortcuts.wheel")),
            shortcut("settings.shortcuts.pan", || t!("settings.shortcuts.drag")),
            shortcut("settings.shortcuts.fullscreen", "F11"),
        ])
}

fn update_button(title: &'static str, press: impl Fn() + 'static) -> View {
    popup::command(title, ACCENT, press)
        .bg(TINT)
        .hover(|s| s.bg(HOVER))
        .active(|s| s.bg(PRESSED))
}

#[cfg(unix)]
fn updates(_: Updater) -> View {
    view()
        .child(entry(
            "update.title",
            "update.manual",
            update_button("update.download_page", || {
                spawn(async {
                    let _ = open_url("https://github.com/Hunlongyu/PDF-Reader/releases").await;
                });
            }),
        ))
        .child(rule())
}

#[cfg(windows)]
fn updates(update: Updater) -> View {
    view()
        .child(dynamic(move || update_row(update)))
        .child(rule())
        .child(when(
            move || {
                update.can_install()
                    && update
                        .status
                        .with(|s| !matches!(s, Status::Unconfigured | Status::Manual))
            },
            move || {
                view()
                    .child(switch_with(
                        "update.automatic",
                        if update.portable_automatic() {
                            "update.portable_automatic_detail"
                        } else {
                            "update.automatic_detail"
                        },
                        update.automatic,
                        move |value| update.set_automatic(value),
                    ))
                    .child(rule())
            },
        ))
}

#[cfg(windows)]
fn update_row(update: Updater) -> View {
    let status = update.status.get();
    let (message, action) = match &status {
        Status::Unconfigured => (t!("update.unconfigured"), None),
        Status::Idle => (t!("update.title"), Some("update.check")),
        Status::Checking => (t!("update.checking"), Some("update.cancel")),
        Status::NoManifest => (t!("update.no_manifest"), Some("update.check_again")),
        Status::Current => (t!("update.current"), Some("update.check_again")),
        Status::Available(version) => (
            t!("update.available", version = version),
            Some(if update.can_install() {
                "update.download"
            } else {
                "update.download_page"
            }),
        ),
        Status::Downloading => (t!("update.downloading"), Some("update.cancel")),
        Status::Ready(version) if update.install_on_quit() => (
            t!("update.ready_on_quit", version = version),
            Some("update.restart_now"),
        ),
        Status::Ready(version) => (
            t!("update.ready", version = version),
            Some("update.restart"),
        ),
        Status::Manual => (t!("update.manual"), Some("update.download_page")),
        Status::Network => (t!("update.network"), Some("update.retry")),
        Status::Invalid => (t!("update.invalid"), Some("update.retry")),
        Status::Failed => (t!("update.failed"), Some("update.retry")),
    };
    let label = if status == Status::Downloading {
        text(move || format!("{message}  {}", update.progress.get()))
    } else {
        text(message)
    };
    let mut line = row()
        .min_h(|| px(if compact() { 40. } else { 52. }))
        .gap(px(8.))
        .child(
            view()
                .flex_1()
                .min_w(px(0.))
                .child(label.text_size(px(BODY)).text_color(INK)),
        );
    if status.failed() && update.can_check() && update.has_download_page() {
        line = line.child(
            update_button("update.download_page", move || {
                update.open_download_page();
            })
            .bg(CLEAR),
        );
    }
    if let Some(title) = action {
        line = line.child(update_button(title, move || {
            // Never execute a new action (especially restart) under a stale label.
            if update.status.with(|current| current == &status) {
                update.act();
            }
        }));
    }
    line
}

fn about(update: Updater) -> View {
    let logo_size = || px(if compact() { 50. } else { 62. });
    let info = |title: &'static str, value: nsh_core::element::Text| {
        row()
            .h(|| px(if compact() { 27. } else { 40. }))
            .justify_between()
            .border_b_1()
            .border_color(RULE)
            .child(text(move || t!(title)).text_size(px(BODY)).text_color(INK))
            .child(value.text_size(px(BODY)).text_color(MUTED))
    };
    let arm = cfg!(target_arch = "aarch64");
    #[cfg(target_os = "linux")]
    let (platform, framework) = (
        if arm { "Linux ARM64" } else { "Linux x64" },
        "NSH  ·  GTK 4  ·  Cairo",
    );
    #[cfg(target_os = "macos")]
    let (platform, framework) = (
        if arm {
            "macOS Apple Silicon"
        } else {
            "macOS Intel"
        },
        "NSH  ·  Core Graphics",
    );
    #[cfg(windows)]
    let (platform, framework) = (
        if arm { "Windows ARM64" } else { "Windows x64" },
        "NSH  ·  Direct2D",
    );
    // Lite keeps the original application name outside the About page.
    let name = if cfg!(feature = "pro") {
        TITLE
    } else {
        "PDF Reader Lite"
    };
    let version = env!("CARGO_PKG_VERSION");
    let body = view()
        .child(
            row()
                .gap(px(16.))
                .mb(|| px(if compact() { 6. } else { 15. }))
                .child(logo().w(logo_size).h(logo_size))
                .child(
                    view()
                        .gap(px(4.))
                        .flex_1()
                        .child(
                            text(name)
                                .text_size(px(23.))
                                .text_color(INK)
                                .font_weight(FontWeight::SEMIBOLD),
                        )
                        .child(
                            text(move || {
                                t!(
                                    "settings.about.version",
                                    version = version,
                                    platform = platform
                                )
                            })
                            .text_size(px(BODY))
                            .text_color(MUTED),
                        ),
                )
                .child(popup::icon_button(
                    Icon::Copy,
                    || t!("settings.about.copy"),
                    move || {
                        drop(set_clipboard_text(format!("{name} {version} ({platform})")));
                    },
                )),
        )
        .child(rule())
        .child(updates(update))
        .child(info(
            "settings.about.mode",
            text(|| t!("settings.about.read_only")),
        ))
        .child(info("settings.about.engine", text("PDFium")))
        .child(info("settings.about.framework", text(framework)))
        .child(
            text(|| t!("settings.about.licenses"))
                .mt(|| px(if compact() { 5. } else { 14. }))
                .text_size(px(CONTROL))
                .text_color(MUTED),
        );
    #[cfg(feature = "pro")]
    let body = {
        let open = signal(false);
        body.child(
            row()
                .mt(px(8.))
                .child(update_button("pro.ocr.license", move || {
                    open.set(!open.get())
                })),
        )
        .child(when(open, || {
            text(include_str!("../../assets/ocr/LICENSE-2.0.txt"))
                .text_size(px(CONTROL))
                .text_color(MUTED)
        }))
    };
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edition_keeps_its_storage_and_file_association_identity() {
        let (id, title) = if cfg!(feature = "pro") {
            ("org.hunlongyu.leafreader.pro", "PDF Reader Pro")
        } else {
            ("org.hunlongyu.leafreader", "PDF Reader")
        };
        assert_eq!((APP_ID, TITLE), (id, title));
        #[cfg(windows)]
        assert_eq!(
            DEFAULT_APPS_URL,
            format!(
                "ms-settings:defaultapps?registeredAppUser=Hunlongyu.{}",
                title.replace(' ', "")
            )
        );
    }

    #[test]
    fn invalid_or_missing_zoom_uses_reader_default() {
        for key in [None, Some(""), Some("25%"), Some("unknown")] {
            assert_eq!(zoom_key(key), "auto");
        }
        for (key, _) in ZOOMS {
            assert_eq!(zoom_key(Some(key)), key);
        }
    }
}
