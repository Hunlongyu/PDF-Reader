//! Shared right panel. Search results are painted by the viewport below the
//! tab strip. Other tools occupy the same bounds without covering the splitter.
use super::*;
use std::collections::HashMap;

#[cfg(feature = "pro")]
mod retained;
#[cfg(feature = "pro")]
pub(super) use retained::ready as tool_ready;

const PAPER: AdaptiveColor = AdaptiveColor::rgb(0xf9fafc, 0x21242c);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Tab {
    Properties,
    Print,
    Search,
    #[cfg(feature = "pro")]
    Bookmarks,
    #[cfg(feature = "pro")]
    Chat,
    #[cfg(feature = "pro")]
    Translate,
    #[cfg(feature = "pro")]
    Ocr,
}

impl Tab {
    fn name(self) -> &'static str {
        match self {
            Self::Properties => "properties.title",
            Self::Print => "print.title",
            Self::Search => "find.results",
            #[cfg(feature = "pro")]
            Self::Bookmarks => "pro.bookmarks.title",
            #[cfg(feature = "pro")]
            Self::Chat => "pro.chat",
            #[cfg(feature = "pro")]
            Self::Translate => "pro.translate",
            #[cfg(feature = "pro")]
            Self::Ocr => "pro.ocr.title",
        }
    }

    fn short(self) -> &'static str {
        match self {
            Self::Properties => "panel.properties",
            Self::Print => self.name(),
            Self::Search => "panel.search",
            #[cfg(feature = "pro")]
            Self::Bookmarks => self.name(),
            #[cfg(feature = "pro")]
            Self::Chat => "pro.AI",
            #[cfg(feature = "pro")]
            Self::Translate => "pro.short.translate",
            #[cfg(feature = "pro")]
            Self::Ocr => "pro.ocr.short",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Properties => Icon::Info,
            Self::Print => Icon::Print,
            Self::Search => Icon::Search,
            #[cfg(feature = "pro")]
            Self::Bookmarks => Icon::Bookmark,
            #[cfg(feature = "pro")]
            Self::Chat => Icon::Sparkles,
            #[cfg(feature = "pro")]
            Self::Translate => Icon::Translate,
            #[cfg(feature = "pro")]
            Self::Ocr => Icon::Ocr,
        }
    }
}

#[derive(Clone, Default, Debug, PartialEq)]
struct Tools {
    opened: Vec<Tab>,
    active: Option<Tab>,
}

impl Tools {
    fn activate(&mut self, tab: Tab) {
        if !self.opened.contains(&tab) {
            self.opened.push(tab);
        }
        self.active = Some(tab);
    }

    fn remove(&mut self, tab: Tab) {
        self.opened.retain(|t| *t != tab);
        if self.active == Some(tab) {
            self.active = self.opened.last().copied();
        }
    }
}

// Keep the edited text separate from the last submitted query. The viewport
// owns the hits and restores them without jumping to the first match again.
#[derive(Default)]
struct Find {
    fingerprint: Option<[u8; 32]>,
    open: bool,
    query: String,
    sent: String,
    match_case: bool,
    whole_word: bool,
    #[cfg(feature = "pro")]
    scans: bool,
}

impl Find {
    fn checked(self, fingerprint: Option<[u8; 32]>) -> Self {
        if fingerprint.is_some() && self.fingerprint == fingerprint {
            self
        } else {
            Self {
                open: self.open,
                ..Self::default()
            }
        }
    }
}

#[derive(Default)]
struct Document {
    tools: Tools,
    find: Find,
    print: print::Draft,
    properties_y: f32,
    #[cfg(feature = "pro")]
    bookmarks: bookmarks::Draft,
    #[cfg(feature = "pro")]
    pro: pro::Document,
}

#[derive(Clone, Copy)]
pub(super) struct Panel {
    tools: Signal<Tools>,
    #[cfg(feature = "pro")]
    views: retained::Views,
    suspended: Stored<HashMap<PathBuf, Document>>,
    pending_find: Stored<Option<Find>>,
    pub(super) properties_y: Stored<f32>,
    pub(super) print: print::Panel,
    #[cfg(feature = "pro")]
    pub(super) bookmarks: Stored<bookmarks::Draft>,
}

