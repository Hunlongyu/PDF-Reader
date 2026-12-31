//! The shell owns interaction and preferences. All page data stays in the viewport.
#[cfg(feature = "pro")]
mod bookmarks;
mod drops;
mod home;
mod icons;
mod navigation;
mod panel;
mod popup;
mod print;
#[cfg(feature = "pro")]
mod pro;
mod properties;
mod recent;
mod session;
mod settings;
mod shortcuts;
#[cfg(feature = "pro")]
mod stats;
mod storage_mode;
#[cfg(feature = "pro")]
pub(crate) use storage_mode::ocr_dir;
mod tab_context;
mod tab_layout;
mod tab_menu;
mod tabs;
mod toolbar;
mod web_search;
mod window;
use crate::i18n::{self, Language};
use crate::protocol::State;
use crate::typography::{BODY, CONTROL, HEADING, caption};
#[cfg(windows)]
use crate::update::Updater;
use icons::{Icon, icon, logo};
use nsh_core::{
    desktop::{TitleBarOptions, TitleBarStyle, WindowAttributes, WindowMode},
    element::{desktop, input},
    keymap::When,
    prelude::*,
    storage::Storage,
};
#[cfg(target_os = "linux")]
use nsh_platform_linux::{self as platform, Appearance};
#[cfg(target_os = "macos")]
use nsh_platform_macos::{self as platform, Appearance};
#[cfg(windows)]
use nsh_platform_windows::{self as platform, Appearance};
use recent::RecentFiles;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

// Keep the default data directory stable across display name changes.
#[cfg(not(feature = "pro"))]
pub(crate) const APP_ID: &str = "org.hunlongyu.leafreader";
#[cfg(not(feature = "pro"))]
const TITLE: &str = "PDF Reader";
#[cfg(feature = "pro")]
pub(crate) const APP_ID: &str = "org.hunlongyu.leafreader.pro";
#[cfg(feature = "pro")]
const TITLE: &str = "PDF Reader Pro";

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
const PANEL_WIDTH_KEY: &str = "reader.panel_width";
const REMEMBER_KEY: &str = "reader.remember_recent";

type Tabs = Signal<(Vec<Option<PathBuf>>, usize)>;

#[cfg(unix)]
#[derive(Clone, Copy)]
struct Updater;

#[cfg(unix)]
impl Updater {
    fn new() -> Self {
        Self
    }

    fn needs_attention(self) -> bool {
        false
    }
}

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

fn show_error(title: String, message: String) {
    spawn(async move {
        let _ = nsh_core::element::dialog(AlertDialogRequest {
            id: 0,
            title: Some(title),
            message: Some(message),
            buttons: vec![nsh_core::DialogButton {
                text: t!("web.ok"),
                style: nsh_core::DialogButtonStyle::Default,
            }],
            cancelable: true,
            sheet: false,
            input: None,
        })
        .await;
    });
}

pub fn run() -> std::process::ExitCode {
    // All controls use Rust elements and native components. We do not
    // resolve any nsh/base widgets by name or need built-in scrollbars.
    platform::set_ui_sets(Vec::new());
    let data_dir = storage_mode::active_dir();
    let options = platform::AppOptions {
        app_id: storage_mode::instance_id(data_dir.as_deref()),
        data_dir,
        title: TITLE.into(),
        #[cfg(any(windows, target_os = "linux"))]
        single_instance: !cfg!(feature = "bench-stages") && !crate::perf::isolated(),
        size: window::FALLBACK,
        ..Default::default()
    };
    #[cfg(windows)]
    use crate::viewport::Viewport as Component;
    #[cfg(target_os = "linux")]
    use crate::viewport::linux::Component;
    #[cfg(target_os = "macos")]
    use crate::viewport::macos::Component;
    options
        .components
        .register("pdf.viewport", Rc::new(|cx| Box::new(Component::new(cx))));
    let root = platform::Root::of::<Reader>()
        .app_id(APP_ID)
        .translations(i18n::TRANSLATIONS.clone());
    #[cfg(target_os = "macos")]
    let root = root.url_schemes([nsh_core::file_type::FILE_SCHEME]);
    let status = platform::run_app(platform::AppSource::Rust(root), options);
    #[cfg(target_os = "linux")]
    let status = status.into();
    status
}

