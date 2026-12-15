//! Retain native editors, scroll containers and rendered answers, independently
//! of the foreground workspace. Only tools actually visited get a layer.
use super::*;

type Revision = [u8; 32];

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
struct Key {
    path: PathBuf,
    revision: Option<Revision>,
    tab: Tab,
}

#[derive(Clone, Copy)]
pub(super) struct Views(Signal<Vec<Key>>);

impl Views {
    pub(super) fn new() -> Self {
        Self(signal(Vec::new()))
    }

    pub(super) fn clear_chats(self, only: Option<Revision>) {
        self.0.update(|keys| {
            keys.retain(|k| k.tab != Tab::Chat || only.is_some() && k.revision != only);
        });
    }
}

pub(in crate::shell) fn ready(ui: Ui) -> bool {
    ui.state.with(|s| s.count > 0 && !s.identifying)
        && !ui.pro.restoring.get()
        && ui.password.with(Option::is_none)
}

fn reconcile(
    keys: &mut Vec<Key>,
    paths: &[Option<PathBuf>],
    current: Option<&PathBuf>,
    tools: &Tools,
    verified: Option<Option<Revision>>,
    visible: Option<Key>,
) {
    keys.retain(|key| {
        if Some(&key.path) == current {
            tools.opened.contains(&key.tab)
                && verified.is_none_or(|revision| revision == key.revision)
        } else {
            // Without a fingerprint the workspace also discards the snapshot.
            key.revision.is_some() && paths.iter().flatten().any(|p| p == &key.path)
        }
    });
    if let Some(key) = visible
        && !keys.contains(&key)
    {
        keys.push(key);
    }
}

pub(super) fn layers(ui: Ui) -> impl IntoElement {
    let views = ui.panel.views.0;
    let document = body_document(ui.tabs);
    let expanded = computed(move || ui.state.with(|s| s.panel_width > 0));
    let verified = computed(move || ready(ui).then(|| ui.state.with(|s| s.fingerprint)));
    let visible = computed(move || {
        let tab = ui.panel.active()?;
        if !matches!(tab, Tab::Chat | Tab::Translate) || !expanded.get() {
            return None;
        }
        Some(Key {
            path: document.get()?,
            revision: verified.get()?,
            tab,
        })
    });
    effect(move || {
        let mut keys = views.get();
        ui.tabs.with(|(paths, i)| {
            ui.panel.tools.with(|tools| {
                reconcile(
                    &mut keys,
                    paths,
                    paths.get(*i).and_then(Option::as_ref),
                    tools,
                    verified.get(),
                    visible.get(),
                );
            });
        });
        views.set(keys);
    });

    each(views, Key::clone, move |item, _| {
        let key = item.get_untracked();
        let tab = key.tab;
        let shown = computed(move || visible.with(|active| active.as_ref() == Some(&key)));
        let layer = element_ref();
        // Keep the last real width when collapsed. Measuring text at zero
        // width would invalidate line wrapping and clamp the scroll offset.
        let width = signal(ui.state.with_untracked(|s| s.panel_width));
        effect(move || {
            if shown.get() {
                width.set(ui.state.with(|s| s.panel_width));
            } else {
                layer.clear_selection();
            }
        });
        let body = match tab {
            Tab::Chat => pro::chat(ui, shown),
            Tab::Translate => pro::translation(ui, shown),
            _ => unreachable!(),
        };
        view()
            .element_ref(&layer)
            .absolute()
            .right(px(0.))
            .top(px(crate::viewport::HEAD))
            .w(move || px((width.get() as f32 - 5.).max(0.)))
            .h(move || px(body_height(ui)))
            .style_when(move || !shown.get(), |style| style.invisible())
            .accessibility_elements_hidden(move || !shown.get())
            .overflow_hidden()
            .on_press(|| {})
            .child(body)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(book: &str, tab: Tab, revision: u8) -> Key {
        Key {
            path: book.into(),
            tab,
            revision: Some([revision; 32]),
        }
    }

    #[test]
    fn hidden_layers_survive_collapse_reorder_and_verification_until_closed_or_replaced() {
        let a = tool("a.pdf", Tab::Chat, 1);
        let b = tool("b.pdf", Tab::Chat, 1);
        let translate = tool("a.pdf", Tab::Translate, 1);
        let paths = [Some(b.path.clone()), Some(a.path.clone())];
        let mut tools = Tools::default();
        tools.activate(Tab::Chat);
        tools.activate(Tab::Translate);
        let mut keys = vec![a.clone(), b.clone()];
        let update = |keys: &mut Vec<Key>, tools: &Tools, verified, visible| {
            reconcile(keys, &paths, Some(&a.path), tools, verified, visible)
        };
        update(&mut keys, &tools, None, None);
        update(&mut keys, &tools, Some(a.revision), Some(translate.clone()));
        update(&mut keys, &tools, Some(a.revision), None);
        update(&mut keys, &tools, Some(a.revision), Some(translate.clone()));
        assert_eq!(keys, [a.clone(), b.clone(), translate.clone()]);
        tools.remove(Tab::Chat);
        update(&mut keys, &tools, Some(a.revision), None);
        assert_eq!(keys, [b.clone(), translate]);
        let new = tool("a.pdf", Tab::Translate, 2);
        update(&mut keys, &tools, Some(new.revision), Some(new.clone()));
        assert_eq!(keys, [b, new.clone()]);
        reconcile(&mut keys, &paths[1..], Some(&a.path), &tools, None, None);
        assert_eq!(keys, [new]);
        reconcile(&mut keys, &[], None, &Tools::default(), None, None);
        assert!(keys.is_empty());
    }

    #[test]
    fn clearing_history_releases_matching_chat_views_only() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let (owner, views) = nsh_core::element::create_root(Views::new);
        let a = tool("a.pdf", Tab::Chat, 1);
        let b = tool("b.pdf", Tab::Chat, 2);
        let translation = tool("a.pdf", Tab::Translate, 1);
        views.0.set(vec![a.clone(), b.clone(), translation.clone()]);
        views.clear_chats(a.revision);
        assert_eq!(views.0.get(), [b, translation.clone()]);
        views.clear_chats(None);
        assert_eq!(views.0.get(), [translation]);
        owner.dispose();
    }
}