impl Panel {
    #[cfg(feature = "pro")]
    pub(super) fn disable_saved_ocr(self) {
        self.pending_find.with(|pending| {
            if let Some(saved) = pending {
                saved.scans = false;
            }
        });
        self.suspended.with(|map| {
            for doc in map.values_mut() {
                doc.find.scans = false;
            }
        });
    }

    #[cfg(feature = "pro")]
    pub(super) fn clear_suspended_chats(self, only: Option<[u8; 32]>) {
        self.views.clear_chats(only);
        self.suspended.with(|map| {
            for doc in map.values_mut() {
                doc.pro.clear_if_matching(only);
            }
        });
    }

    pub(super) fn new() -> Self {
        Self {
            tools: signal(Tools::default()),
            #[cfg(feature = "pro")]
            views: retained::Views::new(),
            suspended: stored(HashMap::new()),
            pending_find: stored(None),
            properties_y: stored(0.),
            print: print::Panel::new(),
            #[cfg(feature = "pro")]
            bookmarks: stored(bookmarks::Draft::default()),
        }
    }

    pub(super) fn active(self) -> Option<Tab> {
        self.tools.with(|tools| tools.active)
    }
}

impl Ui {
    fn find_snapshot(self) -> Find {
        self.panel
            .pending_find
            .replace(None)
            .unwrap_or_else(|| Find {
                fingerprint: self.state.with_untracked(|s| s.fingerprint),
                open: self.find.get_untracked(),
                query: self.query.get_untracked(),
                sent: self.sent.get_untracked(),
                match_case: self.match_case.get_untracked(),
                whole_word: self.whole_word.get_untracked(),
                #[cfg(feature = "pro")]
                scans: self.pro.search_scans.get_untracked(),
            })
    }

    fn apply_find(self, saved: Find) {
        self.find_generation.update(|g| *g = g.wrapping_add(1));
        self.query.set(saved.query);
        self.sent.set(saved.sent);
        self.match_case.set(saved.match_case);
        self.whole_word.set(saved.whole_word);
        #[cfg(feature = "pro")]
        self.pro.search_scans.set(saved.scans);
        self.find.set(saved.open);
    }

    pub(super) fn discard_pending_find(self) {
        self.panel.pending_find.replace(None);
    }

    fn defer_find(self, saved: Find) {
        self.apply_find(Find::default());
        let keep = saved.open || saved.match_case || saved.whole_word;
        self.panel.pending_find.replace(keep.then_some(saved));
    }

    pub(super) fn recheck_find(self) {
        // A refreshed PDF may be a different file at the same path.
        self.defer_find(self.find_snapshot());
    }

    pub(super) fn restore_find(self, fingerprint: Option<[u8; 32]>) {
        if let Some(saved) = self.panel.pending_find.replace(None) {
            let mut saved = saved.checked(fingerprint);
            saved.open |= self.find.get_untracked();
            let edited = saved.open && saved.sent != saved.query;
            self.apply_find(saved);
            if edited {
                self.schedule_find();
            }
        }
    }

    pub(super) fn panel_documents(self, paths: &[Option<PathBuf>], active: usize) {
        let path = paths.get(active).and_then(Option::as_ref);
        let previous = self
            .tabs
            .with_untracked(|(tabs, i)| tabs.get(*i).cloned().flatten());
        let open = |p: &PathBuf| paths.iter().flatten().any(|current| current == p);
        let panel = self.panel;
        panel.suspended.with(|map| map.retain(|p, _| open(p)));
        if previous.as_ref() == path {
            return;
        }
        if let Some(old) = previous.filter(open) {
            let tools = panel.tools.get_untracked();
            let doc = Document {
                find: self.find_snapshot(),
                print: panel.print.snapshot(),
                properties_y: panel.properties_y.get(),
                #[cfg(feature = "pro")]
                bookmarks: panel.bookmarks.replace(bookmarks::Draft::default()),
                #[cfg(feature = "pro")]
                pro: self.pro.snapshot(&tools.opened),
                tools,
            };
            panel.suspended.with(|map| map.insert(old, doc));
        }
        let doc = path
            .and_then(|p| panel.suspended.with(|map| map.remove(p)))
            .unwrap_or_default();
        panel.tools.set(doc.tools);
        panel.print.restore(doc.print);
        panel.properties_y.replace(doc.properties_y);
        self.defer_find(doc.find);
        #[cfg(feature = "pro")]
        {
            panel.bookmarks.replace(doc.bookmarks);
            self.pro.switch_to(doc.pro);
        }
    }

