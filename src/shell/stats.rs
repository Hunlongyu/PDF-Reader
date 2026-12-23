//! Pro-only, opt-in reading log. One clock follows the foreground PDF.
//! The translation pane and the native viewport share that clock.
use super::*;
use chrono::Local;
use model::{Clock, Id, Library, Target};
use nsh_core::element::Lifecycle;
use nsh_core::storage::QUOTA;
use std::time::Instant;

mod dashboard;
mod model;

pub(super) use dashboard::page;

const ENABLED: &str = "reader.pro.stats.enabled";
const RECORDS: &str = "reader.pro.stats.v1";
const CORRUPT: &str = "pro.stats.corrupt";
const FAILED: &str = "pro.stats.failed";
const FULL: &str = "pro.stats.full";
const HEARTBEAT: Duration = Duration::from_secs(3);
const SAVE_INTERVAL: Duration = Duration::from_secs(30);

fn decode(raw: Option<&str>) -> Result<Library, &'static str> {
    let Some(raw) = raw else {
        return Ok(Library::default());
    };
    serde_json::from_str(raw)
        .ok()
        .filter(Library::is_valid)
        .ok_or(CORRUPT)
}

fn save(library: &Library) -> Result<(), &'static str> {
    if !storage_mode::can_save() {
        return Err(FAILED);
    }
    if library.books.is_empty() {
        Storage::remove_item(RECORDS);
        return Ok(());
    }
    let raw = serde_json::to_string(library).map_err(|_| FAILED)?;
    // Leave space for preferences, bookmarks and restoring tabs. Deleting
    // records must still work when other data already occupies the reserve.
    if raw.len() > Storage::get_item(RECORDS).map_or(0, |old| old.len()) {
        let others = Storage::get_all_keys()
            .into_iter()
            .filter(|key| key != RECORDS)
            .map(|key| key.len() + Storage::get_item(&key).map_or(0, |value| value.len()))
            .sum::<usize>();
        if others + RECORDS.len() + raw.len() > QUOTA - 512 * 1024 {
            return Err(FULL);
        }
    }
    Storage::set_item(RECORDS, raw).map_err(|_| FAILED)
}

struct Recorder {
    library: Library,
    clock: Clock,
    dirty: bool,
    saved: Instant,
}

