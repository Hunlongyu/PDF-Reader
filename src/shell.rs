//! The shell owns interaction and preferences. All page data stays in the viewport.
mod home;
mod icons;
mod recent;
mod settings;
mod tab_layout;
mod tab_menu;
mod tabs;
mod web_search;
use crate::i18n::{self, Language};
use crate::protocol::State;
use crate::typography::{BODY, CONTROL, HEADING, caption};
use icons::{Icon, icon, logo};
use nsh_core::{
    desktop::{TitleBarOptions, TitleBarStyle, WindowAttributes, WindowMode},
    element::{desktop, input},
    file_dialog::{FileFilter, OpenDialog},
    keymap::When,
    prelude::*,
    storage::Storage,
};
use nsh_platform_windows::{self as win, Appearance};
use recent::RecentFiles;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

// Stable through the Glyphly rename: preferences, recent files and single instance.
pub(crate) const APP_ID: &str = "org.hunlongyu.leafreader";
const TITLE: &str = "Glyphly";
const CHROME: AdaptiveColor = AdaptiveColor::rgb(0xe9ecf1, 0x1b1e25);
const BAR: AdaptiveColor = AdaptiveColor::rgb(0xffffff, 0x262932);
const CAPSULE: AdaptiveColor = AdaptiveColor::rgb(0xf3f5f9, 0x1c1f26);
const INK: AdaptiveColor = AdaptiveColor::rgb(0x252d41, 0xebeef5);
const SUBTLE: AdaptiveColor = AdaptiveColor::rgb(0x657087, 0xaeb7ca);
const LINE: AdaptiveColor = AdaptiveColor::rgb(0xdce1ea, 0x414652);
const HOVER: AdaptiveColor = AdaptiveColor::rgb(0xeff2f7, 0x373d49);
const PRESSED: AdaptiveColor = AdaptiveColor::rgb(0xdce1ea, 0x484f5d);
const ACCENT: AdaptiveColor = AdaptiveColor::rgb(0x4056c5, 0xb5c1ff);
const TINT: AdaptiveColor = AdaptiveColor::rgb(0xe9eeff, 0x363e63);
const CLEAR: AdaptiveColor = AdaptiveColor::TRANSPARENT;
const SCHEME_KEY: &str = "reader.theme";
const SIDEBAR_KEY: &str = "reader.open_thumbnails";
const SIDEBAR_WIDTH_KEY: &str = "reader.sidebar_width";
const REMEMBER_KEY: &str = "reader.remember_recent";

type Tabs = Signal<(Vec<Option<PathBuf>>, usize)>;

fn mouse_history(event: &MouseEvent, state: &State) -> Option<&'static str> {
    match event.button {
        Some(MouseButton::Back) if state.can_back => Some("back"),
        Some(MouseButton::Forward) if state.can_forward => Some("forward"),
        _ => None,
    }
}

// RichEdit counts UTF-16 units. An explicit end excludes the paragraph mark
// that native Select All can highlight even in an empty input.
fn input_end(value: &str) -> u32 {
    value.encode_utf16().count() as u32
}