    pub(super) fn show_tool(self, tab: Tab) {
        if self.state.with(|s| s.count == 0) {
            return;
        }
        self.panel.tools.update(|tools| tools.activate(tab));
        if tab == Tab::Search {
            self.open_results();
        } else {
            self.send("showTool");
        }
    }

    pub(super) fn close_tool(self, tab: Tab) {
        let active = self.panel.active();
        self.panel.tools.update(|tools| tools.remove(tab));
        if active != Some(tab) {
            return;
        }
        #[cfg(feature = "pro")]
        if matches!(tab, Tab::Chat | Tab::Translate | Tab::Ocr) {
            self.cancel_tool(tab);
        }
        if self.state.with(|s| s.panel_width > 0) {
            if let Some(next) = self.panel.active() {
                self.show_tool(next);
            } else {
                self.viewport.command("showResults", json!(false));
            }
        } else if tab == Tab::Search {
            // Ctrl+B can temporarily hide results without dismissing them.
            self.send("closeHiddenResults");
        }
    }

    pub(super) fn toggle_tools(self) {
        if self.state.with(|s| s.panel_width > 0) {
            #[cfg(feature = "pro")]
            self.keep_split_reading();
            self.viewport.command("showResults", json!(false));
        } else {
            #[cfg(feature = "pro")]
            let default = Tab::Chat;
            #[cfg(not(feature = "pro"))]
            let default = Tab::Search;
            self.show_tool(self.panel.active().unwrap_or(default));
        }
    }
}

pub(super) fn tool(ui: Ui, tab: Tab) -> View {
    let active = move || ui.state.with(|s| s.panel_width > 0) && ui.panel.active() == Some(tab);
    toggle(
        tab.icon(),
        move || match tab {
            Tab::Properties => ui.key_hint("mod+d", t!("properties.hint")),
            Tab::Print => ui.key_hint("mod+p", t!("print.hint")),
            #[cfg(feature = "pro")]
            Tab::Bookmarks => ui.key_hint("mod+shift+b", t!("pro.bookmarks.hint")),
            _ => t!(tab.name()),
        },
        active,
        move || {
            if active() {
                ui.toggle_tools()
            } else {
                ui.show_tool(tab)
            }
        },
    )
    .disabled(move || ui.state.with(|s| s.count == 0))
}

// Reserve padding, the close button and the gaps around the spacer. Even
// two-character labels get tight with many tabs in the narrowest panel.
fn icon_only(width: f32, count: usize, chinese: bool) -> bool {
    let available = width - 10. - 29. - 2. * (count + 1) as f32;
    available < count as f32 * if chinese { 30. } else { 68. }
}

// A fast tab switch should never flash a loading label. The timer belongs
// to this branch and goes away with it on completion or another switch.
fn loading() -> View {
    let show = signal(false);
    set_timeout(Duration::from_millis(120), move || show.set(true));
    view().p(px(12.)).child(when(show, || {
        text(|| t!("reader.loading"))
            .text_size(px(BODY))
            .text_color(SUBTLE)
    }))
}

// The strip can stay mounted when two books use the same tools. Native
// editors, scroll views and their callbacks must belong to one book. Key
// them by the document rather than its slot, which changes on reorder.
fn body_document(tabs: Tabs) -> Memo<Option<PathBuf>> {
    computed(move || tabs.with(|(paths, i)| paths.get(*i).cloned().flatten()))
}

pub(super) fn layers(ui: Ui) -> impl IntoIterator<Item = View> {
    // Collapsing the strip must not remove the editors owned by open books.
    let panel = view().absolute().top(px(0.)).right(px(0.)).child(when(
        move || ui.state.with(|s| s.panel_width > 0),
        move || strip_and_body(ui),
    ));
    #[cfg(feature = "pro")]
    let layers = [ui.parallel_reader(), panel.child(retained::layers(ui))];
    #[cfg(not(feature = "pro"))]
    let layers = [panel];
    layers
}

