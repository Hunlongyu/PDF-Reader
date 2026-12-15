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

type Fingerprint = [u8; 32];

// Keep the original tuple format so one storage update can bind the current
// PDF and preserve all other, still-unopened, path-only records.
#[derive(Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Owner {
    Legacy(PathBuf),
    Content(Fingerprint),
    // Two paths may already have different marks for exactly the same PDF.
    // Preserve the displaced record, but never bind it to a future replacement.
    Conflict { path: PathBuf, id: Fingerprint },
}

#[derive(Default, Serialize, Deserialize)]
struct Library(Vec<(Owner, Vec<Bookmark>)>);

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
        let mut ids = HashSet::new();
        for (owner, marks) in &data.0 {
            let valid = match owner {
                Owner::Content(id) => ids.insert(id),
                Owner::Legacy(path) | Owner::Conflict { path, .. } => {
                    #[cfg(windows)]
                    let key = path.as_os_str().to_ascii_lowercase();
                    #[cfg(not(windows))]
                    let key = path;
                    recent::valid(path) && paths.insert(key)
                }
            };
            if !valid {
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

    fn save(&self) -> Result<(), &'static str> {
        if !storage_mode::can_save() {
            return Err(SAVE_FAILED);
        }
        let data = serde_json::to_string(self).map_err(|_| SAVE_FAILED)?;
        Storage::set_item(KEY, data).map_err(|_| SAVE_FAILED)
    }

    fn index(&self, id: Fingerprint) -> Option<usize> {
        self.0
            .iter()
            .position(|(owner, _)| matches!(owner, Owner::Content(key) if *key == id))
    }

    fn bind(&mut self, path: &Path, id: Fingerprint) -> bool {
        let occupied = self.index(id).is_some();
        for (owner, _) in &mut self.0 {
            if let Owner::Legacy(previous) = owner
                && recent::same_path(previous, path)
            {
                *owner = if occupied {
                    Owner::Conflict {
                        path: previous.clone(),
                        id,
                    }
                } else {
                    Owner::Content(id)
                };
                return true;
            }
        }
        false
    }

    fn marks(&self, id: Fingerprint) -> &[Bookmark] {
        self.index(id).map_or(&[], |i| &self.0[i].1)
    }

    fn change(
        &mut self,
        id: Fingerprint,
        page: usize,
        count: usize,
        change: Change<'_>,
    ) -> Result<(), &'static str> {
        if page == 0 {
            return Err(SAVE_FAILED);
        }
        let doc = self.index(id);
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
                    self.0.push((Owner::Content(id), vec![mark]));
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

impl Ui {
    // Bind old bookmarks even when the panel is closed. After this open they
    // can follow a rename and no other file at the old path can claim them.
    pub(super) fn bookmarks_identified(self, id: Fingerprint) {
        if crate::perf::isolated() {
            return;
        }
        let path = self
            .tabs
            .with_untracked(|(paths, i)| paths.get(*i).cloned().flatten());
        if let Some(path) = path
            && let Ok(mut library) = Library::load()
            && library.bind(&path, id)
            && let Err(key) = library.save()
        {
            show_error(t!("pro.bookmarks.title"), t!(key));
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Editing {
    Rename { page: usize, focus: bool },
    Remove(usize),
}

// Memory only. A confirmation belongs to a particular mounted row, so the
// document snapshot contains only the two text fields and the list position.
#[derive(Default)]
pub(super) struct Draft {
    path: PathBuf,
    id: Option<Fingerprint>,
    list: Option<ElementRef>,
    adding: Option<Bookmark>,
    renaming: Option<(Bookmark, String)>,
    offset: f32,
}

impl Draft {
    fn restore(&mut self, path: PathBuf, id: Fingerprint, marks: &[Bookmark]) -> Option<Editing> {
        if self.path != path || self.id != Some(id) {
            *self = Self {
                path,
                id: Some(id),
                ..Self::default()
            };
        }
        // A second copy of the PDF shares saved bookmarks, but may have
        // changed or deleted the bookmark while this editor was suspended.
        let mark = |page| {
            marks
                .binary_search_by_key(&page, |m| m.page)
                .ok()
                .map(|i| &marks[i])
        };
        if self.adding.as_ref().is_some_and(|m| mark(m.page).is_some()) {
            self.adding = None;
        }
        let (original, _) = self.renaming.as_ref()?;
        if mark(original.page) != Some(original) {
            self.renaming = None;
            return None;
        }
        Some(Editing::Rename {
            page: original.page,
            focus: false,
        })
    }
}

#[derive(Clone, Copy)]
struct Panel {
    ui: Ui,
    id: Fingerprint,
    marks: Signal<Vec<Bookmark>>,
    editing: Signal<Option<Editing>>,
    list: ElementRef,
}

impl Panel {
    // A queued scroll or input event can arrive after the same PDF (even
    // the same path) has been mounted again. Only its newest list may write.
    fn draft<R>(self, f: impl FnOnce(&mut Draft) -> R) -> Option<R> {
        self.ui.panel.bookmarks.with(|d| {
            if d.list != Some(self.list)
                || d.id != Some(self.id)
                || self.ui.panel.active() != Some(panel::Tab::Bookmarks)
                || !self.ui.tabs.with_untracked(|(paths, i)| {
                    paths.get(*i).and_then(Option::as_ref) == Some(&d.path)
                })
                || !self
                    .ui
                    .state
                    .with_untracked(|s| !s.identifying && s.count > 0 && s.fingerprint == d.id)
            {
                return None;
            }
            Some(f(d))
        })
    }

    fn edit(self, editing: Option<Editing>) -> bool {
        let active = self
            .draft(|d| {
                d.renaming = match editing {
                    Some(Editing::Rename { page, .. }) => self.marks.with_untracked(|marks| {
                        let mark = &marks[marks.binary_search_by_key(&page, |m| m.page).ok()?];
                        Some((mark.clone(), mark.title.clone()))
                    }),
                    _ => None,
                };
            })
            .is_some();
        if active {
            self.editing.set(editing);
        }
        active
    }

    fn commit(self, path: &Path, page: usize, change: Change<'_>) -> Result<(), &'static str> {
        let count = self.ui.state.with_untracked(|s| s.count);
        let mut library = Library::load()?;
        library.bind(path, self.id);
        if !self
            .marks
            .with_untracked(|marks| marks.as_slice() == library.marks(self.id))
        {
            return Err(SAVE_FAILED);
        }
        library.change(self.id, page, count, change)?;
        library.save()?;
        // The UI must only reflect a change once storage accepts it.
        let marks = library.marks(self.id);
        self.edit(None);
        self.marks.set(marks.to_vec());
        if matches!(change, Change::Add(_)) {
            self.draft(|d| {
                if d.adding.as_ref().is_some_and(|m| m.page == page) {
                    d.adding = None;
                }
            });
            let index = marks.partition_point(|m| m.page < page);
            self.list
                .scroll_to_index(index as u32, Percentage(0.5), px(0.), false);
        }
        Ok(())
    }

    fn apply(self, page: usize, change: Change<'_>) {
        let Some(path) = self.draft(|d| d.path.clone()) else {
            return;
        };
        let current = match change {
            Change::Add(_) => self.ui.state.with_untracked(|s| s.page == page),
            Change::Rename(_) => {
                matches!(self.editing.get_untracked(), Some(Editing::Rename { page: p, .. }) if p == page)
            }
            Change::Remove => self.editing.get_untracked() == Some(Editing::Remove(page)),
        };
        if current && let Err(key) = self.commit(&path, page, change) {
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
        let title = signal(
            self.draft(|d| {
                d.adding
                    .as_ref()
                    .filter(|m| m.page == page)
                    .map(|m| m.title.clone())
            })
            .flatten()
            .unwrap_or_default(),
        );
        row()
            .gap(px(6.))
            .child(
                title_field(title, page, move |value| {
                    if self.ui.state.with_untracked(|s| s.page == page) {
                        self.draft(|d| {
                            d.adding = (!value.is_empty()).then(|| Bookmark {
                                page,
                                title: value.to_owned(),
                            })
                        });
                    }
                })
                .on_submit(move |s: &str| self.apply(page, Change::Add(s))),
            )
            .child(
                popup::command("pro.bookmarks.add", ACCENT, move || {
                    if let Some(name) = title.try_get() {
                        self.apply(page, Change::Add(&name));
                    }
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
                move || {
                    self.edit(None);
                },
            )
            .size(px(28.))
            .child(icon(Icon::Close, 15., SUBTLE))
        };
        match self.editing.get() {
            Some(Editing::Rename { page: p, focus }) if p == page => {
                let title = signal(
                    self.draft(|d| d.renaming.as_ref().map(|(_, title)| title.clone()))
                        .flatten()
                        .unwrap_or(mark.title),
                );
                return row()
                    .gap(px(3.))
                    .child(
                        title_field(title, page, move |value| {
                            self.draft(|d| {
                                if let Some((original, name)) = &mut d.renaming
                                    && original.page == page
                                {
                                    value.clone_into(name);
                                }
                            });
                        })
                        .auto_focus(focus)
                        .on_submit(move |s: &str| self.apply(page, Change::Rename(s))),
                    )
                    .child(
                        action(
                            || t!("pro.bookmarks.save"),
                            move || {
                                if let Some(name) = title.try_get() {
                                    self.apply(page, Change::Rename(&name));
                                }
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
                        if !missing() && self.edit(None) {
                            self.ui.viewport.command("page", json!(page));
                        }
                    })
                    .child(icon(Icon::Bookmark, 15., tint))
                    .child(label),
            )
            .child(
                action(
                    || t!("pro.bookmarks.rename"),
                    move || {
                        self.edit(Some(Editing::Rename { page, focus: true }));
                    },
                )
                .size(px(28.))
                .child(icon(Icon::Edit, 15., SUBTLE)),
            )
            .child(
                action(
                    || t!("pro.bookmarks.remove"),
                    move || {
                        self.edit(Some(Editing::Remove(page)));
                    },
                )
                .size(px(28.))
                .child(icon(Icon::Trash, 15., SUBTLE)),
            )
    }

    fn content(self, offset: f32) -> View {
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
        .content_offset(point(px(0.), px(offset)))
        .on_scroll(move |event: &ScrollEvent| {
            self.draft(|d| d.offset = event.offset.y.0.max(0.));
        })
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

fn title_field(title: Signal<String>, page: usize, remember: impl Fn(&str) + 'static) -> Input {
    field()
        .flex_1()
        .min_w(px(0.))
        .label(|| t!("pro.bookmarks.name"))
        .placeholder(move || t!("find.page", page = page))
        .max_length(NAME_LIMIT)
        .value(title)
        .on_change(move |s: &str| {
            if title.try_set(s.to_owned()) {
                remember(s);
            }
        })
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
    let identity = computed(move || {
        ui.state
            .with(|s| (s.fingerprint, s.identifying || s.count == 0))
    });
    view().flex_1().min_h(px(0.)).child(dynamic(move || {
        let Some(path) = path.get() else {
            return view();
        };
        let (id, pending) = identity.get();
        if pending {
            return message("reader.loading");
        }
        let Some(id) = id else {
            return message("pro.identity.failed");
        };
        let mut library = match Library::load() {
            Ok(library) => library,
            Err(key) => return message(key),
        };
        // A read-only profile can still show the user's existing bookmarks.
        library.bind(&path, id);
        let list = element_ref();
        let (editing, offset) = ui.panel.bookmarks.with(|d| {
            let editing = d.restore(path, id, library.marks(id));
            d.list = Some(list);
            (editing, d.offset)
        });
        Panel {
            ui,
            marks: signal(library.marks(id).to_vec()),
            id,
            editing: signal(editing),
            list,
        }
        .content(offset)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> PathBuf {
        Path::new(if cfg!(windows) { "C:/" } else { "/" }).join(name)
    }

    #[test]
    fn drafts_restore_only_for_the_same_tab_and_verified_bytes() {
        let mark = Bookmark {
            page: 3,
            title: "old".into(),
        };
        let marks = std::slice::from_ref(&mark);
        let path = file("one.pdf");
        let id = [1; 32];
        for (other, key) in [(file("copy.pdf"), id), (path.clone(), [2; 32])] {
            let mut draft = Draft {
                path: path.clone(),
                id: Some(id),
                adding: Some(Bookmark {
                    page: 7,
                    title: "new".into(),
                }),
                renaming: Some((mark.clone(), "edited".into())),
                offset: 73.5,
                ..Default::default()
            };
            assert!(matches!(
                draft.restore(path.clone(), id, marks),
                Some(Editing::Rename {
                    page: 3,
                    focus: false
                })
            ));
            assert_eq!(draft.adding.as_ref().unwrap().title, "new");
            assert_eq!(draft.renaming.as_ref().unwrap().1, "edited");
            assert_eq!(draft.offset, 73.5);
            assert!(draft.restore(other, key, marks).is_none());
            assert!(draft.adding.is_none() && draft.renaming.is_none());
            assert_eq!(draft.offset, 0.);
        }
    }

    #[test]
    fn stale_rename_and_add_are_discarded_when_another_copy_changes_marks() {
        let original = Bookmark {
            page: 2,
            title: "first".into(),
        };
        let replacement = Bookmark {
            page: 2,
            title: "updated".into(),
        };
        let added = Bookmark {
            page: 4,
            title: "other".into(),
        };
        let mut draft = Draft {
            path: file("one.pdf"),
            id: Some([1; 32]),
            adding: Some(Bookmark {
                page: 4,
                title: "draft".into(),
            }),
            renaming: Some((original.clone(), "editing".into())),
            ..Default::default()
        };
        assert!(
            draft
                .restore(file("one.pdf"), [1; 32], &[replacement, added])
                .is_none()
        );
        assert!(draft.adding.is_none() && draft.renaming.is_none());
        draft.renaming = Some((original, "editing".into()));
        assert!(draft.restore(file("one.pdf"), [1; 32], &[]).is_none());
        assert!(draft.renaming.is_none());
    }

    #[test]
    fn sorted_bookmarks_follow_content_across_moves_and_ignore_path_replacements() {
        let a = [1; 32];
        let b = [2; 32];
        let mut data = Library::decode(None).unwrap();
        data.change(a, 12, 15, Change::Add("  示例  ")).unwrap();
        data.change(a, 1, 15, Change::Add("")).unwrap();
        data.change(b, 12, 15, Change::Add("other")).unwrap();
        assert!(data.change(a, 12, 15, Change::Add("duplicate")).is_err());
        let json = serde_json::to_string(&data).unwrap();
        let mut data = Library::decode(Some(&json)).unwrap();
        assert!(!data.bind(&file("甲/renamed.pdf"), a));
        assert!(!data.bind(&file("甲/renamed.pdf"), b));
        assert_eq!(data.marks(a)[0].page, 1);
        assert_eq!(data.marks(a)[0].title, "");
        assert_eq!(data.marks(a)[1].title, "示例");
        data.change(a, 12, 15, Change::Rename("修订")).unwrap();
        assert_eq!(data.marks(a)[1].title, "修订");
        assert_eq!(data.marks(b)[0].title, "other");
        data.change(b, 12, 15, Change::Remove).unwrap();
        assert_eq!(data.index(b), None);
        assert_eq!(data.marks(a).len(), 2);
    }

    #[test]
    fn legacy_records_bind_once_and_conflicts_cannot_override_or_resurface() {
        let first = file("甲/guide.pdf");
        let second = file("乙/guide.pdf");
        let raw = json!([
            [first, [{"page": 1, "title": "A"}]],
            [second, [{"page": 1, "title": "B"}]],
        ])
        .to_string();
        let id = [3; 32];
        let mut data = Library::decode(Some(&raw)).unwrap();
        assert_eq!(data.bind(&file("甲/GUIDE.pdf"), id), cfg!(windows));
        assert_eq!(data.bind(&first, id), !cfg!(windows));
        assert_eq!(data.marks(id)[0].title, "A");
        let mut data = Library::decode(Some(&serde_json::to_string(&data).unwrap())).unwrap();
        assert!(!data.bind(&first, [4; 32]));
        assert!(data.marks([4; 32]).is_empty());
        assert!(data.bind(&second, id));
        let mut data = Library::decode(Some(&serde_json::to_string(&data).unwrap())).unwrap();
        assert_eq!(data.marks(id)[0].title, "A");
        assert_eq!(data.0[1].1[0].title, "B");
        data.change(id, 1, 1, Change::Remove).unwrap();
        assert!(!data.bind(&second, [5; 32]));
        assert!(data.marks(id).is_empty());
        assert!(data.marks([5; 32]).is_empty());
    }

    #[test]
    fn shortened_documents_retain_old_bookmarks_until_explicit_removal() {
        let id = [1; 32];
        let mut data = Library::default();
        data.change(id, 80, 80, Change::Add("")).unwrap();
        for page in [0, 11, usize::MAX] {
            assert!(data.change(id, page, 10, Change::Add("")).is_err());
        }
        data.change(id, 10, 10, Change::Add("")).unwrap();
        assert_eq!(data.marks(id)[1].page, 80);
        data.change(id, 80, 10, Change::Remove).unwrap();
        assert_eq!(data.marks(id)[0].page, 10);
    }

    #[test]
    fn damaged_records_and_invalid_names_are_never_silently_rewritten() {
        let path = file("notes.pdf");
        let id = [8u8; 32];
        let mark = json!({"page": 2, "title": "old"});
        for raw in [
            "{".to_owned(),
            json!([["relative.pdf", [mark]]]).to_string(),
            json!([[path, [mark]], [path, [mark]]]).to_string(),
            json!([[path, [mark, mark]]]).to_string(),
            json!([[path, [{"page": 0, "title": ""}]]]).to_string(),
            json!([[id, [mark]], [id, [mark]]]).to_string(),
            json!([[[1, 2], [mark]]]).to_string(),
        ] {
            assert_eq!(Library::decode(Some(&raw)).err(), Some(CORRUPT));
        }
        let mut data = Library::default();
        let title = "📖".repeat(NAME_LIMIT as usize);
        data.change(id, 2, 3, Change::Add(&title)).unwrap();
        for bad in [format!("{title}字"), "a\0b".into()] {
            assert!(data.change(id, 2, 3, Change::Rename(&bad)).is_err());
        }
        assert_eq!(data.marks(id)[0].title, title);
    }
}