fn file_label(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

pub fn run() -> std::process::ExitCode {
    // All controls use Rust elements and native components. We do not
    // resolve any nsh/base widgets by name or need built-in scrollbars.
    win::set_ui_sets(Vec::new());
    let options = win::AppOptions {
        app_id: APP_ID.into(),
        title: TITLE.into(),
        single_instance: !cfg!(feature = "bench-stages") && !crate::perf::isolated(),
        size: (1200, 820),
        ..Default::default()
    };
    options.components.register(
        "pdf.viewport",
        Rc::new(|cx| Box::new(crate::viewport::Viewport::new(cx))),
    );
    win::run_app(
        win::AppSource::Rust(
            win::Root::of::<Reader>()
                .app_id(APP_ID)
                .translations(i18n::TRANSLATIONS.clone()),
        ),
        options,
    )
}

#[derive(Clone, Copy)]
struct Ui {
    viewport: ElementRef,
    state: Signal<State>,
    tabs: Tabs,
    home: Signal<bool>,
    first_tab: Stored<usize>,
    tab_drag: Signal<Option<tab_layout::TabDrag>>,
    recent: Signal<RecentFiles>,
    remember_recent: Signal<bool>,
    page: Signal<String>,
    page_edit: Signal<bool>,
    page_ref: ElementRef,
    settings: Signal<bool>,
    language: Signal<Language>,
    preferences: settings::Preferences,
    update: crate::update::Updater,
    tab_menu: Signal<bool>,
    tab_menu_trigger: ElementRef,
    scheme: Signal<Appearance>,
    engine: Signal<web_search::Engine>,
    selection_menu: Signal<Option<Point<Points>>>,
    default_sidebar: Signal<bool>,
    find: Signal<bool>,
    find_ref: ElementRef,
    query: Signal<String>,
    sent: Signal<String>,
    password: Signal<Option<String>>,
    pending_files: Stored<Vec<PathBuf>>,
    window: Stored<desktop::WindowRef>,
    fullscreen: Signal<bool>,
    link_hover: Signal<bool>,
    reveal: Signal<bool>,
    picker: Signal<bool>,
}

impl Ui {
    fn set_language(self, language: Language) {
        if self.language.get_untracked() != language {
            language.select();
            self.language.set(language);
        }
    }

    fn show_settings(self) {
        if self.settings.get() || self.picker.get() || self.password.with(Option::is_some) {
            return;
        }
        self.selection_menu.set(None);
        self.tab_menu.set(false);
        self.tab_drag.set(None);
        if self.page_edit.get() {
            self.page_ref.blur();
        }
        self.settings.set(true);
    }

    fn update_recent(self, change: impl FnOnce(&mut RecentFiles) -> bool) {
        let mut files = self.recent.get_untracked();
        if change(&mut files) {
            files.save();
            self.recent.set(files);
        }
    }

    fn select_page_number(self) {
        self.page_ref.focus();
        let end = self.page.with(|s| input_end(s));
        self.page_ref.set_selection(0, end);
    }

    fn edit_page(self) {
        if self.state.with(|s| s.count == 0) {
            return;
        }
        self.settings.set(false);
        self.tab_menu.set(false);
        self.reveal.set(true);
        if self.page_edit.get() {
            self.select_page_number();
        } else {
            self.page_edit.set(true);
        }
    }

    fn send(self, name: &str) {
        self.viewport.command(name, Value::Null);
    }

    fn show_home(self) {
        if self.password.with(Option::is_some) || self.picker.get() {
            return;
        }
        self.settings.set(false);
        self.tab_menu.set(false);
        self.send("home");
    }

    fn open(self, path: &Path) {
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
        {
            return;
        }
        let Ok(path) = std::path::absolute(path) else {
            return;
        };
        // A second launch must never make the open password box target another file.
        if self.password.with(Option::is_some) {
            self.pending_files.with(|files| files.push(path));
        } else if let Some(s) = path.to_str() {
            self.settings.set(false);
            self.tab_menu.set(false);
            self.viewport.command("open", json!(s));
        }
    }

    fn drain_files(self) {
        for path in self.pending_files.with(std::mem::take) {
            self.open(&path);
        }
    }

    fn pick(self) {
        if self.picker.get() || self.password.with(Option::is_some) {
            return;
        }
        self.picker.set(true);
        self.settings.set(false);
        self.tab_menu.set(false);
        spawn(async move {
            let dialog = OpenDialog::files()
                .title(t!("common.open_pdf"))
                .multiple(true)
                .filter(FileFilter::new(t!("common.pdf_files"), ["pdf"]));
            let result = pick_paths(dialog).await;
            self.picker.set(false);
            if let Ok(Some(paths)) = result {
                for path in paths {
                    self.open(&path);
                }
            }
        });
    }

    fn on_event(self, event: &NativeEvent) {
        match event.name.as_ref() {
            "trimTimer" => {
                let delay = event.data.as_u64().unwrap_or(2500).clamp(1, 2501);
                set_timeout(Duration::from_millis(delay), move || self.send("trimIdle"));
            }
            "zoomTimer" => {
                let delay = event.data.as_u64().unwrap_or(40).clamp(1, 60);
                set_timeout(Duration::from_millis(delay), move || self.send("zoomWake"));
            }
            "pick" => self.pick(),
            "refreshed" => {
                self.selection_menu.set(None);
                self.password.set(None);
            }
            "selectionMenu" => {
                if let Ok([x, y]) = <[f32; 2]>::deserialize(&event.data)
                    && self.password.with(Option::is_none)
                    && !self.settings.get()
                    && !self.home.get()
                {
                    self.selection_menu.set(Some(point(px(x), px(y))));
                }
            }
            "searchSelection" => {
                if let Some(text) = event.data.as_str() {
                    self.engine.get().search(text);
                }
            }
            "openWebLink" => {
                if self.preferences.web_links.get()
                    && !self.settings.get()
                    && let Some(url) = event.data.as_str()
                {
                    web_search::open_link(url);
                }
            }
            "linkHover" => self.link_hover.set(event.data.as_bool().unwrap_or(false)),
            "sidebarWidth" => {
                if let Some(width) = event.data.as_u64() {
                    let _ = Storage::set_item(SIDEBAR_WIDTH_KEY, width.to_string());
                }
            }
            "recentOpen" => {
                if self.remember_recent.get()
                    && let Some(path) = event.data.as_str()
                {
                    self.update_recent(|files| files.record(PathBuf::from(path)));
                }
            }
            "copied" => {
                if let Some(s) = event.data.as_str() {
                    drop(set_clipboard_text(s));
                }
            }
            "password" => {
                self.selection_menu.set(None);
                self.settings.set(false);
                self.tab_menu.set(false);
                self.password.set(Some(
                    event.data.as_str().unwrap_or("password.prompt").to_owned(),
                ));
            }
            "state" => {
                let Ok(mut s) = State::deserialize(&event.data) else {
                    return;
                };
                if let Some(paths) = s.tabs.take() {
                    self.selection_menu.set(None);
                    let (closed, changed) = self.tabs.with(|(old, i)| {
                        (paths.len() < old.len(), old.get(*i) != paths.get(s.active))
                    });
                    if !closed {
                        self.tab_menu.set(false);
                    }
                    self.home
                        .set(paths.get(s.active).is_none_or(Option::is_none));
                    self.tabs.set((paths, s.active));
                    if changed {
                        self.page_edit.set(false);
                        self.find.set(false);
                        self.query.set(String::new());
                        self.sent.set(String::new());
                    }
                }
                if !self.page_edit.get() {
                    self.page.set(page_number(&s));
                }
                let ready = s.count > 0;
                self.state.set(s);
                if ready && self.password.with(Option::is_none) {
                    self.drain_files();
                }
            }
            _ => {}
        }
    }

    fn start_find(self) {
        if self.state.with(|s| s.count == 0) {
            return;
        }
        self.settings.set(false);
        self.selection_menu.set(None);
        self.tab_menu.set(false);
        if self.find.get() {
            self.find_ref.focus();
            let end = self.query.with(|s| input_end(s));
            self.find_ref.set_selection(0, end);
        } else {
            // On first mount auto_focus places a caret without selecting.
            self.find.set(true);
        }
    }

    fn close_find(self) {
        self.find.set(false);
        self.sent.set(String::new());
        self.query.set(String::new());
        self.viewport.command("search", json!(""));
    }

    fn search(self, backwards: bool) {
        let query = self.query.get();
        if self.sent.get() != query {
            self.viewport.command("search", json!(query));
            self.sent.set(query);
        } else if !query.is_empty() {
            self.send(if backwards { "prevHit" } else { "nextHit" });
        }
    }

    fn escape(self) {
        if self.settings.get() {
            self.settings.set(false);
        } else if self.selection_menu.with(Option::is_some) {
            self.selection_menu.set(None);
        } else if self.tab_drag.get().is_some() {
            self.tab_drag.set(None);
        } else if self.password.with(Option::is_some) {
            self.password.set(None);
            self.send("cancelPassword");
            self.drain_files();
        } else if self.tab_menu.get() {
            self.tab_menu.set(false);
        } else if self.page_edit.get() {
            self.page_ref.blur();
        } else if self.find.get() {
            self.close_find();
        } else if self.fullscreen.get() {
            self.window.get().set_mode(WindowMode::Normal);
        } else {
            self.send("escape");
        }
    }

    fn keys(self) {
        let bind = |key: &str, f: Box<dyn Fn()>| {
            on_key(key, move |_| {
                if !self.settings.get() && self.password.with(Option::is_none) {
                    if self.selection_menu.with(Option::is_some) {
                        self.selection_menu.set(None);
                    }
                    f();
                }
            });
        };
        for (key, name) in [
            ("ctrl+w", "close"),
            ("ctrl+shift+t", "reopen"),
            ("ctrl+tab", "nextTab"),
            ("ctrl+shift+tab", "prevTab"),
            ("ctrl+pageup", "prevTab"),
            ("ctrl+pagedown", "nextTab"),
            ("ctrl+c", "copy"),
            ("ctrl+0", "zoomReset"),
            ("ctrl+plus", "zoomIn"),
            ("ctrl+shift+plus", "zoomIn"),
            ("ctrl+minus", "zoomOut"),
            ("alt+left", "back"),
            ("alt+right", "forward"),
            ("home", "first"),
            ("end", "last"),
            ("ctrl+b", "sidebar"),
        ] {
            bind(key, Box::new(move || self.send(name)));
        }
        for (key, amount) in [
            ("up", -0.07),
            ("down", 0.07),
            ("pageup", -0.9),
            ("pagedown", 0.9),
            ("space", 0.9),
            ("shift+space", -0.9),
        ] {
            on_key_with(
                key,
                KeyOptions {
                    repeat: true,
                    when: When::NotEditing,
                    ..Default::default()
                },
                move |_| {
                    if self.password.with(Option::is_none)
                        && !self.settings.get()
                        && !self.tab_menu.get()
                        && self.selection_menu.with(Option::is_none)
                    {
                        self.viewport.command("scroll", json!(amount));
                    }
                },
            );
        }
        for n in 1..=9 {
            bind(
                &format!("ctrl+{n}"),
                Box::new(move || {
                    let len = self.tabs.with(|(names, _)| names.len());
                    let index = if n == 9 { len.saturating_sub(1) } else { n - 1 };
                    if index < len {
                        self.viewport.command("tab", json!(index));
                    }
                }),
            );
        }
        for (key, step) in [("ctrl+shift+pageup", -1), ("ctrl+shift+pagedown", 1)] {
            bind(
                key,
                Box::new(move || {
                    self.tabs.with(|(paths, from)| {
                        if let Some(to) = from.checked_add_signed(step)
                            && to < paths.len()
                            && self.tab_drag.get().is_none()
                        {
                            self.viewport.command("moveTab", json!([from, to]));
                        }
                    });
                }),
            );
        }
        on_key_with(
            "ctrl+shift+a",
            KeyOptions {
                when: When::Always,
                ..Default::default()
            },
            move |_| {
                if !self.settings.get() {
                    self.toggle_tabs()
                }
            },
        );
        on_key_with(
            "ctrl+,",
            KeyOptions {
                when: When::Always,
                ..Default::default()
            },
            move |_| self.show_settings(),
        );
        bind("ctrl+o", Box::new(move || self.pick()));
        bind("ctrl+t", Box::new(move || self.show_home()));
        bind("ctrl+f", Box::new(move || self.start_find()));
        bind("ctrl+l", Box::new(move || self.edit_page()));
        for (key, prev) in [
            ("f3", false),
            ("shift+f3", true),
            ("ctrl+g", false),
            ("ctrl+shift+g", true),
        ] {
            on_key_with(
                key,
                KeyOptions {
                    when: When::Always,
                    ..Default::default()
                },
                move |_| {
                    if self.settings.get() || self.password.with(Option::is_some) {
                        return;
                    }
                    if self.find.get() {
                        self.search(prev);
                    } else {
                        self.start_find();
                    }
                },
            );
        }
        on_key_with(
            "escape",
            KeyOptions {
                when: When::Always,
                ..Default::default()
            },
            move |_| self.escape(),
        );
    }
}

fn page_number(s: &State) -> String {
    if s.count == 0 {
        String::new()
    } else {
        s.page.to_string()
    }
}

#[component]
fn Reader() -> impl IntoElement {
    let mut bar = TitleBarOptions::default();
    bar.style = TitleBarStyle::Hidden;
    bar.height = Some(px(tab_layout::STRIP_HEIGHT));
    let mut attrs = WindowAttributes::default();
    attrs.title_bar = Some(bar);
    attrs.min_size = Some(Some(size(px(580.0), px(370.0))));
    let tabs = signal((Vec::<Option<PathBuf>>::new(), 0usize));
    let update = crate::update::Updater::new();
    desktop::window()
        .id("main")
        .attributes(attrs)
        .default_size(size(px(1200.0), px(820.0)))
        .restore_bounds(true)
        .title(move || {
            tabs.with(|(names, i)| {
                names
                    .get(*i)
                    .and_then(Option::as_deref)
                    .map(|path| format!("{}  ·  {TITLE}", file_label(path)))
                    .unwrap_or_else(|| TITLE.to_owned())
            })
        })
        .content(move || reader_content(tabs, update))
}

fn reader_content(tabs: Tabs, update: crate::update::Updater) -> View {
    let sidebar_width = Storage::get_item(SIDEBAR_WIDTH_KEY).and_then(|v| v.parse::<u32>().ok());
    let scheme = match Storage::get_item(SCHEME_KEY).as_deref() {
        Some("light") => Appearance::Light,
        Some("dark") => Appearance::Dark,
        _ => Appearance::System,
    };
    set_color_scheme(scheme);
    let language = Language::restore();
    #[cfg(feature = "bench-stages")]
    let stage = std::env::var("LEAF_BENCH_STAGE").unwrap_or_default();
    #[cfg(feature = "bench-stages")]
    if stage == "window" {
        return view().flex_1().bg(BAR);
    }
    let ui = Ui {
        viewport: element_ref(),
        state: signal(State::default()),
        tabs,
        // Wait for the viewport's first state so a launch with a PDF skips Home.
        home: signal(false),
        first_tab: stored(0),
        tab_drag: signal(None),
        recent: signal(RecentFiles::load()),
        remember_recent: signal(Storage::get_item(REMEMBER_KEY).as_deref() != Some("false")),
        page: signal(String::new()),
        page_edit: signal(false),
        page_ref: element_ref(),
        settings: signal(false),
        language: signal(language),
        preferences: settings::Preferences::load(),
        update,
        tab_menu: signal(false),
        tab_menu_trigger: element_ref(),
        scheme: signal(scheme),
        engine: signal(web_search::Engine::from_key(
            Storage::get_item(web_search::ENGINE_KEY).as_deref(),
        )),
        selection_menu: signal(None),
        default_sidebar: signal(Storage::get_item(SIDEBAR_KEY).as_deref() != Some("false")),
        find: signal(false),
        find_ref: element_ref(),
        query: signal(String::new()),
        sent: signal(String::new()),
        password: signal(None),
        pending_files: stored(Vec::new()),
        picker: signal(false),
        window: stored(desktop::current_window()),
        fullscreen: signal(false),
        link_hover: signal(false),
        reveal: signal(false),
    };
    ui.keys();
    // NSH's on_back_press targets the host, not a desktop::window.
    // Handle both X buttons once, on release, at the window root.
    let mouse_up = move |event: &MouseEvent| {
        if let Some(command) = ui.state.with(|s| mouse_history(event, s))
            && !ui.settings.get()
            && !ui.picker.get()
            && ui.password.with(Option::is_none)
            && ui.tab_drag.get().is_none()
        {
            ui.selection_menu.set(None);
            ui.send(command);
        }
    };
    // NSH reports modifier changes even over a stationary mouse. Changing
    // the cursor style asks Windows to hit-test again without moving it.
    let hand = signal(false);
    let track_hand = move |e: &MouseEvent| {
        let held = crate::viewport::alt_pan(e.modifiers.alt, e.modifiers.ctrl);
        if held != hand.get_untracked() {
            hand.set(held);
        }
    };
    ui.window.get().on_focus_change(move |focused| {
        if !focused {
            hand.set(false);
            ui.selection_menu.set(None);
            ui.tab_drag.set(None);
        }
    });
    #[cfg(feature = "bench-stages")]
    if stage == "toolbar" {
        return view()
            .flex_1()
            .bg(BAR)
            .child(tabs::strip(ui))
            .child(empty_toolbar(ui));
    }
    #[cfg(feature = "bench-stages")]
    if stage == "side-buttons" && crate::perf::isolated() {
        // Run with the five-page sample. Exercise the same root handler as
        // NSH without sending system-wide input. Expected pages: 1,3,4,3,1,3,4.
        use MouseButton::{Back, Forward, Middle};
        for (ms, page) in [(1000, 3), (1600, 4)] {
            set_timeout(Duration::from_millis(ms), move || {
                ui.viewport.command("page", json!(page))
            });
        }
        for (i, button) in [Back, Back, Back, Middle, Forward, Forward, Forward]
            .into_iter()
            .enumerate()
        {
            set_timeout(Duration::from_millis(2200 + 500 * i as u64), move || {
                mouse_up(&MouseEvent::released(
                    Point::default(),
                    Point::default(),
                    Default::default(),
                    button,
                ));
            });
        }
    }
    #[cfg(feature = "bench-stages")]
    if stage == "reading" || stage == "verify" {
        // Exercise the same commands as interactive use, with idle sampling
        // windows and a burst of wheel-like zoom commands. No OS input.
        for (ms, action) in [
            (6200, "scroll"),
            (7600, "page"),
            (9200, "zoomIn"),
            (9230, "zoomIn"),
            (9260, "zoomIn"),
            (9290, "zoomIn"),
            (13800, "zoomReset"),
            (15200, "first"),
            (19800, "close"),
        ] {
            set_timeout(Duration::from_millis(ms), move || match action {
                "scroll" => ui.viewport.command(action, json!(0.9)),
                "page" => ui.viewport.command(action, json!(132)),
                _ => ui.send(action),
            });
        }
    }
    #[cfg(feature = "bench-stages")]
    if stage == "verify" {
        // After the timed reading run, check tab and find state against the
        // generated five-page fixture, independently of OS keyboard focus.
        for (ms, action) in [
            (23200, "snapshot"),
            (23500, "reopen"),
            (24300, "sample"),
            (25200, "find"),
            (26400, "snapshot"),
            (26700, "nextTab"),
            (27700, "snapshot"),
            (28000, "close"),
            (29000, "snapshot"),
        ] {
            set_timeout(Duration::from_millis(ms), move || match action {
                "sample" => ui.open(
                    &Path::new(env!("CARGO_MANIFEST_DIR")).join("target/samples/reading.pdf"),
                ),
                "find" => {
                    ui.start_find();
                    ui.query.set("等高线".into());
                    ui.search(false);
                }
                "snapshot" => ui.state.with(|state| {
                    crate::perf::snapshot(ui.tabs.with(|(names, _)| names.len()), state)
                }),
                _ => ui.send(action),
            });
        }
    }
    ui.window.get().on_mode_change(move |mode, _| {
        ui.fullscreen.set(mode == WindowMode::FullScreen);
        ui.reveal.set(false);
    });
    // NSH on Windows sends Reopen before queueing SecondInstance. Keep a
    // single receiver, and start it only upon the first additional launch.
    let listening = std::cell::Cell::new(false);
    desktop::on_reopen(move || {
        if !listening.replace(true) {
            spawn(async move {
                loop {
                    let launch = next_second_instance().await;
                    ui.window.get().focus();
                    for arg in launch.args {
                        ui.open(&PathBuf::from(&launch.cwd).join(arg));
                    }
                }
            });
        }
    });
    view()
        .flex_1()
        .bg(BAR)
        .on_mouse_up(mouse_up)
        .on_file_drop(move |e: &FileDropEvent| {
            if ui.settings.get() {
                return;
            }
            for uri in &e.uris {
                if let Ok(url) = url::Url::parse(uri)
                    && url.scheme() == "file"
                    && let Ok(file) = url.to_file_path()
                {
                    ui.open(&file);
                }
            }
        })
        .child(when(
            move || !ui.fullscreen.get() || ui.reveal.get(),
            move || {
                view()
                    .flex_none()
                    .on_mouse_leave(move |_: &MouseEvent| {
                        if !ui.settings.get()
                            && !ui.tab_menu.get()
                            && !ui.page_edit.get()
                            && ui.tab_drag.get().is_none()
                        {
                            ui.reveal.set(false);
                        }
                    })
                    .child(tabs::strip(ui))
                    .child(when(ui.home, move || empty_toolbar(ui)).otherwise(move || toolbar(ui)))
            },
        ))
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .child(
                    native("pdf.viewport")
                        .element_ref(&ui.viewport)
                        .flex_1()
                        .on_context_menu(move |e: &ContextMenuEvent| {
                            ui.selection_menu.set(None);
                            ui.viewport.command(
                                "selectionMenu",
                                json!([
                                    e.position.x.0,
                                    e.position.y.0,
                                    e.page_position.x.0,
                                    e.page_position.y.0,
                                ]),
                            );
                        })
                        .on_mouse_move(track_hand)
                        .on_mouse_up(track_hand)
                        .on_mouse_leave(move |_: &MouseEvent| hand.set(false))
                        .cursor(move || {
                            if hand.get() {
                                Cursor::Grab
                            } else if ui.link_hover.get() {
                                Cursor::Pointer
                            } else {
                                Cursor::Auto
                            }
                        })
                        .prop("altPan", move || json!(hand.get()))
                        .prop("dark", || json!(dark()))
                        .prop("locale", || json!(i18n::display_locale().as_str()))
                        .prop("sidebarWidth", json!(sidebar_width))
                        .prop("defaultSidebar", move || json!(ui.default_sidebar.get()))
                        .prop("defaultChapters", move || {
                            json!(ui.preferences.chapters.get())
                        })
                        .prop("defaultZoom", move || json!(ui.preferences.zoom.get()))
                        .prop("wheelZoom", move || json!(ui.preferences.wheel_zoom.get()))
                        .prop("showLinkPreview", move || {
                            json!(ui.preferences.link_preview.get())
                        })
                        .prop("webLinks", move || json!(ui.preferences.web_links.get()))
                        .on_native_event(move |e: &NativeEvent| ui.on_event(e)),
                )
                .child(when(ui.home, move || home::page(ui)))
                .child(when(ui.find, move || find_box(ui))),
        )
        .child(when(
            move || ui.fullscreen.get() && !ui.reveal.get(),
            move || {
                view()
                    .absolute()
                    .top(px(0.0))
                    .h(px(5.0))
                    .w_full()
                    .on_mouse_enter(move |_: &MouseEvent| ui.reveal.set(true))
            },
        ))
        .child(when(ui.tab_menu, move || tab_menu::menu(ui)))
        .child(when(ui.settings, move || settings::dialog(ui)))
        .child(when(
            move || ui.selection_menu.with(Option::is_some),
            move || web_search::menu(ui),
        ))
        .child(when(
            move || ui.password.with(Option::is_some),
            move || password_box(ui),
        ))
}

