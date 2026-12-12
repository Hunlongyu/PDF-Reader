//! Application preferences. Mount only the selected page while the dialog is open.
use super::*;
use crate::update::{Status, Updater};
use nsh_core::{Checked, element::modal};

const ZOOM_KEY: &str = "reader.default_zoom";
const CHAPTERS_KEY: &str = "reader.default_chapters";
const WHEEL_KEY: &str = "reader.wheel_zoom";
const PREVIEW_KEY: &str = "reader.show_link_preview";
const LINKS_KEY: &str = "reader.web_links";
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
const RULE: AdaptiveColor = AdaptiveColor::rgb(0xe6e9ef, 0x393d46);
const MUTED: AdaptiveColor = AdaptiveColor::rgb(0x626b7d, 0xaab1c0);
const OFF: AdaptiveColor = AdaptiveColor::rgb(0xc1c6d0, 0x535967);
const PANEL_HEIGHT: f32 = 460.;
// Native caption buttons are painted above the NSH modal.
const TOP_SPACE: f32 = tab_layout::STRIP_HEIGHT + 6.;

fn bottom_space(height: f32) -> f32 {
    (height - PANEL_HEIGHT - TOP_SPACE).clamp(12., TOP_SPACE)
}

fn compact() -> bool {
    window().height.0 < TOP_SPACE + PANEL_HEIGHT + 12.
}

fn row_height() -> Points {
    px(if compact() { 46. } else { 64. })
}

#[derive(Clone, Copy)]
pub(super) struct Preferences {
    pub zoom: Signal<&'static str>,
    pub chapters: Signal<bool>,
    pub wheel_zoom: Signal<bool>,
    pub link_preview: Signal<bool>,
    pub web_links: Signal<bool>,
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
            zoom: signal(zoom_key(Storage::get_item(ZOOM_KEY).as_deref())),
            chapters: enabled(CHAPTERS_KEY, false),
            wheel_zoom: enabled(WHEEL_KEY, false),
            link_preview: enabled(PREVIEW_KEY, true),
            web_links: enabled(LINKS_KEY, true),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    General,
    Reading,
    Privacy,
    Shortcuts,
    About,
}

