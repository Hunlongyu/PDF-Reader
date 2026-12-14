//! Personal bookmarks are independent of the PDF outline and reading history.
use super::*;
use serde::Serialize;
use std::collections::HashSet;

const KEY: &str = "reader.pro.bookmarks.v1";
const NAME_LIMIT: u32 = 120;
const CORRUPT: &str = "pro.bookmarks.corrupt";
const SAVE_FAILED: &str = "pro.bookmarks.save_failed";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Bookmark {
    page: usize,
    // An empty title follows the UI language instead of saving a translated label.
    title: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Library(Vec<(PathBuf, Vec<Bookmark>)>);

#[derive(Clone, Copy)]
enum Change<'a> {
    Add(&'a str),
    Rename(&'a str),
    Remove,
}

fn valid_title(title: &str) -> bool {
    title.chars().count() <= NAME_LIMIT as usize && !title.chars().any(char::is_control)
}

impl Library {
    fn decode(raw: Option<&str>) -> Result<Self, &'static str> {
        let Some(raw) = raw else {
            return Ok(Self::default());
        };
        let data: Self = serde_json::from_str(raw).map_err(|_| CORRUPT)?;
        // A damaged record blocks writes to protect the remaining bookmarks.
        let mut paths = HashSet::new();
        for (path, marks) in &data.0 {
            #[cfg(windows)]
            let key = path.as_os_str().to_ascii_lowercase();
            #[cfg(not(windows))]
            let key = path;
            if !recent::valid(path) || !paths.insert(key) {
                return Err(CORRUPT);
            }
            let mut prior = 0;
            for mark in marks {
                if mark.page <= prior || !valid_title(&mark.title) {
                    return Err(CORRUPT);
                }
                prior = mark.page;
            }
        }
        Ok(data)
    }

    fn load() -> Result<Self, &'static str> {
        Self::decode(Storage::get_item(KEY).as_deref())
    }

    fn index(&self, path: &Path) -> Option<usize> {
        self.0.iter().position(|(p, _)| recent::same_path(p, path))
    }

    fn marks(&self, path: &Path) -> &[Bookmark] {
        self.index(path).map_or(&[], |i| &self.0[i].1)
    }

    fn change(
        &mut self,
        path: &Path,
        page: usize,
        count: usize,
        change: Change<'_>,
    ) -> Result<(), &'static str> {
        if page == 0 || !recent::valid(path) {
            return Err(SAVE_FAILED);
        }
        let doc = self.index(path);
        let slot = doc.map_or(Err(0), |i| {
            self.0[i].1.binary_search_by_key(&page, |m| m.page)
        });
        let name = |value: &str| {
            let value = value.trim();
            valid_title(value)
                .then(|| value.to_owned())
                .ok_or(SAVE_FAILED)
        };
        match (change, doc, slot) {
            (Change::Add(value), doc, Err(i)) if page <= count => {
                let mark = Bookmark {
                    page,
                    title: name(value)?,
                };
                if let Some(doc) = doc {
                    self.0[doc].1.insert(i, mark);
                } else {
                    self.0.push((path.to_owned(), vec![mark]));
                }
            }
            (Change::Rename(value), Some(doc), Ok(i)) => {
                self.0[doc].1[i].title = name(value)?;
            }
            (Change::Remove, Some(doc), Ok(i)) => {
                self.0[doc].1.remove(i);
                if self.0[doc].1.is_empty() {
                    self.0.remove(doc);
                }
            }
            _ => return Err(SAVE_FAILED),
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Editing {
    Rename(usize),
    Remove(usize),
}

#[derive(Clone, Copy)]
struct Panel {
    ui: Ui,
    path: Stored<PathBuf>,
    marks: Signal<Vec<Bookmark>>,
    editing: Signal<Option<Editing>>,
    list: ElementRef,
}

impl Panel {
    fn commit(self, page: usize, change: Change<'_>) -> Result<(), &'static str> {
        let path = self.path.get();
        let active = self
            .ui
            .tabs
            .with_untracked(|(paths, i)| paths.get(*i).and_then(Option::as_ref) == Some(&path));
        let (current, count) = self.ui.state.with_untracked(|s| (s.page, s.count));
        if !active
            || count == 0
            || (matches!(change, Change::Add(_)) && page != current)
            || !storage_mode::can_save()
        {
            return Err(SAVE_FAILED);
        }
        let mut library = Library::load()?;
        if !self
            .marks
            .with_untracked(|marks| marks.as_slice() == library.marks(&path))
        {
            return Err(SAVE_FAILED);
        }
        library.change(&path, page, count, change)?;
        let data = serde_json::to_string(&library).map_err(|_| SAVE_FAILED)?;
        Storage::set_item(KEY, data).map_err(|_| SAVE_FAILED)?;
        // The UI must only reflect a change once storage accepts it.
        let marks = library.marks(&path);
        self.editing.set(None);
        self.marks.set(marks.to_vec());
        if matches!(change, Change::Add(_)) {
            let index = marks.partition_point(|m| m.page < page);
            self.list
                .scroll_to_index(index as u32, Percentage(0.5), px(0.), false);
        }
        Ok(())
    }

    fn apply(self, page: usize, change: Change<'_>) {
        if let Err(key) = self.commit(page, change) {
            show_error(t!("pro.bookmarks.title"), t!(key));
        }
    }

    fn composer(self, page: usize, added: bool) -> View {
        if added {
            return row()
                .gap(px(6.))
                .child(icon(Icon::Check, 16., ACCENT))
                .child(
                    text(move || t!("pro.bookmarks.added", page = page))
                        .text_size(px(BODY))
                        .text_color(ACCENT),
                );
        }
        let title = signal(String::new());
        row()
            .gap(px(6.))
            .child(
                title_field(title, page).on_submit(move |s: &str| self.apply(page, Change::Add(s))),
            )
            .child(
                popup::command("pro.bookmarks.add", ACCENT, move || {
                    self.apply(page, Change::Add(&title.get_untracked()));
                })
                .px(px(10.))
                .bg(TINT)
                .hover(|s| s.bg(PRESSED)),
            )
    }

    fn item(self, mark: Bookmark) -> View {
        let page = mark.page;
        let cancel = || {
            action(
                || t!("pro.bookmarks.cancel"),
                move || self.editing.set(None),
            )
            .size(px(28.))
            .child(icon(Icon::Close, 15., SUBTLE))
        };
        match self.editing.get() {
            Some(Editing::Rename(p)) if p == page => {
                let title = signal(mark.title);
                return row()
                    .gap(px(3.))
                    .child(
                        title_field(title, page)
                            .auto_focus(true)
                            .on_submit(move |s: &str| self.apply(page, Change::Rename(s))),
                    )
                    .child(
                        action(
                            || t!("pro.bookmarks.save"),
                            move || {
                                self.apply(page, Change::Rename(&title.get_untracked()));
                            },
                        )
                        .size(px(28.))
                        .child(icon(Icon::Check, 16., ACCENT)),
                    )
                    .child(cancel());
            }
            Some(Editing::Remove(p)) if p == page => {
                return row()
                    .child(
                        text(move || t!("pro.bookmarks.confirm", page = page))
                            .text_size(px(CONTROL))
                            .text_color(INK)
                            .flex_1()
                            .min_w(px(0.)),
                    )
                    .child(
                        action(
                            || t!("pro.bookmarks.remove"),
                            move || self.apply(page, Change::Remove),
                        )
                        .size(px(28.))
                        .child(icon(
                            Icon::Check,
                            16.,
                            AdaptiveColor::rgb(0xb13e29, 0xffb3a7),
                        )),
                    )
                    .child(cancel());
            }
            _ => {}
        }
        let active = move || self.ui.state.with(|s| s.page == page);
        let missing = move || self.ui.state.with(|s| page > s.count);
        let tint = move || if active() { ACCENT } else { SUBTLE };
        let mut label = view().flex_1().min_w(px(0.)).gap(px(2.));
        let name = mark.title.clone();
        let named = !name.is_empty();
        if named {
            label = label.child(
                text(mark.title.clone())
                    .truncate()
                    .text_size(px(BODY))
                    .text_color(INK)
                    .tooltip(tabs::tab_hint(mark.title)),
            );
        }
        label = label.child(
            text(move || {
                if missing() {
                    t!("pro.bookmarks.missing", page = page)
                } else {
                    t!("find.page", page = page)
                }
            })
            .text_size(px(if named { CONTROL } else { BODY }))
            .text_color(tint)
            .truncate(),
        );
        row()
            .h_full()
            .rounded(px(6.))
            .bg(move || if active() { TINT } else { CLEAR })
            .hover(|s| s.bg(HOVER))
            .child(
                row()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .pl(px(7.))
                    .gap(px(7.))
                    .role(AccessibilityRole::Button)
                    .label(move || {
                        let number = t!("find.page", page = page);
                        if named {
                            format!("{name} · {number}")
                        } else {
                            number
                        }
                    })
                    .cursor_pointer()
                    .disabled(missing)
                    .focus_visible(|s| s.inset_ring(px(2.)).inset_ring_color(ACCENT))
                    .on_press(move || {
                        if !missing() {
                            self.editing.set(None);
                            self.ui.viewport.command("page", json!(page));
                        }
                    })
                    .child(icon(Icon::Bookmark, 15., tint))
                    .child(label),
            )
            .child(
                action(
                    || t!("pro.bookmarks.rename"),
                    move || self.editing.set(Some(Editing::Rename(page))),
                )
                .size(px(28.))
                .child(icon(Icon::Edit, 15., SUBTLE)),
            )
            .child(
                action(
                    || t!("pro.bookmarks.remove"),
                    move || self.editing.set(Some(Editing::Remove(page))),
                )
                .size(px(28.))
                .child(icon(Icon::Trash, 15., SUBTLE)),
            )
    }

    fn content(self) -> View {
        // Editing a different bookmark must not clear the pending name.
        let current = computed(move || {
            let page = self.ui.state.with(|s| s.page);
            let added = self
                .marks
                .with(|marks| marks.binary_search_by_key(&page, |m| m.page).is_ok());
            (page, added)
        });
        let rows = list(
            move || self.marks.with(Vec::len),
            move |at| {
                view()
                    .h(px(48.))
                    .justify_center()
                    .pl(px(7.))
                    .pr(px(12.))
                    .child(dynamic(move || {
                        let mark = self.marks.with(|items| items.get(at.index()).cloned());
                        mark.map_or_else(view, |mark| self.item(mark))
                    }))
            },
        )
        .key_at(move |i| self.marks.with(|items| items.get(i).map(|m| m.page)))
        .element_ref(&self.list)
        .estimated_item_size(px(48.))
        .empty(message("pro.bookmarks.empty"))
        .flex_1()
        .min_h(px(0.));
        view()
            .flex_1()
            .min_h(px(0.))
            .child(
                view()
                    .h(px(52.))
                    .flex_none()
                    .justify_center()
                    .px(px(11.))
                    .border_b_1()
                    .border_color(popup::RULE)
                    .child(dynamic(move || {
                        let (page, added) = current.get();
                        self.composer(page, added)
                    })),
            )
            .child(rows)
    }
}

fn title_field(title: Signal<String>, page: usize) -> Input {
    field()
        .flex_1()
        .min_w(px(0.))
        .label(|| t!("pro.bookmarks.name"))
        .placeholder(move || t!("find.page", page = page))
        .max_length(NAME_LIMIT)
        .value(title)
        .on_change(move |s: &str| title.set(s.to_owned()))
}

fn message(key: &'static str) -> View {
    view()
        .px(px(14.))
        .pt(px(36.))
        .items_center()
        .gap(px(9.))
        .child(icon(Icon::Bookmark, 23., SUBTLE))
        .child(
            text(move || t!(key))
                .text_size(px(BODY))
                .text_center()
                .text_color(SUBTLE),
        )
}

pub(super) fn panel(ui: Ui) -> View {
    let path = computed(move || ui.tabs.with(|(paths, i)| paths.get(*i).cloned().flatten()));
    view().flex_1().min_h(px(0.)).child(dynamic(move || {
        let Some(path) = path.get() else {
            return view();
        };
        let library = match Library::load() {
            Ok(library) => library,
            Err(key) => return message(key),
        };
        Panel {
            ui,
            marks: signal(library.marks(&path).to_vec()),
            path: stored(path),
            editing: signal(None),
            list: element_ref(),
        }
        .content()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> PathBuf {
        Path::new(if cfg!(windows) { "C:/" } else { "/" }).join(name)
    }

    #[test]
    fn sorted_bookmarks_survive_reopen_and_follow_the_full_path() {
        let a = file("甲/guide.pdf");
        let b = file("乙/guide.pdf");
        let mut data = Library::decode(None).unwrap();
        data.change(&a, 12, 15, Change::Add("  示例  ")).unwrap();
        data.change(&a, 1, 15, Change::Add("")).unwrap();
        data.change(&b, 12, 15, Change::Add("other")).unwrap();
        assert!(data.change(&a, 12, 15, Change::Add("duplicate")).is_err());
        let json = serde_json::to_string(&data).unwrap();
        let mut data = Library::decode(Some(&json)).unwrap();
        assert_eq!(data.marks(&a)[0].page, 1);
        assert_eq!(data.marks(&a)[0].title, "");
        assert_eq!(data.marks(&a)[1].title, "示例");
        assert_eq!(
            data.marks(&file("甲/GUIDE.pdf")).len(),
            if cfg!(windows) { 2 } else { 0 }
        );
        data.change(&a, 12, 15, Change::Rename("修订")).unwrap();
        assert_eq!(data.marks(&a)[1].title, "修订");
        assert_eq!(data.marks(&b)[0].title, "other");
        data.change(&b, 12, 15, Change::Remove).unwrap();
        assert_eq!(data.index(&b), None);
        assert_eq!(data.marks(&a).len(), 2);
    }

    #[test]
    fn shortened_documents_retain_old_bookmarks_until_explicit_removal() {
        let path = file("manual.pdf");
        let mut data = Library::default();
        data.change(&path, 80, 80, Change::Add("")).unwrap();
        for page in [0, 11, usize::MAX] {
            assert!(data.change(&path, page, 10, Change::Add("")).is_err());
        }
        data.change(&path, 10, 10, Change::Add("")).unwrap();
        assert_eq!(data.marks(&path)[1].page, 80);
        data.change(&path, 80, 10, Change::Remove).unwrap();
        assert_eq!(data.marks(&path)[0].page, 10);
    }

    #[test]
    fn damaged_records_and_invalid_names_are_never_silently_rewritten() {
        let path = file("notes.pdf");
        let mark = json!({"page": 2, "title": "old"});
        for raw in [
            "{".to_owned(),
            json!([["relative.pdf", [mark]]]).to_string(),
            json!([[path, [mark]], [path, [mark]]]).to_string(),
            json!([[path, [mark, mark]]]).to_string(),
            json!([[path, [{"page": 0, "title": ""}]]]).to_string(),
        ] {
            assert_eq!(Library::decode(Some(&raw)).err(), Some(CORRUPT));
        }
        let mut data = Library::default();
        let title = "📖".repeat(NAME_LIMIT as usize);
        data.change(&path, 2, 3, Change::Add(&title)).unwrap();
        for bad in [format!("{title}字"), "a\0b".into()] {
            assert!(data.change(&path, 2, 3, Change::Rename(&bad)).is_err());
        }
        assert_eq!(data.marks(&path)[0].title, title);
    }
}