fn strip_and_body(ui: Ui) -> View {
    // Leave five pixels beside the divider for native resizing. Search rows
    // and their independent scrollbar remain painted by the PDF viewport.
    let width = move || px((ui.state.with(|s| s.panel_width) as f32 - 5.).max(0.));
    let document = body_document(ui.tabs);
    let waiting = computed(move || {
        #[cfg(feature = "pro")]
        match ui.panel.active() {
            Some(Tab::Bookmarks) => return ui.state.with(|s| s.count == 0 || s.identifying),
            Some(Tab::Chat | Tab::Translate) => return !retained::ready(ui),
            Some(Tab::Ocr) if ui.pro.restoring.get() => return true,
            _ => {}
        }
        ui.state.with(|s| s.count == 0)
    });
    view()
        .w(width)
        .child(dynamic(move || {
            let tools = ui.panel.tools.get();
            let Some(active) = tools.active else {
                return view();
            };
            let count = tools.opened.len();
            row()
                .h(px(crate::viewport::HEAD))
                .pl(px(6.))
                .pr(px(4.))
                .gap(px(2.))
                .role(AccessibilityRole::Tablist)
                .children(tools.opened.into_iter().map(move |tab| {
                    let selected = active == tab;
                    let color = if selected { ACCENT } else { SUBTLE };
                    let narrow = move || {
                        icon_only(width().0, count, i18n::display_locale().language() == "zh")
                    };
                    let name = move || t!(if count == 1 { tab.name() } else { tab.short() });
                    let mut item = row()
                        .h_full()
                        .justify_center()
                        .min_w(px(0.))
                        .label(move || t!(tab.name()))
                        .role(AccessibilityRole::Tab)
                        .accessibility_state(move || AccessibilityState {
                            selected,
                            ..Default::default()
                        })
                        .cursor_pointer()
                        .hover(|s| s.bg(HOVER))
                        .border_b(px(2.))
                        .border_color(if selected { ACCENT } else { CLEAR })
                        .on_press(move || ui.show_tool(tab))
                        .tooltip(hint(move || t!(tab.name())))
                        .child(
                            when(narrow, move || icon(tab.icon(), 16., color)).otherwise(
                                move || text(name).text_size(px(BODY)).text_color(color).truncate(),
                            ),
                        );
                    if count == 1 {
                        item = item.px(px(9.));
                    } else {
                        item = item.flex_1();
                    }
                    item
                }))
                .child(if count == 1 {
                    view().flex_1()
                } else {
                    view().w(px(1.))
                })
                .child(
                    action(|| t!("panel.close"), move || ui.close_tool(active))
                        .size(px(28.))
                        .disabled(move || ui.state.with(|s| s.count == 0))
                        .child(icon(Icon::Close, 15., SUBTLE)),
                )
        }))
        .child(when(
            move || ui.panel.active().is_some_and(|tab| tab != Tab::Search),
            move || {
                view()
                    .w_full()
                    .h(move || px(body_height(ui)))
                    .bg(PAPER)
                    .overflow_hidden()
                    .on_press(|| {})
                    .child(dynamic(move || {
                        if document.get().is_none() {
                            return view();
                        }
                        if waiting.get() {
                            return loading();
                        }
                        match ui.panel.active() {
                            Some(Tab::Properties) => properties::content(ui),
                            Some(Tab::Print) => print::content(ui),
                            #[cfg(feature = "pro")]
                            Some(Tab::Bookmarks) => bookmarks::panel(ui),
                            #[cfg(feature = "pro")]
                            Some(Tab::Ocr) => pro::ocr_panel(ui),
                            _ => view(),
                        }
                    }))
            },
        ))
}

