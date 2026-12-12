//! The search field stays mounted while the lists change underneath it.
use super::{recent::same_path, *};

const ROW: f32 = 48.;
const HEADER: f32 = 34.;
const EMPTY: f32 = 42.;

#[derive(Clone, Debug, PartialEq)]
enum Entry {
    Home(usize),
    Document(usize, PathBuf),
    Recent(PathBuf),
}

impl Entry {
    fn is_current(&self, active: usize) -> bool {
        matches!(self, Self::Home(i) | Self::Document(i, _) if *i == active)
    }

    // Resolve against the current list even if a close just renumbered it.
    fn tab_index(&self, tabs: &[Option<PathBuf>]) -> Option<usize> {
        match self {
            Self::Home(_) => tabs.iter().position(Option::is_none),
            Self::Document(_, path) => tabs
                .iter()
                .position(|p| p.as_ref().is_some_and(|p| same_path(p, path))),
            Self::Recent(_) => None,
        }
    }

    fn dismiss(&self, ui: Ui) {
        match self {
            Self::Home(_) => ui.send("closeHome"),
            Self::Document(_, path) => ui.viewport.command("closePath", json!(path)),
            Self::Recent(path) => ui.update_recent(|files| files.remove(path)),
        }
    }
}

#[derive(Default, PartialEq)]
struct Results {
    items: Vec<Entry>,
    open: usize,
    searching: bool,
}

impl Results {
    fn filter(tabs: &[Option<PathBuf>], recent: &[PathBuf], query: &str, home_title: &str) -> Self {
        let query = query.trim().to_lowercase();
        let matches =
            |p: &Path| query.is_empty() || p.to_string_lossy().to_lowercase().contains(&query);
        let mut items: Vec<_> = tabs
            .iter()
            .enumerate()
            .filter_map(|(i, path)| match path {
                Some(p) if matches(p) => Some(Entry::Document(i, p.clone())),
                None if home_title.to_lowercase().contains(&query) => Some(Entry::Home(i)),
                _ => None,
            })
            .collect();
        let open = items.len();
        items.extend(
            recent
                .iter()
                .filter(|p| matches(p) && !tabs.iter().flatten().any(|t| same_path(t, p)))
                .cloned()
                .map(Entry::Recent),
        );
        Self {
            items,
            open,
            searching: !query.is_empty(),
        }
    }

    fn show_recent(&self) -> bool {
        !self.searching || self.items.len() > self.open
    }

    fn height(&self) -> f32 {
        let mut h = self.items.len() as f32 * ROW;
        if self.open > 0 {
            h += HEADER;
        }
        if self.show_recent() {
            h += HEADER;
        }
        if self.open == self.items.len() && (self.show_recent() || self.open == 0) {
            h += EMPTY;
        }
        h
    }

    fn row_y(&self, i: usize) -> f32 {
        let extra = self.open > 0 && i >= self.open;
        i as f32 * ROW + if extra { 2. * HEADER } else { HEADER }
    }
}

fn choose(ui: Ui, entry: &Entry) {
    ui.tab_menu.set(false);
    if let Entry::Recent(path) = entry {
        ui.open(path);
    } else if let Some(index) = ui.tabs.with(|(tabs, _)| entry.tab_index(tabs)) {
        ui.viewport.command("tab", json!(index));
    }
}

fn section(label: String) -> View {
    row()
        .h(px(HEADER))
        .flex_none()
        .pl(px(10.))
        .pr(px(4.))
        .justify_between()
        .child(text(label).text_size(px(CONTROL)).text_color(SUBTLE))
}

fn empty_row(msg: String) -> View {
    row()
        .h(px(EMPTY))
        .justify_center()
        .child(text(msg).text_size(px(CONTROL)).text_color(SUBTLE))
}