fn hint(label: impl IntoReactive<SharedString>) -> View {
    view()
        .bg(INK)
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(6.0))
        .shadow_sm()
        .child(text(label).text_size(px(CONTROL)).text_color(BAR))
}

fn row() -> View {
    view().flex_row().items_center()
}

fn action(label: impl IntoReactive<SharedString> + Copy, f: impl Fn() + 'static) -> View {
    view()
        .flex_none()
        .size(px(32.0))
        .items_center()
        .justify_center()
        .rounded_full()
        .transition_colors()
        .duration(105.)
        .ease_out()
        .cursor_pointer()
        .label(label)
        .role(AccessibilityRole::Button)
        .tooltip(hint(label))
        .hover(|s| s.bg(AdaptiveColor::rgb(0xe3e8f0, 0x373d49)))
        .active(|s| s.bg(PRESSED))
        .focus_visible(|s| s.inset_ring(px(2.0)).inset_ring_color(ACCENT))
        .disabled_style(|s| s.opacity(0.35))
        .on_press(f)
}

fn button(
    glyph: Icon,
    label: impl IntoReactive<SharedString> + Copy,
    f: impl Fn() + 'static,
) -> View {
    action(label, f).child(icon(glyph, 20., INK))
}

// The toolbar and the floating find bar use the same control geometry.
const TOOL_HEIGHT: f32 = 52.;
const TOOL_BUTTON: f32 = 40.;
const TOOL_ICON: f32 = 22.;
const TOOL_EDGE: f32 = (TOOL_HEIGHT - TOOL_BUTTON) / 2.;
const FIELD_HEIGHT: f32 = 36.;
const FIELD_RADIUS: f32 = 8.;
const ZOOM_WIDTH: f32 = 52.;

