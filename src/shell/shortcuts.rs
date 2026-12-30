use super::*;
use nsh_core::keymap::Keystroke;
pub(super) type Bindings = std::collections::BTreeMap<String, String>;
const KEY: &str = "reader.shortcuts";
pub(super) const COMMANDS: &[(&str, &str)] = &[
    ("settings.shortcuts.open", "mod+o"),
    ("print.title", "mod+p"),
    ("properties.title", "mod+d"),
    ("settings.shortcuts.home", "mod+t"),
    ("settings.shortcuts.close", "mod+w"),
    ("settings.shortcuts.reopen", "mod+shift+t"),
    ("settings.shortcuts.tabs", "mod+shift+a"),
    ("selection.copy", "mod+c"),
    ("selection.smart_copy", "mod+shift+c"),
    ("settings.shortcuts.find", "mod+f"),
    ("find.results", "mod+shift+f"),
    ("settings.shortcuts.page", "mod+l"),
    ("settings.shortcuts.sidebar", "mod+b"),
    #[cfg(feature = "pro")]
    ("pro.bookmarks.title", "mod+shift+b"),
    ("settings.shortcuts.reset", "mod+0"),
    ("settings.shortcuts.rotate_right", "mod+r"),
    ("settings.shortcuts.rotate_left", "mod+shift+r"),
    ("settings.shortcuts.settings", "mod+,"),
];

fn valid(map: &Bindings, apple: bool, reserved: impl Fn(&Keystroke) -> bool) -> bool {
    if map.keys().any(|k| !COMMANDS.iter().any(|&(_, id)| k == id)) {
        return false;
    }
    let mut used = std::collections::HashSet::new();
    for key in [
        "ctrl+tab",
        "ctrl+shift+tab",
        "mod+pageup",
        "mod+pagedown",
        "mod+shift+pageup",
        "mod+shift+pagedown",
        "mod+plus",
        "mod+shift+plus",
        "mod+minus",
        "alt+left",
        "alt+right",
        "mod+g",
        "mod+shift+g",
        "mod+1",
        "mod+2",
        "mod+3",
        "mod+4",
        "mod+5",
        "mod+6",
        "mod+7",
        "mod+8",
        "mod+9",
        "alt+f4",
        "mod+q",
        "mod+v",
        "mod+x",
        "mod+z",
        "mod+a",
    ] {
        if let Ok(k) = Keystroke::parse_with(key, apple) {
            used.insert(k);
        }
    }
    for &(_, id) in COMMANDS {
        let key = map.get(id).map(String::as_str).unwrap_or(id);
        if key.is_empty() {
            continue;
        }
        let Ok(k) = Keystroke::parse_with(key, apple) else {
            return false;
        };
        let m = k.modifiers;
        if !(m.ctrl || m.cmd || m.alt) || reserved(&k) || !used.insert(k) {
            return false;
        }
    }
    true
}
fn accepted(map: &Bindings) -> bool {
    valid(map, apple_keys(), |k| k.reserved(os()).is_some())
}
pub(super) fn load() -> Bindings {
    Storage::get_item(KEY)
        .and_then(|s| serde_json::from_str(&s).ok())
        .filter(accepted)
        .unwrap_or_default()
}
pub(super) fn save(ui: Ui, error: Signal<&'static str>, map: Bindings) {
    if !accepted(&map) {
        error.set("settings.keys.conflict");
        return;
    }
    if Storage::set_item(KEY, serde_json::to_string(&map).unwrap()).is_err() {
        error.set("settings.keys.failed");
        return;
    }
    ui.shortcuts.set(map);
    error.set("");
}

impl Ui {
    pub(super) fn key_label(self, id: &str) -> String {
        self.shortcuts.with(|map| {
            let key = map.get(id).map(String::as_str).unwrap_or(id);
            Keystroke::parse_with(key, apple_keys())
                .map(keystroke_label)
                .unwrap_or_default()
        })
    }
    pub(super) fn key_hint(self, id: &str, label: String) -> String {
        let title = label
            .split_once("  ")
            .map_or(label.as_str(), |(name, _)| name);
        let key = self.key_label(id);
        if key.is_empty() {
            title.to_string()
        } else {
            format!("{title}  {key}")
        }
    }
}
#[test]
fn checks_physical_keys_and_keeps_fixed_commands() {
    for apple in [true, false] {
        let check = |v: &str| {
            valid(&Bindings::from([("mod+o".into(), v.into())]), apple, |_| {
                false
            })
        };
        assert!(check("mod+k") && check("") && check("mod+o"));
        assert!(!check("mod+1") && !check("a") && !check(if apple { "cmd+w" } else { "ctrl+w" }));
    }
}