fn folder_label(path: &Path) -> String {
    let folder = path.parent().unwrap_or(path).to_string_lossy();
    // Keep the drive and the last complete folders. The tooltip has the full path.
    if folder.chars().count() <= 32 {
        return folder.into_owned();
    }
    let root = folder
        .get(..3)
        .filter(|s| s.as_bytes()[1] == b':')
        .unwrap_or("");
    let separator = if folder.contains('\\') { '\\' } else { '/' };
    let mut tail = &*folder;
    while tail.chars().take(29).count() > 28 {
        let Some((_, rest)) = tail.split_once(['\\', '/']) else {
            break;
        };
        tail = rest;
    }
    format!("{root}…{separator}{tail}")
}

fn entry_row(ui: Ui, entry: Entry, current: bool, focused: impl Fn() -> bool + 'static) -> View {
    let (name, folder, full) = match &entry {
        Entry::Home(_) => (t!("tabs.home"), TITLE.to_owned(), t!("tabs.home")),
        Entry::Document(_, path) | Entry::Recent(path) => (
            file_label(path),
            folder_label(path),
            path.to_string_lossy().into_owned(),
        ),
    };
    let (hint, label) = match entry {
        Entry::Home(_) | Entry::Document(..) => ("tabs.close", "tabs.close_named"),
        Entry::Recent(_) => ("recent.remove", "recent.remove_file"),
    };
    let target = entry.clone();
    let dismiss = action(move || t!(hint), move || target.dismiss(ui))
        .label(t!(label, name = name))
        .size(px(26.))
        .hover(|s| s.bg(PRESSED))
        .child(icon(Icon::Close, 16., INK));
    let glyph = match entry {
        _ if current => icon(Icon::Check, 18., ACCENT).into_element(),
        Entry::Home(_) => logo().size(px(18.)).into_element(),
        Entry::Document(..) => icon(Icon::Document, 18., SUBTLE).into_element(),
        Entry::Recent(_) => icon(Icon::History, 18., SUBTLE).into_element(),
    };
    let label = row()
        .h_full()
        .min_w(px(0.))
        .flex_1()
        .pl(px(9.))
        .pr(px(8.))
        .gap(px(10.))
        .role(AccessibilityRole::Menuitem)
        .accessibility_state(AccessibilityState {
            selected: current,
            ..Default::default()
        })
        .label(full.clone())
        .tooltip(tabs::tab_hint(full))
        .rounded(px(9.))
        .focus_visible(|s| s.inset_ring(px(2.)).inset_ring_color(ACCENT))
        .cursor_pointer()
        .on_press(move || choose(ui, &entry))
        .child(
            row()
                .size(px(32.))
                .flex_none()
                .justify_center()
                .rounded(px(9.))
                .bg(if current { BAR } else { CAPSULE })
                .child(glyph),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.))
                .gap(px(2.))
                .child(
                    caption(name)
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(INK),
                )
                .child(caption(folder).truncate().text_color(SUBTLE)),
        );
    row()
        .h(px(ROW))
        .flex_none()
        .pr(px(6.))
        .rounded(px(10.))
        .bg(move || {
            if current {
                TINT
            } else if focused() {
                HOVER
            } else {
                CLEAR
            }
        })
        .hover(|s| s.bg(HOVER))
        .child(label)
        .child(dismiss)
}

pub(super) fn clear_recent(ui: Ui) -> View {
    let confirm = signal(false);
    row()
        .h(px(26.))
        .px(px(8.))
        .rounded_full()
        .cursor_pointer()
        .hover(|s| s.bg(HOVER))
        .role(AccessibilityRole::Button)
        .label(|| t!("recent.clear_label"))
        .tooltip(hint(|| t!("recent.clear_hint")))
        .on_mouse_leave(move |_: &MouseEvent| confirm.set(false))
        .on_press(move || {
            if confirm.get() {
                confirm.set(false);
                ui.update_recent(|files| {
                    *files = RecentFiles::default();
                    true
                });
            } else {
                confirm.set(true);
            }
        })
        .child(
            text(move || {
                if confirm.get() {
                    t!("recent.confirm_clear")
                } else {
                    t!("recent.clear")
                }
            })
            .text_size(px(CONTROL))
            .text_color(ACCENT),
        )
}