fn tool_action(label: impl IntoReactive<SharedString> + Copy, f: impl Fn() + 'static) -> View {
    action(label, f).size(px(TOOL_BUTTON))
}

fn tool_button(
    glyph: Icon,
    label: impl IntoReactive<SharedString> + Copy,
    f: impl Fn() + 'static,
) -> View {
    let size = if matches!(glyph, Icon::Close) {
        15.
    } else {
        TOOL_ICON
    };
    tool_action(label, f).child(icon(glyph, size, SUBTLE))
}

fn toggle(
    glyph: Icon,
    label: impl IntoReactive<SharedString> + Copy,
    selected: impl Fn() -> bool + Copy + 'static,
    f: impl Fn() + 'static,
) -> View {
    tool_action(label, f)
        .bg(move || if selected() { TINT } else { CLEAR })
        .child(icon(glyph, TOOL_ICON, move || {
            if selected() { ACCENT } else { SUBTLE }
        }))
}

fn tool_rule() -> View {
    view()
        .flex_none()
        .w(px(1.0))
        .h(px(32.))
        .bg(AdaptiveColor::rgb(0xd2d6df, 0x4b505d))
}

#[derive(Clone, Copy, PartialEq)]
struct ToolbarLayout {
    inset: f32,
    page: f32,
    total: f32,
}