#[derive(Clone, Copy)]
struct Ui {
    shortcuts: Signal<shortcuts::Bindings>,
    viewport: ElementRef,
    state: Signal<State>,
    tabs: Tabs,
    home: Signal<bool>,
    first_tab: Stored<usize>,
    tab_drag: Signal<Option<tab_layout::TabDrag>>,
    tab_context: Signal<Option<(usize, Point<Points>)>>,
    recent: Signal<RecentFiles>,
    session: Stored<session::Reading>,
    #[cfg(feature = "pro")]
    stats: stats::Stats,
    remember_recent: Signal<bool>,
    page: Signal<String>,
    page_edit: Signal<bool>,
    page_ref: ElementRef,
    settings: Signal<bool>,
    panel: panel::Panel,
    properties: Signal<properties::Panel>,
    properties_revision: Signal<u64>,
    language: Signal<Language>,
    preferences: settings::Preferences,
    #[cfg(feature = "pro")]
    pro: pro::Workspace,
    update: Updater,
    tab_menu: Signal<bool>,
    tab_menu_trigger: ElementRef,
    scheme: Signal<Appearance>,
    engine: Signal<web_search::Engine>,
    selection_menu: Signal<Option<(Point<Points>, bool)>>,
    default_sidebar: Signal<bool>,
    find: Signal<bool>,
    find_ref: ElementRef,
    find_generation: Signal<u64>,
    outline_ref: ElementRef,
    outline_query: Signal<String>,
    outline_focused: Signal<bool>,
    outline_hint: Signal<Option<(String, f32)>>,
    match_case: Signal<bool>,
    whole_word: Signal<bool>,
    query: Signal<String>,
    sent: Signal<String>,
    password: Signal<Option<String>>,
    pending_files: Stored<Vec<PathBuf>>,
    dropped: Stored<drops::Files>,
    window: Stored<desktop::WindowRef>,
    windowed_mode: Stored<WindowMode>,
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

    fn dialog_open(self) -> bool {
        self.settings.get()
    }

    fn prepare_dialog(self) -> bool {
        if self.dialog_open() || self.picker.get() || self.password.with(Option::is_some) {
            return false;
        }
        #[cfg(feature = "pro")]
        self.cancel_ocr_region();
        self.selection_menu.set(None);
        self.tab_context.set(None);
        self.tab_menu.set(false);
        self.tab_drag.set(None);
        if self.page_edit.get() {
            self.page_ref.blur();
        }
        if self.find.get() {
            self.find_ref.blur();
        }
        true
    }

    fn show_settings(self) {
        if self.prepare_dialog() {
            self.settings.set(true);
        }
    }