impl Page {
    fn title(self) -> String {
        t!(match self {
            Self::General => "settings.general",
            Self::Reading => "settings.reading",
            Self::Privacy => "settings.privacy",
            Self::Shortcuts => "settings.shortcuts",
            Self::About => "settings.about",
        })
    }
    fn content(self, ui: Ui) -> View {
        match self {
            Self::General => general(ui),
            Self::Reading => reading(ui),
            Self::Privacy => privacy(ui),
            Self::Shortcuts => shortcuts(),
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
        .h(|| px(if compact() { 36. } else { 41. }))
        .px(|| px(if narrow() { 9. } else { 13. }))
        .gap(|| px(if narrow() { 8. } else { 11. }))
        .rounded(px(9.))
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
            text(move || target.title())
                .text_size(px(HEADING))
                .text_color(color),
        )
}

fn rail(current: Signal<Page>) -> View {
    view()
        .flex_none()
        .w(|| px(if narrow() { 138. } else { 164. }))
        .bg(RAIL)
        .py(|| px(if compact() { 8. } else { 14. }))
        .px(px(12.))
        .gap(px(4.))
        .role(AccessibilityRole::Tablist)
        .child(
            row()
                .h(|| px(if compact() { 38. } else { 49. }))
                .pl(|| px(if narrow() { 9. } else { 13. }))
                .mb(px(8.))
                .child(
                    text(|| t!("settings.title"))
                        .text_size(px(20.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(INK),
                ),
        )
        .child(nav_item(current, Page::General, Icon::Settings))
        .child(nav_item(current, Page::Reading, Icon::Document))
        .child(nav_item(current, Page::Privacy, Icon::Shield))
        .child(nav_item(current, Page::Shortcuts, Icon::Keyboard))
        .child(view().flex_1())
        .child(nav_item(current, Page::About, Icon::Info))
}

pub(super) fn dialog(ui: Ui) -> Dialog {
    let page = signal(Page::General);
    let close = move || ui.settings.set(false);
    let margin = || px(if narrow() { 18. } else { 28. });
    let panel = view()
        .flex_row()
        .w_full()
        .h_full()
        .max_w(px(704.))
        .max_h(px(PANEL_HEIGHT))
        .rounded(px(18.))
        .border_1()
        .border_color(LINE)
        .bg(BAR)
        .overflow_hidden()
        .shadow_xl()
        .window_drag(false)
        .focusable(false)
        .child(rail(page))
        .child(
            view()
                .flex_1()
                .min_w(px(0.))
                .child(
                    row()
                        .flex_none()
                        .h(|| px(if compact() { 50. } else { 74. }))
                        .pl(margin)
                        .pr(px(18.))
                        .justify_between()
                        .child(
                            text(move || page.get().title())
                                .text_size(px(19.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(INK),
                        )
                        .child(button(Icon::Close, || t!("settings.close"), close)),
                )
                .child(dynamic(move || {
                    let content = page.get().content(ui);
                    scroll().flex_1().min_h(px(0.)).child(
                        view()
                            .px(margin)
                            .pb(|| px(if compact() { 9. } else { 24. }))
                            .child(content),
                    )
                })),
        );
    modal()
        .role(AccessibilityRole::Dialog)
        .label(|| t!("settings.title"))
        .animation(ModalAnimation::None)
        .auto_focus(false)
        .on_cancel(close)
        .child(
            view()
                .flex_1()
                .px(px(16.))
                .pt(px(TOP_SPACE))
                .pb(|| px(bottom_space(window().height.0)))
                .items_center()
                .justify_center()
                .child(
                    view()
                        .absolute()
                        .inset(px(0.))
                        .bg(rgba(0x070b1766))
                        .window_drag(false)
                        .focusable(false)
                        .on_press(close),
                )
                .child(panel),
        )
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

fn checked(value: bool) -> AccessibilityState {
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

fn switch_with(
    title: &'static str,
    detail: &'static str,
    value: Signal<bool>,
    set: impl Fn(bool) + 'static,
) -> View {
    let thumb = row()
        .flex_none()
        .w(px(36.))
        .h(px(20.))
        .px(px(3.))
        .rounded_full()
        .transition_colors()
        .duration(105.)
        .bg(move || if value.get() { ACCENT } else { OFF })
        .child(
            view()
                .size(px(14.))
                .rounded_full()
                .bg(move || {
                    if value.get() {
                        BAR
                    } else {
                        AdaptiveColor::rgb(0xffffff, 0xe3e7f0)
                    }
                })
                .ml(move || px(if value.get() { 16. } else { 0. })),
        );
    entry(title, detail, thumb)
        .role(AccessibilityRole::Switch)
        .label(move || t!(title))
        .accessibility_state(move || checked(value.get()))
        .cursor_pointer()
        .rounded(px(8.))
        .focus_visible(|s| s.inset_ring(px(2.)).inset_ring_color(ACCENT))
        .on_press(move || set(!value.get()))
}

fn save_choice<T: 'static>(current: Signal<T>, value: T, key: &str, stored: impl Into<String>) {
    current.set(value);
    let _ = Storage::set_item(key, stored);
}

fn choices<T: Copy + PartialEq + 'static, const N: usize>(
    title: &'static str,
    current: Signal<T>,
    items: [(T, &'static str); N],
    select: impl Fn(T) + Copy + 'static,
) -> View {
    row()
        .flex_none()
        .role(AccessibilityRole::Radiogroup)
        .label(move || t!(title))
        .bg(HOVER)
        .p(px(3.))
        .rounded(px(10.))
        .children(items.into_iter().map(move |(value, name)| {
            let chosen = move || current.get() == value;
            row()
                .justify_center()
                .w(px(if N == 2 { 90. } else { 69. }))
                .h(px(30.))
                .rounded(px(7.))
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
                        .text_size(px(BODY))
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
        .rounded(px(6.))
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
    let options = THEMES.map(move |(value, name, key)| {
        let selected = move || ui.scheme.get() == value;
        view()
            .flex_1()
            .min_w(px(0.))
            .gap(|| px(if compact() { 3. } else { 7. }))
            .rounded(px(10.))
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
                    .rounded(px(10.))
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
                [
                    (false, "settings.sidebar.thumbnails"),
                    (true, "settings.sidebar.outline"),
                ],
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
    view()
        .child(switch(
            "settings.history",
            "settings.history.detail",
            ui.remember_recent,
            REMEMBER_KEY,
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

fn shortcuts() -> View {
    view().children([
        shortcut("settings.shortcuts.open", "Ctrl + O"),
        shortcut("settings.shortcuts.home", "Ctrl + T"),
        shortcut("settings.shortcuts.close", "Ctrl + W"),
        shortcut("settings.shortcuts.reopen", "Ctrl + Shift + T"),
        shortcut("settings.shortcuts.tabs", "Ctrl + Shift + A"),
        shortcut("settings.shortcuts.find", "Ctrl + F"),
        shortcut("settings.shortcuts.page", "Ctrl + L"),
        shortcut("settings.shortcuts.sidebar", "Ctrl + B"),
        shortcut("settings.shortcuts.back", || {
            t!("settings.shortcuts.mouse_back")
        }),
        shortcut("settings.shortcuts.forward", || {
            t!("settings.shortcuts.mouse_forward")
        }),
        shortcut("settings.shortcuts.zoom", || t!("settings.shortcuts.wheel")),
        shortcut("settings.shortcuts.reset", "Ctrl + 0"),
        shortcut("settings.shortcuts.pan", || t!("settings.shortcuts.drag")),
        shortcut("settings.shortcuts.fullscreen", "F11"),
        shortcut("settings.shortcuts.settings", "Ctrl + ,"),
    ])
}

fn update_button(title: &'static str, press: impl Fn() + 'static) -> View {
    row()
        .flex_none()
        .h(px(32.))
        .px(px(13.))
        .rounded_full()
        .role(AccessibilityRole::Button)
        .label(move || t!(title))
        .cursor_pointer()
        .bg(TINT)
        .hover(|s| s.bg(HOVER))
        .active(|s| s.bg(PRESSED))
        .focus_visible(|s| s.inset_ring(px(2.)).inset_ring_color(ACCENT))
        .on_press(press)
        .child(
            text(move || t!(title))
                .text_size(px(BODY))
                .text_color(ACCENT),
        )
}

fn update_row(update: Updater) -> View {
    let status = update.status.get();
    let (message, action) = match &status {
        Status::Unconfigured => (t!("update.unconfigured"), None),
        Status::Idle => (t!("update.title"), Some("update.check")),
        Status::Checking => (t!("update.checking"), None),
        Status::Current => (t!("update.current"), Some("update.check_again")),
        Status::Available(version) => (
            t!("update.available", version = version),
            Some("update.download"),
        ),
        Status::Downloading => (t!("update.downloading"), None),
        Status::Ready(version) => (
            t!("update.ready", version = version),
            Some("update.restart"),
        ),
        Status::Manual => (t!("update.manual"), Some("update.download_page")),
        Status::Failed => (t!("update.failed"), Some("update.retry")),
    };
    let mut line = row()
        .min_h(|| px(if compact() { 40. } else { 52. }))
        .gap(px(8.))
        .child(
            view()
                .flex_1()
                .min_w(px(0.))
                .child(text(message).text_size(px(BODY)).text_color(INK)),
        );
    if status == Status::Failed && update.has_download_page() {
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
    let version = env!("CARGO_PKG_VERSION");
    view()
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
                            text(TITLE)
                                .text_size(px(23.))
                                .text_color(INK)
                                .font_weight(FontWeight::SEMIBOLD),
                        )
                        .child(
                            text(move || t!("settings.about.version", version = version))
                                .text_size(px(BODY))
                                .text_color(MUTED),
                        ),
                )
                .child(button(
                    Icon::Copy,
                    || t!("settings.about.copy"),
                    move || {
                        drop(set_clipboard_text(format!(
                            "{TITLE} {version} (Windows x64)"
                        )));
                    },
                )),
        )
        .child(rule())
        .child(dynamic(move || update_row(update)))
        .child(rule())
        .child(when(
            move || {
                update
                    .status
                    .with(|s| !matches!(s, Status::Unconfigured | Status::Manual))
            },
            move || {
                view()
                    .child(switch_with(
                        "update.automatic",
                        "update.automatic_detail",
                        update.automatic,
                        move |value| update.set_automatic(value),
                    ))
                    .child(rule())
            },
        ))
        .child(info(
            "settings.about.mode",
            text(|| t!("settings.about.read_only")),
        ))
        .child(info("settings.about.engine", text("PDFium")))
        .child(info("settings.about.framework", text("NSH  ·  Direct2D")))
        .child(
            text(|| t!("settings.about.licenses"))
                .mt(|| px(if compact() { 5. } else { 14. }))
                .text_size(px(CONTROL))
                .text_color(MUTED),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_clear_caption_buttons_and_center_when_space_permits() {
        for height in [368., 436., 518., 530., 552., 720., 1200.] {
            let bottom = bottom_space(height);
            let panel = (height - TOP_SPACE - bottom).min(PANEL_HEIGHT);
            let y = TOP_SPACE + (height - TOP_SPACE - bottom - panel) / 2.;
            assert!(y > tab_layout::STRIP_HEIGHT && height - y - panel >= 12.);
            assert!(panel >= 310.);
            if height >= PANEL_HEIGHT + 2. * TOP_SPACE {
                assert_eq!(y, (height - panel) / 2.);
            }
        }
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