impl ToolbarLayout {
    fn new(width: f32, count: usize) -> Self {
        // Reserve digits by document length so editing and paging never move the tools.
        let (page, total) = match count {
            0..=999 if width < 640. => (44., 32.),
            0..=9999 => (48., 40.),
            _ => (60., 56.),
        };
        Self {
            inset: if width < 640. || (count >= 10_000 && width < 666.) {
                2.
            } else {
                8.
            },
            page,
            total,
        }
    }

    fn divider_width(self) -> f32 {
        1. + 2. * self.inset
    }

    fn navigation_width(self) -> f32 {
        TOOL_EDGE + 3. * TOOL_BUTTON + self.divider_width()
    }

    fn tools_width(self) -> f32 {
        TOOL_EDGE + 2. * TOOL_BUTTON + self.divider_width()
    }
}

fn field() -> Input {
    input()
        .h(px(30.0))
        .px(px(8.0))
        .text_size(px(CONTROL))
        .text_color(INK)
        .rounded(px(6.0))
        .bg(BAR)
        .border_1()
        .border_color(LINE)
        .focus(|s| s.border_color(ACCENT))
        .select_text_on_focus(true)
}

fn toolbar_row() -> View {
    row()
        .flex_none()
        .h(px(TOOL_HEIGHT))
        .px(px(TOOL_EDGE))
        .border_b_1()
        .border_color(LINE)
}