pub(super) fn body_height(ui: Ui) -> f32 {
    let chrome = if ui.fullscreen.get() && !ui.reveal.get() {
        0.
    } else {
        tab_layout::STRIP_HEIGHT + TOOL_HEIGHT
    };
    (window().height.0 - chrome - crate::viewport::HEAD).max(0.)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn properties_remount_on_document_change_but_not_tab_reorder() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let a = Some(PathBuf::from("a.pdf"));
        let b = Some(PathBuf::from("b.pdf"));
        let (owner, (tabs, tools, mounts)) = nsh_core::element::create_root(|| {
            let tabs = signal((vec![a.clone(), b.clone()], 0));
            let document = body_document(tabs);
            let tools = signal(Some(Tab::Properties));
            let mounts = stored(Vec::new());
            effect(move || mounts.with(|seen| seen.push((document.get(), tools.get()))));
            (tabs, tools, mounts)
        });
        tabs.set((vec![b.clone(), a.clone()], 1));
        tabs.set((vec![b.clone(), a.clone()], 0));
        batch(|| {
            tools.set(Some(Tab::Search));
            tabs.set((vec![b.clone(), a.clone()], 1));
        });
        assert_eq!(
            mounts.get(),
            [
                (a.clone(), Some(Tab::Properties)),
                (b, Some(Tab::Properties)),
                (a, Some(Tab::Search)),
            ]
        );
        owner.dispose();
    }

    #[test]
    fn draft_and_last_search_are_distinct_and_only_resume_for_the_same_pdf() {
        let saved = || Find {
            fingerprint: Some([8; 32]),
            open: true,
            query: "updated".into(),
            sent: "original".into(),
            whole_word: true,
            match_case: true,
            #[cfg(feature = "pro")]
            scans: true,
        };
        let restored = saved().checked(Some([8; 32]));
        assert_eq!(restored.query, "updated");
        assert_eq!(restored.sent, "original");
        assert!(restored.whole_word && restored.match_case && restored.open);
        for id in [None, Some([1; 32])] {
            let clean = saved().checked(id);
            assert!(clean.open && clean.query.is_empty() && clean.sent.is_empty());
            assert!(!clean.match_case && !clean.whole_word);
        }
    }

    #[test]
    fn properties_and_search_are_independent_and_reopen_in_order() {
        let mut tools = Tools::default();
        tools.activate(Tab::Properties);
        assert_eq!(tools.opened, [Tab::Properties]);
        tools.activate(Tab::Search);
        tools.activate(Tab::Properties);
        assert_eq!(tools.opened, [Tab::Properties, Tab::Search]);
        tools.remove(Tab::Search);
        assert_eq!(tools.active, Some(Tab::Properties));
        tools.activate(Tab::Search);
        tools.remove(Tab::Search);
        assert_eq!(tools.active, Some(Tab::Properties));
        tools.remove(Tab::Properties);
        assert_eq!(tools, Tools::default());
    }

    #[cfg(feature = "pro")]
    #[test]
    fn tools_fit_the_narrowest_panel_as_icons() {
        assert!(icon_only(215., 7, true));
        assert!(icon_only(215., 7, false));
        assert!(icon_only(215., 6, true));
        assert!(icon_only(215., 6, false));
        assert!(!icon_only(300., 6, true));
        assert!(!icon_only(485., 6, false));
        assert!(!icon_only(215., 1, false));
    }

    #[cfg(feature = "pro")]
    #[test]
    fn tabs_only_appear_on_use_and_keep_first_use_order() {
        let mut tools = Tools::default();
        assert_eq!(tools.active, None);
        tools.activate(Tab::Search);
        assert_eq!(tools.opened, [Tab::Search]);
        tools.activate(Tab::Chat);
        tools.activate(Tab::Search);
        tools.activate(Tab::Translate);
        assert_eq!(tools.opened, [Tab::Search, Tab::Chat, Tab::Translate]);
        tools.activate(Tab::Properties);
        tools.activate(Tab::Bookmarks);
        tools.activate(Tab::Ocr);
        tools.activate(Tab::Chat);
        tools.activate(Tab::Ocr);
        tools.activate(Tab::Bookmarks);
        assert_eq!(
            tools.opened,
            [
                Tab::Search,
                Tab::Chat,
                Tab::Translate,
                Tab::Properties,
                Tab::Bookmarks,
                Tab::Ocr,
            ]
        );
        assert_eq!(tools.active, Some(Tab::Bookmarks));
        tools.remove(Tab::Search);
        assert_eq!(tools.active, Some(Tab::Bookmarks));
        tools.remove(Tab::Bookmarks);
        assert_eq!(tools.active, Some(Tab::Ocr));
        tools.remove(Tab::Ocr);
        assert_eq!(tools.active, Some(Tab::Properties));
        tools.remove(Tab::Properties);
        assert_eq!(tools.active, Some(Tab::Translate));
        tools.remove(Tab::Translate);
        assert_eq!(tools.active, Some(Tab::Chat));
        tools.remove(Tab::Chat);
        assert_eq!(tools, Tools::default());
    }
}
