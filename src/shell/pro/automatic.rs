//! Queue only edits made in the translation panel. Restoring a draft, opening
//! the panel or enabling the preference must not submit existing text.
use super::*;
use std::time::Instant;

const PAUSE: Duration = Duration::from_millis(800);
const INTERVAL: Duration = Duration::from_secs(2);

fn deadline(now: Instant, last: Option<Instant>) -> Instant {
    let settled = now + PAUSE;
    last.map_or(settled, |start| settled.max(start + INTERVAL))
}

#[derive(Clone, Copy)]
pub(super) struct Automatic {
    pub(super) editing: Signal<bool>,
    due: Signal<Option<Instant>>,
    // Shared across documents and providers so switching cannot bypass the limit.
    last: Stored<Option<Instant>>,
}

impl Automatic {
    pub(super) fn new() -> Self {
        Self {
            editing: signal(false),
            due: signal(None),
            last: stored(None),
        }
    }

    fn queue(self, now: Instant, text: &str, enabled: bool) {
        self.due
            .set((enabled && !text.trim().is_empty()).then(|| deadline(now, self.last.get())));
    }

    fn ready_at(self, job: Job) -> Option<Instant> {
        let due = self.due.get()?;
        (job.workers.get() == 0 && job.reading.get().is_none()).then_some(due)
    }

    pub(super) fn cancel(self) {
        self.due.set(None);
    }

    pub(super) fn started(self) {
        self.last.replace(Some(Instant::now()));
    }
}

impl Workspace {
    // An extraction may still finish locally after a provider change. Never
    // forward its result to a provider chosen after the extraction began.
    pub(super) fn cancel_automatic(self) {
        self.automatic.cancel();
        if let Some(mut read) = self.translate.reading.get_untracked()
            && read.auto_translate
        {
            read.auto_translate = false;
            self.translate.reading.set(Some(read));
        }
    }
}

impl Ui {
    fn translation_visible(self) -> bool {
        self.pro.book.mode.get() == book::Mode::Single
            && self.panel.active() == Some(Tab::Translate)
            && panel::tool_ready(self)
            && !self.settings.get()
            && self.state.with(|s| s.panel_width > 0 && !s.results_open)
    }

    pub(super) fn can_fill(self) -> bool {
        self.pro.config.auto_fill.get() && self.translation_visible()
    }

    fn can_translate_automatically(self) -> bool {
        self.pro.config.auto_translate.get()
            && !self.pro.automatic.editing.get()
            && self.translation_visible()
    }

    pub(in crate::shell) fn fill_translation(self, gesture: &Value) {
        if self.can_fill() {
            // Keep the current draft until a valid, permitted selection arrives.
            self.request_text(Tab::Translate, true, Some(gesture));
        }
    }

    pub(super) fn set_translation_source(self, text: &str, page: Option<usize>, auto_send: bool) {
        let p = self.pro;
        p.book.pause();
        p.book.mode.set(book::Mode::Single);
        p.translate.reading.set(None);
        p.source_page.set(page);
        let changed = p.source.with_untracked(|old| old.trim() != text.trim());
        p.source.set(text.to_owned());
        if !changed {
            // A successful read can match the draft kept after an earlier failure.
            if p.translate.failed_read.get_untracked().is_some() {
                p.translate.failed_read.set(None);
                p.translate.error.set(None);
            }
            return;
        }
        p.translate.cancel();
        p.translation.set(None);
        p.automatic.queue(
            Instant::now(),
            text,
            auto_send && self.can_translate_automatically(),
        );
    }

    pub(in crate::shell) fn watch_translation(self) {
        self.watch_parallel();
        let p = self.pro;
        let auto = p.automatic;
        // React to visibility changes, not the intermediate state while a
        // context-menu action is opening the panel for the first time.
        let visible = computed(move || self.translation_visible());
        effect(move || {
            let shown = visible.get();
            if !shown {
                auto.editing.set(false);
            }
            if (!shown || !p.config.auto_fill.get())
                && p.translate
                    .reading
                    .get_untracked()
                    .is_some_and(|read| read.auto_fill)
            {
                p.translate.reading.set(None);
            }
            if !shown || !p.config.auto_translate.get() || auto.editing.get() {
                p.cancel_automatic();
            }
        });
        // NSH disposes the effect's timer on every new edit. A cancelled
        // blocking worker may still be draining, so wait for it to exit.
        effect(move || {
            let Some(due) = auto.ready_at(p.translate) else {
                return;
            };
            set_timeout(due.saturating_duration_since(Instant::now()), move || {
                if auto.ready_at(p.translate) == Some(due) && self.can_translate_automatically() {
                    p.translate();
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_latest_edit_can_run_after_a_worker_finishes() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let (owner, (auto, job)) =
            nsh_core::element::create_root(|| (Automatic::new(), Job::new()));
        let start = Instant::now();
        let edit = start + Duration::from_millis(600);

        auto.queue(start, "one", true);
        assert_eq!(auto.ready_at(job), Some(start + PAUSE));
        job.workers.set(1);
        auto.queue(edit, "two", true);
        assert_eq!(auto.ready_at(job), None);
        job.workers.set(0);
        assert_eq!(auto.ready_at(job), Some(edit + PAUSE));
        auto.queue(edit, "  ", true);
        assert_eq!(auto.ready_at(job), None);
        auto.queue(edit, "three", false);
        assert_eq!(auto.ready_at(job), None);
        auto.queue(edit, "four", true);
        auto.cancel();
        assert_eq!(auto.ready_at(job), None);
        owner.dispose();
    }

    #[test]
    fn edits_respect_both_the_pause_and_the_request_interval() {
        let start = Instant::now();
        let next = |ms| deadline(start + Duration::from_millis(ms), Some(start)) - start;
        assert_eq!(next(0), INTERVAL);
        assert_eq!(next(900), INTERVAL);
        assert_eq!(next(1700), Duration::from_millis(2500));
        assert_eq!(next(3000), Duration::from_millis(3800));
    }
}