fn settings_button(ui: Ui) -> View {
    toggle(
        Icon::Settings,
        || t!("toolbar.settings"),
        move || ui.settings.get(),
        move || ui.show_settings(),
    )
}

fn empty_toolbar(ui: Ui) -> View {
    toolbar_row()
        .justify_between()
        .child(
            action(|| t!("common.open_pdf_hint"), move || ui.pick())
                .w(px(108.0))
                .h(px(FIELD_HEIGHT))
                .rounded(px(FIELD_RADIUS))
                .flex_row()
                .gap(px(8.0))
                .child(icon(Icon::Open, TOOL_ICON, SUBTLE))
                .child(
                    text(|| t!("common.open_pdf"))
                        .text_size(px(CONTROL))
                        .text_color(INK),
                ),
        )
        .child(settings_button(ui))
}

fn toolbar(ui: Ui) -> View {
    let empty = move || ui.state.with(|s| s.count == 0);
    let layout = computed(move || ToolbarLayout::new(window().width.0, ui.state.with(|s| s.count)));
    let divider = move || tool_rule().mx(move || px(layout.get().inset));
    let navigation = row()
        .flex_1()
        .min_w(move || px(layout.get().navigation_width()))
        .child(
            toggle(
                Icon::Sidebar,
                || t!("toolbar.sidebar"),
                move || ui.state.with(|s| s.sidebar),
                move || ui.send("sidebar"),
            )
            .disabled(empty),
        )
        .child(divider())
        .child(
            tool_button(Icon::Back, || t!("toolbar.back"), move || ui.send("back"))
                .disabled(move || ui.state.with(|s| !s.can_back)),
        )
        .child(
            tool_button(
                Icon::Forward,
                || t!("toolbar.forward"),
                move || ui.send("forward"),
            )
            .disabled(move || ui.state.with(|s| !s.can_forward)),
        );

    let next_fit_page = computed(move || ui.state.with(|s| s.next_fit_page));
    let fit = tool_action(
        move || {
            if next_fit_page.get() {
                t!("settings.zoom.page")
            } else {
                t!("settings.zoom.width")
            }
        },
        move || ui.send("toggleFit"),
    )
    .disabled(empty)
    .child(
        when(
            move || next_fit_page.get(),
            || icon(Icon::FitPage, TOOL_ICON, SUBTLE),
        )
        .otherwise(|| icon(Icon::FitWidth, TOOL_ICON, SUBTLE)),
    );
    let pages = row()
        .flex_none()
        .h(px(TOOL_BUTTON))
        .child(
            when(ui.page_edit, move || {
                // Select after the input's initial value is applied. Keep this
                // callback on the mounted branch and preserve any early typing.
                let initial = ui.page.get_untracked();
                request_animation_frame(move |_| {
                    if ui.page_edit.get() && ui.page.with(|s| s == &initial) {
                        ui.select_page_number();
                    }
                });
                field()
                    .element_ref(&ui.page_ref)
                    .auto_focus(true)
                    .flex_none()
                    .w(move || px(layout.get().page))
                    .h(px(FIELD_HEIGHT))
                    .px(px(4.))
                    .rounded(px(FIELD_RADIUS))
                    .border_color(CLEAR)
                    .bg(CLEAR)
                    .text_center()
                    .value(ui.page)
                    .label(|| t!("toolbar.page"))
                    .tooltip(hint(|| t!("toolbar.go_to")))
                    .disabled(empty)
                    .on_change(move |s: &str| ui.page.set(s.to_owned()))
                    .on_blur(move || {
                        ui.page_edit.set(false);
                        ui.page.set(ui.state.with(page_number));
                    })
                    .on_submit(move |s: &str| {
                        let count = ui.state.with(|s| s.count);
                        if let Ok(n) = s.trim().parse::<usize>()
                            && (1..=count).contains(&n)
                        {
                            ui.viewport.command("page", json!(n));
                        }
                        ui.page_ref.blur();
                    })
            })
            .otherwise(move || {
                action(|| t!("toolbar.go_to"), move || ui.edit_page())
                    .w(move || px(layout.get().page))
                    .h(px(FIELD_HEIGHT))
                    .rounded(px(FIELD_RADIUS))
                    .disabled(empty)
                    .child(
                        text(move || ui.page.get())
                            .text_size(px(CONTROL))
                            .text_color(INK),
                    )
            }),
        )
        .child(
            text(move || ui.state.with(|s| format!("/ {}", s.count)))
                .flex_none()
                .text_color(SUBTLE)
                .text_size(px(CONTROL))
                .ml(px(6.0))
                .w(move || px(layout.get().total)),
        )
        .child(divider())
        .child(
            tool_button(
                Icon::Minus,
                || t!("toolbar.zoom_out"),
                move || ui.send("zoomOut"),
            )
            .disabled(empty),
        )
        .child(
            action(|| t!("toolbar.zoom_reset"), move || ui.send("zoomReset"))
                .w(px(ZOOM_WIDTH))
                .h(px(FIELD_HEIGHT))
                .rounded(px(FIELD_RADIUS))
                .disabled(empty)
                .child(
                    text(move || {
                        ui.state.with(|s| {
                            if s.count == 0 {
                                "—".into()
                            } else {
                                format!("{}%", s.zoom)
                            }
                        })
                    })
                    .text_size(px(CONTROL))
                    .text_color(INK),
                ),
        )
        .child(
            tool_button(
                Icon::Plus,
                || t!("toolbar.zoom_in"),
                move || ui.send("zoomIn"),
            )
            .disabled(empty),
        )
        .child(divider())
        .child(fit)
        .child(
            when(ui.fullscreen, move || {
                tool_button(
                    Icon::ExitFullscreen,
                    || t!("toolbar.exit_fullscreen"),
                    move || ui.window.get().set_mode(WindowMode::Normal),
                )
            })
            .otherwise(move || {
                tool_button(
                    Icon::Fullscreen,
                    || t!("toolbar.fullscreen"),
                    move || ui.window.get().set_mode(WindowMode::FullScreen),
                )
            }),
        );

    let tools = row()
        .flex_1()
        .min_w(move || px(layout.get().tools_width()))
        .justify_end()
        .child(
            toggle(
                Icon::Search,
                || t!("toolbar.find"),
                move || ui.find.get(),
                move || {
                    if ui.find.get() {
                        ui.close_find();
                    } else {
                        ui.start_find();
                    }
                },
            )
            .disabled(empty),
        )
        .child(divider())
        .child(settings_button(ui));
    toolbar_row().child(navigation).child(pages).child(tools)
}