impl Recorder {
    fn clear(
        &mut self,
        which: Option<Id>,
        write: impl FnOnce(&Library) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let mut next = Library::default();
        if let Some(id) = which {
            next = self.library.clone();
            next.books.remove(&id);
        }
        write(&next)?;
        self.library = next;
        self.clock = Clock::default();
        self.dirty = false;
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(super) struct Stats {
    recorder: Stored<Recorder>,
    enabled: Signal<bool>,
    error: Signal<Option<&'static str>>,
    revision: Signal<u64>,
    pub(super) requested: Stored<bool>,
}

impl Stats {
    pub(super) fn new() -> Self {
        let loaded = decode(Storage::get_item(RECORDS).as_deref());
        Self {
            enabled: signal(Storage::get_item(ENABLED).as_deref() == Some("true")),
            error: signal(loaded.as_ref().err().copied()),
            requested: stored(false),
            revision: signal(0),
            recorder: stored(Recorder {
                library: loaded.unwrap_or_default(),
                clock: Clock::default(),
                dirty: false,
                saved: Instant::now(),
            }),
        }
    }

    fn set_enabled(self, next: bool) {
        if !storage_mode::can_save() || Storage::set_item(ENABLED, next.to_string()).is_err() {
            show_error(t!("pro.stats.title"), t!(FAILED));
            return;
        }
        self.enabled.set(next);
    }

    pub(super) fn activity(self) {
        if self.enabled.get_untracked() {
            self.recorder
                .with(|r| r.dirty |= r.clock.activity(Instant::now(), &mut r.library));
        }
    }

    fn sample(self, target: Option<Target>) {
        let stop = target.is_none();
        let now = Instant::now();
        let (changed, flush) = self.recorder.with(|r| {
            let changed = r
                .clock
                .sample(target, false, now, Local::now(), &mut r.library);
            r.dirty |= changed;
            (
                changed,
                r.dirty && (stop || now.duration_since(r.saved) >= SAVE_INTERVAL),
            )
        });
        if changed {
            self.revision.update(|rev| *rev += 1);
        }
        if flush && self.error.get_untracked().is_none() {
            self.flush();
        }
    }

    fn flush(self) {
        let result = self.recorder.with(|r| {
            save(&r.library)?;
            r.dirty = false;
            r.saved = Instant::now();
            Ok::<_, &'static str>(())
        });
        self.error.set(result.err());
    }

    pub(super) fn stop(self) {
        self.sample(None);
    }

    // This is only invoked after confirmation, with the clock stopped by
    // the settings dialog. Never touch recent files or reading positions.
    fn clear(self, which: Option<Id>) -> bool {
        let result = self.recorder.with(|r| r.clear(which, save));
        if let Err(key) = result {
            show_error(t!("pro.stats.title"), t!(key));
            return false;
        }
        self.error.set(None);
        self.revision.update(|rev| *rev += 1);
        true
    }
}

impl Ui {
    fn stats_target(self) -> Option<Target> {
        if !self.stats.enabled.get()
            || self.stats.error.get().is_some()
            || self.home.get()
            || self.settings.get()
            || self.picker.get()
            || self.password.with(Option::is_some)
            || lifecycle() != Lifecycle::Active
            || !self
                .window
                .get()
                .state()
                .is_some_and(|w| w.focused && w.visible && !w.minimized)
        {
            return None;
        }
        self.state.with(|s| {
            if s.identifying || !(1..=s.count).contains(&s.page) {
                return None;
            }
            let id = s.fingerprint?;
            self.tabs.with(|(tabs, active)| {
                if *active != s.active {
                    return None;
                }
                let path = tabs.get(*active)?.as_deref()?;
                Some(Target {
                    id,
                    title: file_label(path),
                    page: s.page,
                    count: s.count,
                })
            })
        })
    }

    pub(super) fn watch_stats(self) {
        if crate::perf::isolated() {
            return;
        }
        let target = computed(move || self.stats_target());
        effect(move || {
            let current = target.get();
            self.stats.sample(current.clone());
            if current.is_some() {
                let timer = set_interval(HEARTBEAT, move || self.stats.sample(current.clone()));
                cleanup(move || timer.cancel());
            }
        });
    }
}

pub(super) fn shortcut(ui: Ui) -> View {
    row()
        .h(px(28.))
        .px(px(8.))
        .gap(px(5.))
        .rounded(px(popup::CONTROL_RADIUS))
        .cursor_pointer()
        .role(AccessibilityRole::Button)
        .label(|| t!("pro.stats.title"))
        .hover(|s| s.bg(HOVER))
        .focus_visible(|s| s.inset_ring(px(2.)).inset_ring_color(ACCENT))
        .on_press(move || {
            if ui.prepare_dialog() {
                ui.stats.requested.replace(true);
                ui.settings.set(true);
            }
        })
        .child(icon(Icon::Stats, 16., ACCENT))
        .child(
            text(|| t!("pro.stats.title"))
                .text_size(px(CONTROL))
                .text_color(ACCENT),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deletion_commits_only_the_requested_records_and_rolls_back_on_error() {
        let now = Instant::now();
        let mut recorder = Recorder {
            library: Library::default(),
            clock: Clock::default(),
            dirty: false,
            saved: now,
        };
        let wall = Local::now();
        for i in 0..=2 {
            let target = (i < 2).then(|| Target {
                id: [i; 32],
                title: format!("{i}.pdf"),
                page: 1,
                count: 4,
            });
            let offset = Duration::from_secs(u64::from(i) * 3);
            recorder.clock.sample(
                target,
                false,
                now + offset,
                wall + offset,
                &mut recorder.library,
            );
        }
        assert_eq!(recorder.library.books.len(), 2);
        assert_eq!(recorder.clear(Some([0; 32]), |_| Err(FAILED)), Err(FAILED));
        assert_eq!(recorder.library.books.len(), 2);
        recorder
            .clear(Some([0; 32]), |next| {
                assert_eq!(next.books.keys().copied().collect::<Vec<_>>(), [[1; 32]]);
                Ok(())
            })
            .unwrap();
        assert_eq!(recorder.library.books.len(), 1);
        recorder
            .clear(None, |next| {
                assert!(next.books.is_empty());
                Ok(())
            })
            .unwrap();
        assert!(recorder.library.books.is_empty());
    }

    #[test]
    fn unreadable_statistics_are_not_treated_as_an_empty_library() {
        assert!(decode(None).unwrap().books.is_empty());
        assert!(matches!(decode(Some("no")), Err(CORRUPT)));
        assert!(matches!(
            decode(Some(r#"{"books":[],"v2":true}"#)),
            Err(CORRUPT)
        ));
    }
}
