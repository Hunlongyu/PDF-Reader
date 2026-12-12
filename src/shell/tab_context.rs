//! Actions refer to the tab under the pointer, never the active tab by default.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Item {
    Copy,
    Reveal,
    Close,
    Others,
    Right,
}

const ITEMS: [Item; 5] = [
    Item::Copy,
    Item::Reveal,
    Item::Close,
    Item::Others,
    Item::Right,
];

impl Item {
    fn label(self) -> String {
        t!(match self {
            Self::Copy => "tabs.copy_path",
            Self::Reveal => "tabs.reveal",
            Self::Close => "tabs.close",
            Self::Others => "tabs.close_others",
            Self::Right => "tabs.close_right",
        })
    }

    fn available(self, tabs: &[Option<PathBuf>], i: usize) -> bool {
        let Some(slot) = tabs.get(i) else {
            return false;
        };
        match self {
            Self::Copy | Self::Reveal => slot.is_some(),
            Self::Close => true,
            Self::Others => tabs.len() > 1,
            Self::Right => i + 1 < tabs.len(),
        }
    }

    fn enabled(self, ui: Ui) -> bool {
        ui.tab_context
            .get()
            .is_some_and(|(i, _)| ui.tabs.with(|(tabs, _)| self.available(tabs, i)))
    }

    fn choose(self, ui: Ui, owner: Owner) {
        let Some((i, _)) = ui.tab_context.get_untracked() else {
            return;
        };
        let Some(path) = ui
            .tabs
            .with_untracked(|(tabs, _)| self.available(tabs, i).then(|| tabs[i].clone()))
        else {
            return;
        };
        ui.tab_context.set(None);
        match self {
            Self::Close if path.is_none() => ui.send("closeHome"),
            Self::Close => ui.viewport.command("closePath", json!(path)),
            Self::Others => ui.viewport.command("closeOthers", json!(path)),
            Self::Right => ui.viewport.command("closeRight", json!(path)),
            Self::Copy | Self::Reveal => {
                if let Some(path) = path {
                    // The short-lived overlay closes before Explorer or the
                    // clipboard replies. Bind the request to its window.
                    owner.run(|| {
                        spawn(async move {
                            let failure = if self == Self::Copy {
                                let result = set_clipboard_text(path.to_string_lossy()).await;
                                (result == ClipboardWrite::Failed).then_some("tabs.copy_failed")
                            } else {
                                reveal_path(path).await.err().map(|_| "tabs.reveal_failed")
                            };
                            if let Some(key) = failure {
                                show_error(self.label(), t!(key));
                            }
                        });
                    });
                }
            }
        }
    }
}

pub(super) fn targets(ui: Ui, i: usize) -> bool {
    ui.tab_context.get().is_some_and(|(target, _)| target == i)
}

pub(super) fn close_target(ui: Ui) {
    Item::Close.choose(ui, Owner::current());
}

pub(super) fn open(ui: Ui, i: usize, at: Point<Points>) {
    if ui.dialog_open() || ui.password.with(Option::is_some) || ui.tab_drag.get().is_some() {
        return;
    }
    ui.tab_menu.set(false);
    ui.selection_menu.set(None);
    if ui.find.get() {
        ui.find_ref.blur();
    }
    if ui.page_edit.get() {
        ui.page_ref.blur();
    }
    ui.tab_context.set(Some((i, at)));
}

pub(super) fn layer(ui: Ui) -> If {
    let owner = Owner::current();
    when(
        move || ui.tab_context.with(Option::is_some),
        move || menu(ui, owner),
    )
}

fn menu(ui: Ui, owner: Owner) -> Overlay {
    let focused = signal(None::<usize>);
    for (key, back) in [("up", true), ("down", false)] {
        on_key(key, move |_| {
            let n = ITEMS.len();
            let start = focused.get().unwrap_or(if back { 0 } else { n - 1 });
            let next = (1..=n)
                .map(|offset| (start + if back { n - offset } else { offset }) % n)
                .find(|&i| ITEMS[i].enabled(ui));
            focused.set(next);
        });
    }
    on_key("enter", move |_| {
        if let Some(i) = focused.get() {
            ITEMS[i].choose(ui, owner);
        }
    });
    let mut panel = popup::menu(232.);
    for (i, item) in ITEMS.into_iter().enumerate() {
        if item == Item::Close {
            panel = panel.child(view().h(px(1.)).my(px(5.)).mx(px(6.)).bg(LINE));
        }
        let mut entry = popup::menu_item(focused, i)
            .gap(px(11.))
            .label(item.label())
            .disabled(move || !item.enabled(ui))
            .disabled_style(|s| s.opacity(0.4).bg(CLEAR))
            .on_press(move || item.choose(ui, owner));
        let glyph = match item {
            Item::Copy => Some(Icon::Copy),
            Item::Reveal => Some(Icon::Open),
            Item::Close => Some(Icon::Close),
            _ => None,
        };
        entry = if let Some(glyph) = glyph {
            entry.child(icon(glyph, 17., SUBTLE))
        } else {
            entry.child(view().w(px(17.)))
        };
        entry = entry.child(
            text(item.label())
                .text_size(px(CONTROL))
                .text_color(INK)
                .flex_1(),
        );
        if item == Item::Close {
            entry = entry.child(text("Ctrl+W").text_size(px(CONTROL)).text_color(SUBTLE));
        }
        panel = panel.child(entry);
    }
    overlay()
        .anchor_point(move || {
            ui.tab_context
                .get()
                .map(|(_, point)| point)
                .unwrap_or_default()
        })
        .align(Align::Start)
        .offset(px(3.))
        .margin(px(6.))
        .on_press_outside(move |_: &Point<Points>| ui.tab_context.set(None))
        .on_cancel(move || ui.tab_context.set(None))
        .child(panel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_actions_depend_on_clicked_slot_and_ignore_stale_indices() {
        let tabs = [
            Some(PathBuf::from("one.pdf")),
            None,
            Some(PathBuf::from("two.pdf")),
        ];
        for action in ITEMS {
            assert!(!action.available(&tabs, usize::MAX));
            assert!(!action.available(&[], 0));
            assert!(action.available(&tabs, 0));
        }
        for action in [Item::Copy, Item::Reveal] {
            assert!(!action.available(&tabs, 1));
            assert!(action.available(&tabs, 2));
        }
        assert!(Item::Right.available(&tabs, 1));
        assert!(!Item::Right.available(&tabs, 2));
        assert!(Item::Others.available(&tabs, 1));
        assert!(!Item::Others.available(&tabs[..1], 0));
        assert!(Item::Close.available(&tabs[..1], 0));
    }
}