fn floating() -> View {
    view()
        .bg(BAR)
        .border_1()
        .border_color(LINE)
        .rounded(px(16.0))
        .shadow_lg()
}

// A full-window backdrop would swallow the first title-bar drag. Anchored
// overlays receive outside presses even on the native window frame.
fn dropdown(trigger: &ElementRef, open: Signal<bool>, align: Align) -> Overlay {
    overlay()
        .anchor(trigger)
        .align(align)
        .offset(px(9.))
        .on_press_outside(move |_: &Point<Points>| open.set(false))
        .on_cancel(move || open.set(false))
}

fn find_box(ui: Ui) -> View {
    on_key_with(
        "shift+enter",
        KeyOptions {
            when: When::Always,
            ..Default::default()
        },
        move |_| {
            if !ui.settings.get() {
                ui.search(true)
            }
        },
    );
    let submitted = computed(move || {
        ui.query
            .with(|query| !query.is_empty() && ui.sent.with(|sent| sent == query))
    });
    let disabled = move || !submitted.get() || !ui.state.with(|s| s.has_matches);
    // Keep the divider and buttons stationary. The count borrows space
    // from the input only when it needs more than the empty 29-point gap.
    row()
        .absolute()
        .top(move || {
            px(if ui.fullscreen.get() && !ui.reveal.get() {
                8.
            } else {
                -2.
            })
        })
        .right(px(crate::viewport::SCROLL_TRACK + 4.))
        .w(px(368.))
        .h(px(TOOL_HEIGHT))
        .pl(px(12.))
        .pr(px(8.))
        .rounded(px(8.))
        .bg(AdaptiveColor::rgb(0xffffff, 0x1c1f25))
        .shadow_lg()
        .on_press(|| {})
        .child(
            input()
                .element_ref(&ui.find_ref)
                .flex_1()
                .min_w(px(0.))
                .h(px(FIELD_HEIGHT))
                .px(px(10.))
                .rounded(px(FIELD_RADIUS))
                .bg(AdaptiveColor::rgb(0xf1f3f7, 0x262932))
                .text_size(px(BODY))
                .text_color(INK)
                .label(|| t!("find.input"))
                .auto_focus(true)
                .value(ui.query)
                .submit_behavior(SubmitBehavior::Submit)
                .on_change(move |s: &str| {
                    let new = s.to_owned();
                    ui.query.set(new.clone());
                    set_timeout(Duration::from_millis(120), move || {
                        if ui.query.get() == new && ui.sent.get() != new {
                            ui.search(false);
                        }
                    });
                })
                .on_submit(move |_: &str| ui.search(false)),
        )
        .child(
            row()
                .flex_none()
                .min_w(px(29.))
                .px(px(9.))
                .justify_center()
                .child(
                    text(move || {
                        if submitted.get() {
                            ui.state.with(|s| s.search.clone())
                        } else {
                            String::new()
                        }
                    })
                    .text_size(px(CONTROL))
                    .text_color(SUBTLE),
                ),
        )
        .child(tool_rule().mr(px(8.)))
        .child(
            tool_button(Icon::Up, || t!("find.previous"), move || ui.search(true))
                .disabled(disabled),
        )
        .child(
            tool_button(Icon::Down, || t!("find.next"), move || ui.search(false))
                .disabled(disabled),
        )
        .child(tool_button(
            Icon::Close,
            || t!("find.close"),
            move || ui.close_find(),
        ))
}