    fn update_recent(self, change: impl FnOnce(&mut RecentFiles) -> bool) {
        let mut files = self.recent.get_untracked();
        if change(&mut files) {
            self.recent.with_untracked(|old| {
                if files.paths().len() < old.paths().len() {
                    self.session
                        .with(|session| session.forget_removed(old, &files));
                    if files.paths().is_empty() {
                        self.send("forgetPending");
                    }
                }
            });
            files.save();
            self.recent.set(files);
            self.flush_reading();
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
            self.viewport
                .command("open", json!([s, self.saved_position(path.as_path())]));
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
            let result = FileDialog::new()
                .title(t!("common.open_pdf"))
                .filter(FileFilter::new(t!("common.pdf_files"), ["pdf"]))
                .open_files()
                .await;
            self.picker.set(false);
            if let Ok(paths) = result {
                for path in paths {
                    self.open(&path);
                }
            }
        });
    }

    fn on_event(self, event: &NativeEvent) {
        match event.name.as_ref() {
            #[cfg(feature = "pro")]
            "readingActivity" => self.stats.activity(),
            "position" => {
                #[cfg(feature = "pro")]
                self.stats.activity();
                self.position_changed(&event.data)
            }
            "openFailed" => {
                if let Some(path) = event.data.as_str() {
                    self.session
                        .with(|session| session.failed(PathBuf::from(path)));
                    self.flush_reading();
                }
            }
            "selectionError" => {
                let message = t!(event.data.as_str().unwrap_or("pdf.extract_text"));
                show_error(t!("selection.error"), message);
            }
            "wheelFrame" => {
                request_animation_frame(move |_| self.send("wheelTick"));
            }
            "selectionTimer" => {
                set_timeout(Duration::from_millis(24), move || {
                    self.send("selectionTick")
                });
            }
            "tabPrepared" => self.viewport.command("commitTab", event.data.clone()),
            "tabTimer" => {
                let ticket = event.data.clone();
                set_timeout(Duration::from_millis(120), move || {
                    self.viewport.command("tabWake", ticket)
                });
            }
            "trimTimer" => {
                let delay = event.data.as_u64().unwrap_or(2500).clamp(1, 2501);
                set_timeout(Duration::from_millis(delay), move || self.send("trimIdle"));
            }
            "zoomTimer" => {
                let delay = event.data.as_u64().unwrap_or(40).clamp(1, 60);
                set_timeout(Duration::from_millis(delay), move || self.send("zoomWake"));
            }
            "pick" => self.pick(),
            "properties" => self.receive_properties(&event.data),
            "printStatus" => self.panel.print.receive(&event.data),
            #[cfg(feature = "pro")]
            "proText" => self.receive_pro_text(&event.data),
            #[cfg(feature = "pro")]
            "translationPage" => self.translation_page(&event.data),
            #[cfg(feature = "pro")]
            "parallelPosition" => self.parallel_position(&event.data),
            #[cfg(feature = "pro")]
            "parallelFrames" => self.parallel_frames(&event.data),
            #[cfg(feature = "pro")]
            "parallelSelection" => self.parallel_selection(&event.data),
            #[cfg(feature = "pro")]
            "translationChapters" => self.translation_chapters(&event.data),
            #[cfg(feature = "pro")]
            "ocrRegion" => self.receive_ocr_region(&event.data),
            #[cfg(feature = "pro")]
            "indexProgress" => self.index_progress(&event.data),
            #[cfg(feature = "pro")]
            "retrieved" => self.retrieved(&event.data),
            #[cfg(feature = "pro")]
            "ocrError" => self.scan_error(event.data.as_str().unwrap_or_default()),
            #[cfg(feature = "pro")]
            "proSelection" => self.fill_translation(&event.data),
            "refreshed" => {
                self.recheck_find();
                self.panel.print.refreshed();
                #[cfg(feature = "pro")]
                self.pro.refresh(event.data == Value::Bool(true));
                self.reset_properties();
                self.selection_menu.set(None);
                self.password.set(None);
            }
            "imageError" => {
                let message = t!(event.data.as_str().unwrap_or("pdf.extract_image"));
                show_error(t!("selection.image_error"), message);
            }
            "selectionMenu" | "imageMenu" => {
                if let Ok([x, y]) = <[f32; 2]>::deserialize(&event.data)
                    && self.password.with(Option::is_none)
                    && !self.dialog_open()
                    && !self.home.get()
                    && !self.tab_menu.get()
                    && self.tab_context.with(Option::is_none)
                {
                    let image = event.name.as_ref() == "imageMenu";
                    self.selection_menu.set(Some((point(px(x), px(y)), image)));
                }
            }
            "findSelection" => {
                if let Ok((id, text)) = <(u64, String)>::deserialize(&event.data)
                    && self.find.get()
                    && id == self.find_generation.get()
                    && !text.is_empty()
                {
                    let end = input_end(&text);
                    self.query.set(text);
                    self.submit_search();
                    set_timeout(Duration::from_millis(16), move || {
                        if self.find.get() && self.find_generation.get() == id {
                            self.find_ref.set_selection(0, end);
                        }
                    });
                }
            }
            "searchSelection" => {
                if let Some(text) = event.data.as_str() {
                    self.engine.get().search(text);
                }
            }
            "openWebLink" => {
                if self.preferences.web_links.get()
                    && !self.dialog_open()
                    && let Some(url) = event.data.as_str()
                {
                    web_search::open_link(url);
                }
            }
            "linkHover" => self.link_hover.set(event.data.as_bool().unwrap_or(false)),
            "outlineHint" => self
                .outline_hint
                .set(<(String, f32)>::deserialize(&event.data).ok()),
            "sidebarWidth" | "panelWidth" => {
                if let Some(width) = event.data.as_u64() {
                    let key = if event.name.as_ref() == "panelWidth" {
                        PANEL_WIDTH_KEY
                    } else {
                        SIDEBAR_WIDTH_KEY
                    };
                    let _ = Storage::set_item(key, width.to_string());
                }
            }
            "recentOpen" => {
                if self.remember_recent.get()
                    && let Some(path) = event.data.as_str()
                    && !self.dropped.with(|files| files.contains(Path::new(path)))
                {
                    self.session.with(|s| s.opened(Path::new(path)));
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
                self.tab_context.set(None);
                self.settings.set(false);
                self.tab_menu.set(false);
                self.password.set(Some(
                    event.data.as_str().unwrap_or("password.prompt").to_owned(),
                ));
            }
            // Snapshot the outgoing tools before changing tabs. Notify views
            // and archive observers only after the incoming state is complete.
            "state" => batch(|| {
                let Ok(mut s) = State::deserialize(&event.data) else {
                    return;
                };
                let tabs_updated = s.tabs.is_some();
                if let Some(paths) = s.tabs.take() {
                    self.selection_menu.set(None);
                    self.tab_context.set(None);
                    let (closed, changed) = self.tabs.with(|(old, i)| {
                        (paths.len() < old.len(), old.get(*i) != paths.get(s.active))
                    });
                    if !closed {
                        self.tab_menu.set(false);
                    }
                    self.home
                        .set(paths.get(s.active).is_none_or(Option::is_none));
                    self.panel_documents(&paths, s.active);
                    self.tabs.set((paths, s.active));
                    self.flush_reading();
                    if changed {
                        self.reset_properties();
                        self.outline_query.set(String::new());
                        self.page_edit.set(false);
                    }
                }
                if !self.page_edit.get() {
                    self.page.set(page_number(&s));
                }
                let ready = s.count > 0;
                let identified = s.fingerprint.filter(|id| {
                    self.state.with_untracked(|prev| {
                        tabs_updated || prev.fingerprint != Some(*id) || prev.active != s.active
                    })
                });
                let unlocked = ready && !s.identifying;
                let fingerprint = s.fingerprint;
                self.state.set(s);
                if let Some(id) = identified {
                    self.reading_identified(id);
                    #[cfg(feature = "pro")]
                    {
                        self.bookmarks_identified(id);
                        self.migrate_chat();
                    }
                }
                if unlocked {
                    self.restore_find(fingerprint);
                    #[cfg(feature = "pro")]
                    self.pro.opened(self, fingerprint);
                }
                if ready && self.password.with(Option::is_none) {
                    self.drain_files();
                }
            }),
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
        let id = self.find_generation.get().wrapping_add(1);
        self.find_generation.set(id);
        self.viewport.command("findSelection", json!(id));
    }

    fn open_results(self) {
        // Expanding a collapsed list must not replace an edited query with
        // the original PDF selection, or restart an in-progress search.
        if self.find.get() {
            self.find_ref.focus();
        } else {
            self.start_find();
        }
        self.viewport.command("showResults", json!(true));
    }

    fn toggle_results(self) {
        if self.state.with(|s| s.results_open) {
            self.viewport.command("showResults", json!(false));
        } else {
            self.show_tool(panel::Tab::Search);
        }
    }

    fn close_find(self) {
        self.discard_pending_find();
        self.find_generation.update(|g| *g = g.wrapping_add(1));
        self.find.set(false);
        #[cfg(feature = "pro")]
        self.pro.search_scans.set(false);
        self.close_tool(panel::Tab::Search);
        self.sent.set(String::new());
        self.query.set(String::new());
        self.send("search");
    }

    fn schedule_find(self) {
        let generation = self.find_generation.get_untracked();
        set_timeout(Duration::from_millis(120), move || {
            if self.find_generation.get_untracked() == generation
                && self.find.get_untracked()
                && self.query.get_untracked() != self.sent.get_untracked()
            {
                self.submit_search();
            }
        });
    }

    fn submit_search(self) {
        self.discard_pending_find();
        let query = self.query.get();
        let request = json!({
            "query":query,
            "match_case": self.match_case.get(),
            "whole_word": self.whole_word.get(),
        });
        #[cfg(feature = "pro")]
        let request = {
            let mut options = request;
            options["ocr"] = self.pro.search_scans.get().into();
            options["tier"] = json!(self.pro.ocr_tier());
            options
        };
        self.viewport.command("search", request);
        self.sent.set(query);
    }

    fn search(self, backwards: bool) {
        let query = self.query.get();
        if self.sent.get() != query {
            self.submit_search();
        } else if !query.is_empty() {
            self.send(if backwards { "prevHit" } else { "nextHit" });
        }
    }

    fn exit_fullscreen(self) {
        self.window.get().set_mode(self.windowed_mode.get());
    }

    fn escape(self) {
        #[cfg(feature = "pro")]
        if self.cancel_ocr_region() {
            return;
        }
        if self.settings.get() {
            self.settings.set(false);
        } else if self.tab_context.with(Option::is_some) {
            self.tab_context.set(None);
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
        } else if self.state.with(|s| s.outline_open)
            && (self.outline_focused.get() || !self.find.get())
            && !self.outline_query.get().is_empty()
        {
            self.filter_outline("");
        } else if self.state.with(|s| s.panel_width > 0 && !s.results_open) {
            self.viewport.command("showResults", json!(false));
        } else if self.find.get() {
            self.close_find();
        } else if self.fullscreen.get() {
            self.exit_fullscreen();
        } else {
            self.send("escape");
        }
    }

    fn keys(self, bindings: shortcuts::Bindings) {
        fn register(
            bindings: &shortcuts::Bindings,
            key: &str,
            options: KeyOptions,
            handler: impl Fn(&str) + 'static,
        ) {
            let key = bindings.get(key).map(String::as_str).unwrap_or(key);
            if !key.is_empty() {
                on_key_with(key, options, handler);
            }
        }
        let bind = |key: &str, f: Box<dyn Fn()>| {
            let close_tab = key == "mod+w";
            // Clicking a scrollbar match keeps the query focused. Reserve
            // Alt+arrows for history while plain arrows still edit the query.
            let mut options = KeyOptions::default();
            if matches!(key, "alt+left" | "alt+right" | "mod+f") {
                options.when = When::Always;
            }
            register(&bindings, key, options, move |_| {
                if !self.dialog_open() && self.password.with(Option::is_none) {
                    #[cfg(feature = "pro")]
                    self.stats.activity();
                    if self.tab_context.with(Option::is_some) {
                        if close_tab {
                            tab_context::close_target(self);
                            return;
                        }
                        self.tab_context.set(None);
                    }
                    if self.selection_menu.with(Option::is_some) {
                        self.selection_menu.set(None);
                    }
                    f();
                }
            });
        };
        for (key, name) in [
            ("mod+w", "close"),
            ("mod+shift+t", "reopen"),
            ("ctrl+tab", "nextTab"),
            ("ctrl+shift+tab", "prevTab"),
            ("mod+pageup", "prevTab"),
            ("mod+pagedown", "nextTab"),
            ("mod+c", "copy"),
            ("mod+shift+c", "smartCopy"),
            ("mod+0", "zoomReset"),
            ("mod+r", "rotateRight"),
            ("mod+shift+r", "rotateLeft"),
            ("mod+plus", "zoomIn"),
            ("mod+shift+plus", "zoomIn"),
            ("mod+minus", "zoomOut"),
            ("alt+left", "back"),
            ("alt+right", "forward"),
            ("home", "first"),
            ("end", "last"),
            ("mod+b", "sidebar"),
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
            register(
                &bindings,
                key,
                KeyOptions {
                    repeat: true,
                    when: When::NotEditing,
                    ..Default::default()
                },
                move |_| {
                    if self.password.with(Option::is_none)
                        && !self.dialog_open()
                        && !self.tab_menu.get()
                        && self.tab_context.with(Option::is_none)
                        && self.selection_menu.with(Option::is_none)
                    {
                        self.viewport.command("scroll", json!(amount));
                    }
                },
            );
        }
        for n in 1..=9 {
            bind(
                &format!("mod+{n}"),
                Box::new(move || {
                    let len = self.tabs.with(|(names, _)| names.len());
                    let index = if n == 9 { len.saturating_sub(1) } else { n - 1 };
                    if index < len {
                        self.viewport.command("tab", json!(index));
                    }
                }),
            );
        }
        for (key, step) in [("mod+shift+pageup", -1), ("mod+shift+pagedown", 1)] {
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
        register(
            &bindings,
            "mod+shift+a",
            KeyOptions {
                when: When::Always,
                ..Default::default()
            },
            move |_| {
                if !self.dialog_open() {
                    self.toggle_tabs()
                }
            },
        );
        register(
            &bindings,
            "mod+,",
            KeyOptions {
                when: When::Always,
                ..Default::default()
            },
            move |_| self.show_settings(),
        );
        for (key, tab) in [
            ("mod+d", panel::Tab::Properties),
            ("mod+p", panel::Tab::Print),
        ] {
            register(
                &bindings,
                key,
                KeyOptions {
                    when: When::Always,
                    ..Default::default()
                },
                move |_| {
                    if self.state.with(|s| s.count > 0) && self.prepare_dialog() {
                        self.show_tool(tab);
                    }
                },
            );
        }
        bind("mod+o", Box::new(move || self.pick()));
        #[cfg(feature = "pro")]
        bind(
            "mod+shift+b",
            Box::new(move || self.show_tool(panel::Tab::Bookmarks)),
        );
        bind("mod+t", Box::new(move || self.show_home()));
        bind("mod+f", Box::new(move || self.start_find()));
        register(
            &bindings,
            "mod+shift+f",
            KeyOptions {
                when: When::Always,
                ..Default::default()
            },
            move |_| {
                if !self.dialog_open()
                    && self.password.with(Option::is_none)
                    && self.state.with(|s| s.count > 0)
                {
                    self.show_tool(panel::Tab::Search);
                }
            },
        );
        bind("mod+l", Box::new(move || self.edit_page()));
        for (key, prev) in [
            ("f3", false),
            ("shift+f3", true),
            ("mod+g", false),
            ("mod+shift+g", true),
        ] {
            register(
                &bindings,
                key,
                KeyOptions {
                    when: When::Always,
                    ..Default::default()
                },
                move |_| {
                    if self.dialog_open() || self.password.with(Option::is_some) {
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
        register(
            &bindings,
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
    attrs.smooth_wheel = Some(true);
    attrs.title_bar = Some(bar);
    attrs.min_size = Some(Some(window::MIN_SIZE));
    let launch = window::launch();
    let tabs = signal((Vec::<Option<PathBuf>>::new(), 0usize));
    let update = Updater::new();
    desktop::window()
        .id("main")
        .attributes(attrs)
        .default_size(launch.content)
        .default_position(launch.position)
        .default_mode(launch.mode)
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

fn reader_content(tabs: Tabs, update: Updater) -> View {
    let panel_width = Storage::get_item(PANEL_WIDTH_KEY).and_then(|v| v.parse::<u32>().ok());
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
    let recent = RecentFiles::load();
    let reading = session::Reading::load(&recent);
    let ui = Ui {
        shortcuts: signal(shortcuts::load()),
        viewport: element_ref(),
        state: signal(State::default()),
        tabs,
        // Wait for the viewport's first state so a launch with a PDF skips Home.
        home: signal(false),
        first_tab: stored(0),
        tab_drag: signal(None),
        tab_context: signal(None),
        recent: signal(recent),
        session: stored(reading),
        #[cfg(feature = "pro")]
        stats: stats::Stats::new(),
        remember_recent: signal(Storage::get_item(REMEMBER_KEY).as_deref() != Some("false")),
        page: signal(String::new()),
        page_edit: signal(false),
        page_ref: element_ref(),
        settings: signal(false),
        panel: panel::Panel::new(),
        properties: signal(properties::Panel::default()),
        properties_revision: signal(0),
        language: signal(language),
        preferences: settings::Preferences::load(),
        #[cfg(feature = "pro")]
        pro: pro::Workspace::new(),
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
        find_generation: signal(0),
        outline_ref: element_ref(),
        outline_query: signal(String::new()),
        outline_focused: signal(false),
        outline_hint: signal(None),
        match_case: signal(false),
        whole_word: signal(false),
        query: signal(String::new()),
        sent: signal(String::new()),
        password: signal(None),
        pending_files: stored(Vec::new()),
        dropped: stored(drops::Files::default()),
        picker: signal(false),
        window: stored(desktop::current_window()),
        windowed_mode: stored(WindowMode::Normal),
        fullscreen: signal(false),
        link_hover: signal(false),
        reveal: signal(false),
    };
    window::remember(ui.window.get(), ui.windowed_mode);
    let startup = json!(ui.startup());
    desktop::on_app_quit(move || {
        #[cfg(feature = "pro")]
        ui.stats.stop();
        ui.flush_reading();
        async {}
    });
    ui.window.get().on_close_press(move |_| {
        #[cfg(feature = "pro")]
        ui.stats.stop();
        ui.flush_reading();
    });
    // NSH removes owner-scoped bindings before this effect reruns.
    effect(move || ui.keys(ui.shortcuts.get()));
    #[cfg(feature = "pro")]
    ui.listen_notices();
    storage_mode::warn_if_unwritable();
    ui.watch_properties();
    #[cfg(feature = "pro")]
    ui.watch_translation();
    #[cfg(feature = "pro")]
    ui.watch_ai_batches();
    #[cfg(feature = "pro")]
    ui.watch_stats();
    // NSH's on_back_press targets the host, not a desktop::window.
    // Handle both X buttons once, on release, at the window root.
    let mouse_up = move |event: &MouseEvent| {
        #[cfg(feature = "pro")]
        ui.stats.activity();
        if let Some(command) = ui.state.with(|s| mouse_history(event, s))
            && !ui.dialog_open()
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
            ui.flush_reading();
            ui.outline_hint.set(None);
            hand.set(false);
            ui.selection_menu.set(None);
            ui.tab_context.set(None);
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
    if stage == "tab-switch" && crate::perf::isolated() {
        // Supply two local samples on the command line. Exercise both panel
        // widths, then issue two switches within one frame to cancel the first.
        set_timeout(Duration::from_millis(750), move || {
            #[cfg(not(feature = "pro"))]
            ui.show_tool(panel::Tab::Properties);
            #[cfg(feature = "pro")]
            ui.seed_switch_draft(panel::Tab::Chat);
        });
        #[cfg(feature = "pro")]
        set_timeout(Duration::from_millis(980), move || ui.toggle_tools());
        #[cfg(feature = "pro")]
        set_timeout(Duration::from_millis(1160), move || {
            assert_eq!(ui.state.with_untracked(|s| s.panel_width), 0);
            ui.toggle_tools();
        });
        #[cfg(feature = "pro")]
        for (step, tab) in [
            (2, panel::Tab::Translate),
            (4, panel::Tab::Chat),
            (7, panel::Tab::Translate),
        ] {
            set_timeout(Duration::from_millis(1530 + 450 * step), move || {
                ui.seed_switch_draft(tab)
            });
        }
        #[cfg(feature = "pro")]
        set_timeout(Duration::from_millis(5130), move || {
            ui.show_tool(panel::Tab::Translate)
        });
        for step in 0..10 {
            let delay = 1350 + step * 450;
            set_timeout(Duration::from_millis(delay), move || ui.send("nextTab"));
            set_timeout(Duration::from_millis(delay + 320), move || {
                ui.state
                    .with(|s| crate::perf::snapshot(ui.tabs.with(|(t, _)| t.len()), s));
                #[cfg(feature = "pro")]
                ui.verify_switch_draft(step);
            });
        }
        set_timeout(Duration::from_millis(5900), move || {
            ui.send("nextTab");
            ui.send("nextTab");
        });
        set_timeout(Duration::from_millis(6300), move || {
            ui.state
                .with(|s| crate::perf::snapshot(ui.tabs.with(|(t, _)| t.len()), s));
            #[cfg(feature = "pro")]
            ui.verify_switch_draft(9);
            desktop::quit();
        });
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
    // NSH queues any second launch until a listener is ready. Keep a
    // single receiver, and start it only upon the first additional launch.
    #[cfg(any(windows, target_os = "linux"))]
    let listening = std::cell::Cell::new(false);
    #[cfg(any(windows, target_os = "linux"))]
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
    // Finder delivers documents via Apple events, including cold starts.
    #[cfg(target_os = "macos")]
    spawn(async move {
        loop {
            let paths = next_open_files().await;
            ui.window.get().focus();
            for path in paths {
                ui.open(&path);
            }
        }
    });
    let dragging = signal(false);
    let first_only = signal(false);
    view()
        .flex_1()
        .bg(BAR)
        .on_mouse_up(mouse_up)
        .on_file_drag_enter(move |e: &FileDragEvent| {
            first_only.set(false);
            dragging.set(!ui.dialog_open() && (e.links.is_empty() || !e.uris.is_empty()))
        })
        .on_file_drag_over(move |e: &MouseEvent| first_only.set(e.modifiers.shift))
        .on_file_drag_leave(move || dragging.set(false))
        .on_file_drop(move |e: &FileDropEvent| {
            dragging.set(false);
            if ui.dialog_open() {
                return;
            }
            for uri in &e.uris {
                if let Ok(url) = url::Url::parse(uri)
                    && url.scheme() == "file"
                    && let Ok(file) = url.to_file_path()
                    && file
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
                {
                    ui.open(&file);
                    if e.modifiers.shift {
                        return;
                    }
                }
            }
            if !e.files.is_empty() {
                ui.open_promised(&e.files, e.modifiers.shift);
            }
        })
        .child(when(
            move || !ui.fullscreen.get() || ui.reveal.get(),
            move || {
                view()
                    .flex_none()
                    .on_mouse_leave(move |_: &MouseEvent| {
                        if !ui.dialog_open()
                            && !ui.tab_menu.get()
                            && ui.tab_context.with(Option::is_none)
                            && !ui.page_edit.get()
                            && ui.tab_drag.get().is_none()
                        {
                            ui.reveal.set(false);
                        }
                    })
                    .child(tabs::strip(ui))
                    .child(
                        when(ui.home, move || empty_toolbar(ui))
                            .otherwise(move || toolbar::bar(ui)),
                    )
            },
        ))
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .child(
                    native("pdf.viewport")
                        .element_ref(&ui.viewport)
                        .prop("startup", startup)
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
                        .prop("panelWidth", json!(panel_width))
                        .prop("defaultSidebar", move || json!(ui.default_sidebar.get()))
                        .prop("defaultChapters", move || {
                            json!(ui.preferences.chapters.get())
                        })
                        .prop("defaultZoom", move || json!(ui.preferences.zoom.get()))
                        .prop("smoothWheel", || json!(!reduce_motion()))
                        .prop("wheelZoom", move || json!(ui.preferences.wheel_zoom.get()))
                        .prop("showLinkPreview", move || {
                            json!(ui.preferences.link_preview.get())
                        })
                        .prop("webLinks", move || json!(ui.preferences.web_links.get()))
                        .on_native_event(move |e: &NativeEvent| ui.on_event(e)),
                )
                .child(when(ui.home, move || home::page(ui)))
                .child(when(
                    move || ui.state.with(|s| s.outline_open),
                    move || navigation::outline(ui),
                ))
                .child(dynamic(move || navigation::outline_hint(ui)))
                .children(panel::layers(ui))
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
        .child(when(dragging, move || {
            view()
                .absolute()
                .top(px(0.))
                .left(px(0.))
                .w_full()
                .h_full()
                .pointer_events(PointerEvents::None)
                .border_2()
                .border_color(ACCENT)
                .items_center()
                .justify_center()
                .child(
                    view().bg(BAR).rounded(px(10.)).p(px(16.)).child(
                        text(move || {
                            if first_only.get() {
                                t!("drop.first")
                            } else {
                                t!("drop.hint")
                            }
                        })
                        .text_color(INK)
                        .text_size(px(HEADING)),
                    ),
                )
        }))
        .child(when(ui.tab_menu, move || tab_menu::menu(ui)))
        .child(tab_context::layer(ui))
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
        .rounded(px(popup::RADIUS))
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
        move || ui.key_hint("mod+,", t!("toolbar.settings")),
        move || ui.settings.get(),
        move || ui.show_settings(),
    )
    .child(when(
        move || ui.update.needs_attention(),
        || {
            view()
                .absolute()
                .top(px(5.))
                .right(px(5.))
                .size(px(9.))
                .rounded_full()
                .bg(ACCENT)
                .border_1()
                .border_color(BAR)
                .pointer_events(PointerEvents::None)
        },
    ))
}

fn empty_toolbar(ui: Ui) -> View {
    toolbar_row()
        .justify_between()
        .child(
            action(
                move || ui.key_hint("mod+o", t!("common.open_pdf_hint")),
                move || ui.pick(),
            )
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
            if !ui.dialog_open() && !ui.state.with(|s| s.panel_width > 0 && !s.results_open) {
                ui.search(true)
            }
        },
    );
    let submitted = computed(move || {
        ui.query
            .with(|query| !query.is_empty() && ui.sent.with(|sent| sent == query))
    });
    let disabled = move || !submitted.get() || !ui.state.with(|s| s.has_matches);
    let size = move || px(navigation::control_size(ui));
    let results = move || ui.state.with(|s| s.results_open);
    let bar = row()
        .absolute()
        .top(move || {
            px(if ui.fullscreen.get() && !ui.reveal.get() {
                8.
            } else {
                -2.
            })
        })
        .right(move || {
            px(ui.state.with(|s| s.panel_width as f32) + crate::viewport::SCROLL_TRACK + 4.)
        })
        .w(move || px(navigation::find_width(ui)))
        .h(px(TOOL_HEIGHT))
        .pl(px(12.))
        .pr(px(8.))
        .rounded(px(popup::RADIUS))
        .bg(AdaptiveColor::rgb(0xffffff, 0x1c1f25))
        .shadow_md()
        .on_press(|| {})
        .child(
            input()
                .element_ref(&ui.find_ref)
                .flex_1()
                .min_w(px(0.))
                .h(px(FIELD_HEIGHT))
                .px(px(10.))
                .rounded(px(popup::CONTROL_RADIUS))
                .bg(AdaptiveColor::rgb(0xf1f3f7, 0x262932))
                .text_size(px(BODY))
                .text_color(INK)
                .label(|| t!("find.input"))
                .auto_focus(true)
                .value(ui.query)
                .submit_behavior(SubmitBehavior::Submit)
                .on_change(move |s: &str| {
                    ui.discard_pending_find();
                    ui.find_generation
                        .set(ui.find_generation.get().wrapping_add(1));
                    ui.query.set(s.to_owned());
                    ui.schedule_find();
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
        .child(navigation::option(ui, ui.match_case, "find.case", "Aa"))
        .child(navigation::option(ui, ui.whole_word, "find.whole", "ab"));
    #[cfg(feature = "pro")]
    let bar = bar.child(
        action(|| t!("pro.ocr.search"), move || ui.toggle_scan_search())
            .size(size)
            .bg(move || {
                if ui.pro.search_scans.get() {
                    TINT
                } else {
                    CLEAR
                }
            })
            .child(text("OCR").text_size(px(11.)).text_color(move || {
                if ui.pro.search_scans.get() {
                    ACCENT
                } else {
                    SUBTLE
                }
            })),
    );
    bar.child(
        action(
            move || ui.key_hint("mod+shift+f", t!("find.list")),
            move || ui.toggle_results(),
        )
        .size(size)
        .bg(move || if results() { TINT } else { CLEAR })
        .child(icon(Icon::Results, 18., move || {
            if results() { ACCENT } else { SUBTLE }
        })),
    )
    .child(tool_rule().mx(px(4.)))
    .child(
        tool_button(Icon::Up, || t!("find.previous"), move || ui.search(true))
            .size(size)
            .disabled(disabled),
    )
    .child(
        tool_button(Icon::Down, || t!("find.next"), move || ui.search(false))
            .size(size)
            .disabled(disabled),
    )
    .child(tool_button(Icon::Close, || t!("find.close"), move || ui.close_find()).size(size))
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
        .bg(rgba(popup::SCRIM))
        .justify_center()
        .items_center()
        .on_press(|| {})
        .child(
            popup::surface()
                .w(px(380.))
                .p(px(popup::INSET))
                .gap(px(12.))
                .child(popup::heading(|| t!("password.title")))
                .child(
                    text(move || {
                        ui.password
                            .with(|key| t!(key.as_deref().unwrap_or("password.prompt")))
                    })
                    .text_color(SUBTLE)
                    .text_size(px(BODY)),
                )
                .child(
                    field()
                        .rounded(px(popup::CONTROL_RADIUS))
                        .h(px(36.0))
                        .label(|| t!("password.placeholder"))
                        .placeholder(|| t!("password.placeholder"))
                        .auto_focus(true)
                        .masked(true)
                        .on_change(move |s: &str| password.set(s.to_owned()))
                        .on_submit(move |_: &str| submit()),
                )
                .child(
                    row()
                        .gap(px(8.))
                        .mt(px(4.))
                        .justify_end()
                        .child(
                            popup::command("password.cancel", INK, move || ui.escape())
                                .min_w(px(76.))
                                .hover(|s| s.bg(HOVER))
                                .active(|s| s.bg(PRESSED)),
                        )
                        .child(
                            popup::command("password.open", BAR, submit)
                                .min_w(px(76.))
                                .bg(ACCENT)
                                .hover(|s| s.opacity(0.92))
                                .active(|s| s.opacity(0.84))
                                .focus_visible(|s| s.inset_ring_color(INK)),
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
}