fn listing(ui: Ui, results: &Results, cursor: Signal<Option<usize>>) -> View {
    let active = ui.tabs.with(|(_, active)| *active);
    let mut list = view().pr(px(2.));
    if results.open > 0 {
        list = list.child(section(t!("tabs.open", count = results.open)));
    }
    let item = |(i, entry): (usize, &Entry)| {
        entry_row(ui, entry.clone(), entry.is_current(active), move || {
            cursor.get() == Some(i)
        })
    };
    list = list.children(
        results
            .items
            .iter()
            .enumerate()
            .take(results.open)
            .map(item),
    );
    if results.show_recent() {
        let mut header = section(t!("recent.title"));
        if !results.searching && ui.recent.with(|files| !files.paths().is_empty()) {
            header = header.child(clear_recent(ui));
        }
        list = list.child(header).children(
            results
                .items
                .iter()
                .enumerate()
                .skip(results.open)
                .map(item),
        );
        if results.items.len() == results.open {
            list = list.child(empty_row(if !ui.remember_recent.get() {
                t!("recent.disabled")
            } else if results.open > 0 {
                t!("recent.no_others")
            } else {
                t!("recent.empty")
            }));
        }
    } else if results.items.is_empty() {
        list = list.child(empty_row(t!("tabs.no_matches")));
    }
    list
}