fn password_box(ui: Ui) -> View {
    let password = signal(String::new());
    let submit = move || {
        let value = password.get();
        password.set(String::new());
        ui.password.set(None);
        ui.viewport.command("password", json!(value));
    };
    view()
        .absolute()
        .inset(px(0.0))
        .bg(rgba(0x11192d66))
        .justify_center()
        .items_center()
        .on_press(|| {})
        .child(
            floating()
                .w(px(360.0))
                .p(px(22.0))
                .gap(px(15.0))
                .child(
                    text(|| t!("password.title"))
                        .text_color(INK)
                        .text_size(px(HEADING))
                        .font_weight(FontWeight::SEMIBOLD),
                )
                .child(
                    text(move || {
                        ui.password
                            .with(|key| t!(key.as_deref().unwrap_or("password.prompt")))
                    })
                    .text_color(SUBTLE)
                    .text_size(px(CONTROL)),
                )
                .child(
                    field()
                        .h(px(36.0))
                        .placeholder(|| t!("password.placeholder"))
                        .auto_focus(true)
                        .masked(true)
                        .on_change(move |s: &str| password.set(s.to_owned()))
                        .on_submit(move |_: &str| submit()),
                )
                .child(
                    row()
                        .gap(px(9.0))
                        .justify_end()
                        .child(
                            view()
                                .rounded(px(7.0))
                                .px(px(17.0))
                                .py(px(8.0))
                                .hover(|s| s.bg(HOVER))
                                .on_press(move || ui.escape())
                                .child(
                                    text(|| t!("password.cancel"))
                                        .text_size(px(CONTROL))
                                        .text_color(INK),
                                ),
                        )
                        .child(
                            view()
                                .rounded(px(7.0))
                                .px(px(17.0))
                                .py(px(8.0))
                                .bg(ACCENT)
                                .on_press(submit)
                                .child(
                                    text(|| t!("password.open"))
                                        .text_size(px(CONTROL))
                                        .text_color(BAR),
                                ),
                        ),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn side_buttons_follow_the_enabled_toolbar_actions_on_release() {
        let release = |button| {
            MouseEvent::released(
                Point::default(),
                Point::default(),
                Default::default(),
                button,
            )
        };
        for (can_back, can_forward) in [(false, false), (true, false), (false, true), (true, true)]
        {
            let state = State {
                can_back,
                can_forward,
                ..State::default()
            };
            assert_eq!(
                mouse_history(&release(MouseButton::Back), &state),
                can_back.then_some("back")
            );
            assert_eq!(
                mouse_history(&release(MouseButton::Forward), &state),
                can_forward.then_some("forward")
            );
            for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
                assert_eq!(mouse_history(&release(button), &state), None);
            }
            for held in [MouseButton::Back, MouseButton::Forward] {
                let moving = MouseEvent::new(
                    Point::default(),
                    Point::default(),
                    Default::default(),
                    Some(held),
                );
                assert_eq!(mouse_history(&moving, &state), None);
            }
        }
    }

    #[test]
    fn input_selection_ends_at_the_last_utf16_unit() {
        assert_eq!(input_end(""), 0);
        assert_eq!(input_end("等高线"), 3);
        assert_eq!(input_end("A𠮷 B"), 5);
    }

    #[test]
    fn toolbar_fits_at_minimum_and_breakpoints_without_shrinking_buttons() {
        // A 580-point window can have two points of non-client borders.
        for width in [578., 580., 639., 640., 665., 666., 760., 1200.] {
            for count in [1, 999, 1000, 9999, 10_000, 200_000] {
                let layout = ToolbarLayout::new(width, count);
                let center = 4. * TOOL_BUTTON
                    + layout.page
                    + 6.
                    + layout.total
                    + 2. * layout.divider_width()
                    + ZOOM_WIDTH;
                let needed =
                    2. * TOOL_EDGE + layout.navigation_width() + center + layout.tools_width();
                assert!(needed <= width, "{needed} > {width} for {count} pages");
                if count < 1000 || width >= 640. {
                    let side = (width - center) * 0.5 - TOOL_EDGE;
                    assert!(side >= layout.navigation_width().max(layout.tools_width()));
                }
            }
        }
    }
}
