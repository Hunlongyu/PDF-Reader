//! Only explicitly enabled completions reach the system notification center.
//! Targets are session-local. A stale notification cannot open a file.
use super::*;
use nsh_core::notifications::{Notification, NotificationPermission};
const KEY: &str = "reader.pro.task_notifications";
#[derive(Clone)]
struct Target {
    tab: Tab,
    path: PathBuf,
    revision: Revision,
}
#[derive(Clone, Copy)]
pub(super) struct Notices {
    enabled: Signal<bool>,
    pending: Stored<Option<Target>>,
    targets: Stored<std::collections::BTreeMap<String, Target>>,
}
impl Notices {
    pub(super) fn new() -> Self {
        Self {
            enabled: signal(Storage::get_item(KEY).as_deref() == Some("true")),
            pending: stored(None),
            targets: stored(Default::default()),
        }
    }
    fn set(self, on: bool) {
        if Storage::set_item(KEY, on.to_string()).is_err() {
            return;
        }
        self.enabled.set(on);
        if !on {
            self.pending.replace(None);
            for id in self.targets.with(std::mem::take).into_keys() {
                close_notification(id)
            }
        }
    }
}
impl Ui {
    pub(in crate::shell) fn notification_setting(self) -> View {
        let n = self.pro.notices;
        let asking = signal(false);
        settings::switch_with("notify.title", "notify.detail", n.enabled, move |on| {
            if !on {
                n.set(false);
                return;
            }
            asking.set(true);
            spawn(async move {
                let mut permission = notification_permission().await;
                if permission == NotificationPermission::Default {
                    permission = request_notification_permission().await
                }
                asking.set(false);
                if permission == NotificationPermission::Granted {
                    n.set(true)
                } else {
                    show_error(t!("notify.title"), t!("notify.denied"))
                }
            });
        })
        .disabled(asking)
    }
    pub(super) fn task_finished(self, tab: Tab) {
        let n = self.pro.notices;
        if !n.enabled.get_untracked() {
            return;
        }
        let Some(revision) = self.pro.revision.with(|r| *r) else {
            return;
        };
        let Some(path) = self
            .tabs
            .with_untracked(|(tabs, i)| tabs.get(*i).cloned().flatten())
        else {
            return;
        };
        let key = if tab == Tab::Ocr {
            "notify.ocr"
        } else {
            "notify.book"
        };
        let id = format!("{}-{key}", std::process::id());
        n.targets.with(|map| {
            map.insert(
                id.clone(),
                Target {
                    tab,
                    path,
                    revision,
                },
            )
        });
        let notification = Notification::new(id, TITLE, t!(key))
            .action("view", t!("notify.view"))
            .silent(true);
        drop(show_notification(notification));
    }
    pub(in crate::shell) fn listen_notices(self) {
        let n = self.pro.notices;
        spawn(async move {
            loop {
                let press = next_notification_press().await;
                if !n.enabled.get_untracked()
                    || !matches!(press.action.as_deref(), None | Some("view"))
                {
                    continue;
                }
                let Some(target) = n.targets.with(|map| map.remove(&press.id)) else {
                    continue;
                };
                self.window.get().focus();
                if self.dialog_open() || self.password.with(Option::is_some) {
                    continue;
                }
                let Some((idx, current)) = self.tabs.with_untracked(|(paths, i)| {
                    paths
                        .iter()
                        .position(|p| p.as_ref() == Some(&target.path))
                        .map(|idx| (idx, *i))
                }) else {
                    continue;
                };
                n.pending.replace(Some(target));
                if idx == current {
                    self.resume_notice()
                } else {
                    self.viewport.command("tab", json!(idx))
                }
            }
        });
    }
    pub(super) fn resume_notice(self) {
        let Some(target) = self.pro.notices.pending.replace(None) else {
            return;
        };
        if self.pro.revision.with(|r| *r) != Some(target.revision)
            || !self.tabs.with_untracked(|(paths, i)| {
                paths.get(*i).and_then(Option::as_ref) == Some(&target.path)
            })
        {
            return;
        }
        if target.tab == Tab::Translate {
            self.pro.book.mode.set(book::Mode::Document)
        }
        self.show_tool(target.tab)
    }
}