pub(super) fn menu(ui: Ui) -> Overlay {
    let query = signal(String::new());
    let cursor = signal(None::<usize>);
    let search_ref = element_ref();
    let scroll_ref = element_ref();
    let results = computed(move || {
        ui.tabs.with(|(paths, _)| {
            ui.recent
                .with(|files| Results::filter(paths, files.paths(), &query.get(), &t!("tabs.home")))
        })
    });
    let available = || (window().height.0 - 130.).clamp(160., 552.);
    for (key, back) in [("up", true), ("down", false)] {
        on_key_with(
            key,
            KeyOptions {
                when: When::Always,
                repeat: true,
                ..Default::default()
            },
            move |_| {
                results.with(|list| {
                    let n = list.items.len();
                    if n == 0 {
                        return;
                    }
                    let i = match cursor.get().filter(|i| *i < n) {
                        Some(i) if back => (i + n - 1) % n,
                        Some(i) => (i + 1) % n,
                        None if back => n - 1,
                        None => 0,
                    };
                    cursor.set(Some(i));
                    let y = list.row_y(i) - (available() - ROW) / 2.;
                    scroll_ref.scroll_to_offset(px(y.max(0.)), false);
                });
            },
        );
    }
    let reset = move |value: &str| {
        cursor.set(None);
        query.set(value.to_owned());
        scroll_ref.scroll_to_offset(px(0.), false);
    };
    let search = row()
        .h(px(44.))
        .px(px(10.))
        .gap(px(9.))
        .child(icon(Icon::Search, 18., SUBTLE))
        .child(
            input()
                .element_ref(&search_ref)
                .flex_1()
                .min_w(px(0.))
                .h(px(34.))
                .text_size(px(CONTROL))
                .text_color(INK)
                .bg(BAR)
                .placeholder(|| t!("tabs.search"))
                .label(|| t!("tabs.search"))
                .auto_focus(true)
                .value(query)
                .submit_behavior(SubmitBehavior::Submit)
                .on_change(reset)
                .on_submit(move |_: &str| {
                    results.with(|list| {
                        if let Some(entry) = list.items.get(cursor.get().unwrap_or(0)) {
                            choose(ui, entry);
                        }
                    })
                }),
        )
        .child(
            when(
                move || query.with(String::is_empty),
                || {
                    text("Ctrl+Shift+A")
                        .text_size(px(CONTROL))
                        .text_color(SUBTLE)
                },
            )
            .otherwise(move || {
                button(
                    Icon::Close,
                    || t!("tabs.clear_search"),
                    move || {
                        reset("");
                        search_ref.focus();
                    },
                )
                .size(px(26.))
            }),
        );
    let area = scroll()
        .element_ref(&scroll_ref)
        .h(move || px(results.with(Results::height).min(available())))
        .child(dynamic(move || {
            results.with(|list| listing(ui, list, cursor))
        }));
    dropdown(&ui.tab_menu_trigger, ui.tab_menu, Align::Start).child(
        floating()
            .w(px(360.))
            .p(px(8.))
            .role(AccessibilityRole::Menu)
            .window_drag(false)
            .on_press(|| {})
            .child(search)
            .child(view().h(px(1.)).bg(LINE).my(px(3.)))
            .child(area),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_preserves_the_actual_tab_and_deduplicates_by_full_path() {
        let tabs = [
            Some(PathBuf::from("A/start.pdf")),
            Some(PathBuf::from("A/手册.pdf")),
        ];
        let recent = [PathBuf::from("a/手册.PDF"), PathBuf::from("B/手册.pdf")];
        let found = Results::filter(&tabs, &recent, "  手册  ", "首页");
        assert_eq!(found.open, 1);
        assert_eq!(found.items.len(), 2);
        assert_eq!(
            found.items[0],
            Entry::Document(1, PathBuf::from("A/手册.pdf"))
        );
        assert_eq!(found.items[1], Entry::Recent(recent[1].clone()));
        assert_eq!(found.row_y(1), 2. * HEADER + ROW);
        assert_eq!(found.height(), 2. * (HEADER + ROW));
        assert_eq!(Results::filter(&tabs, &recent, "b/", "首页").items.len(), 1);
    }

    #[test]
    fn home_is_a_searchable_tab_and_never_filters_out_a_recent_file() {
        let recent = [PathBuf::from("A/guide.pdf"), PathBuf::from("B/首页.pdf")];
        let tabs = [Some(recent[0].clone()), None];
        let found = Results::filter(&tabs, &recent, " 首页 ", "首页");
        assert_eq!(found.open, 1);
        assert_eq!(
            found.items,
            [Entry::Home(1), Entry::Recent(recent[1].clone())]
        );
        assert!(found.items[0].is_current(1));
        assert_eq!(found.items[0].tab_index(&[None]), Some(0));
        assert_eq!(found.items[0].tab_index(&tabs[..1]), None);
        let all = Results::filter(&tabs, &recent, "", "首页");
        assert_eq!(all.open, 2);
        assert_eq!(all.items.len(), 3);
        assert_eq!(Results::filter(&tabs, &recent, "pdf", "首页").open, 1);
    }

    #[test]
    fn home_search_uses_the_displayed_language_and_ignores_case() {
        let recent = [PathBuf::from("C:/首页.pdf")];
        let tabs = [None];
        let found = Results::filter(&tabs, &recent, " hOmE ", "Home");
        assert_eq!(found.items, [Entry::Home(0)]);
        let found = Results::filter(&tabs, &recent, "首页", "Home");
        assert_eq!(found.items, [Entry::Recent(recent[0].clone())]);
        assert!(
            Results::filter(&tabs, &recent, "home", "首页")
                .items
                .is_empty()
        );
    }

    #[test]
    fn closing_the_last_tab_keeps_history_available() {
        let recent = [PathBuf::from("docs/guide.pdf")];
        let opened = Results::filter(&[Some(recent[0].clone())], &recent, "", "Home");
        assert_eq!(opened.items.len(), 1);
        assert_eq!(opened.open, 1);
        let closed = Results::filter(&[], &recent, "", "Home");
        assert_eq!(closed.items[0], Entry::Recent(recent[0].clone()));
        assert_eq!(closed.height(), HEADER + ROW);
        assert_eq!(
            Results::filter(&[], &[], "", "Home").height(),
            HEADER + EMPTY
        );
        assert_eq!(Results::filter(&[], &recent, "xyz", "Home").height(), EMPTY);
    }

    #[test]
    fn long_folder_names_are_shortened_at_a_directory_boundary() {
        let path = Path::new("E:/development/project/documentation/说明书/manual.pdf");
        assert_eq!(folder_label(path), "E:/…/project/documentation/说明书");
        assert_eq!(folder_label(Path::new("G:/资料/手册.pdf")), "G:/资料");
    }
}
