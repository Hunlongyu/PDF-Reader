//! Shared right panel. Search results are painted by the viewport below the
//! tab strip. Other tools occupy the same bounds without covering the splitter.
use super::*;
use std::collections::HashMap;

const PAPER: AdaptiveColor = AdaptiveColor::rgb(0xf9fafc, 0x21242c);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tab {
    Properties,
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

#[derive(Default)]
struct Document {
    tools: Tools,
    #[cfg(feature = "pro")]
    pro: pro::Document,
}

#[derive(Clone, Copy)]
pub(super) struct Panel {
    tools: Signal<Tools>,
    suspended: Stored<HashMap<PathBuf, Document>>,
}

impl Panel {
    #[cfg(feature = "pro")]
    pub(super) fn clear_suspended_chats(self) {
        self.suspended.with(|map| {
            for doc in map.values_mut() {
                doc.pro.clear_chat();
            }
        });
    }

    pub(super) fn new() -> Self {
        Self {
            tools: signal(Tools::default()),
            suspended: stored(HashMap::new()),
        }
    }

    pub(super) fn active(self) -> Option<Tab> {
        self.tools.with(|tools| tools.active)
    }
}

impl Ui {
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
            let mut tools = panel.tools.get_untracked();
            // The viewport clears its search on document changes.
            tools.remove(Tab::Search);
            let doc = Document {
                tools,
                #[cfg(feature = "pro")]
                pro: self.pro.snapshot(),
            };
            panel.suspended.with(|map| map.insert(old, doc));
        }
        let doc = path
            .and_then(|p| panel.suspended.with(|map| map.remove(p)))
            .unwrap_or_default();
        panel.tools.set(doc.tools);
        #[cfg(feature = "pro")]
        self.pro.switch_to(doc.pro);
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
        move || {
            t!(match tab {
                Tab::Properties => "properties.hint",
                #[cfg(feature = "pro")]
                Tab::Bookmarks => "pro.bookmarks.hint",
                _ => tab.name(),
            })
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
// two-character labels get tight with six tabs in the narrowest panel.
fn icon_only(width: f32, count: usize, chinese: bool) -> bool {
    let available = width - 10. - 29. - 2. * (count + 1) as f32;
    available < count as f32 * if chinese { 30. } else { 68. }
}

pub(super) fn panel(ui: Ui) -> View {
    // Leave five pixels beside the divider for native resizing. Search rows
    // and their independent scrollbar remain painted by the PDF viewport.
    let width = move || px((ui.state.with(|s| s.panel_width) as f32 - 5.).max(0.));
    view()
        .absolute()
        .right(px(0.))
        .top(px(0.))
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
                    .child(dynamic(move || match ui.panel.active() {
                        Some(Tab::Properties) => properties::content(ui),
                        #[cfg(feature = "pro")]
                        Some(Tab::Bookmarks) => bookmarks::panel(ui),
                        #[cfg(feature = "pro")]
                        Some(Tab::Chat) => pro::chat(ui),
                        #[cfg(feature = "pro")]
                        Some(Tab::Translate) => pro::translation(ui),
                        #[cfg(feature = "pro")]
                        Some(Tab::Ocr) => pro::ocr_panel(ui),
                        _ => view(),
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
    fn six_tools_fit_the_narrowest_panel_as_icons() {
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
