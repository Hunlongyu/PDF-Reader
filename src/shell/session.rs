//! Persist lightweight bookmarks, never PDF data or credentials. File access
//! belongs to the worker and only starts when a restored tab becomes active.
use super::*;
use crate::protocol::{Position, Startup};
use recent::{same_path, valid};
use serde::Serialize;

const KEY: &str = "reader.session.v1";
type Fingerprint = [u8; 32];

// Keep the old position fields at the same level so older history still resumes.
// The toolbar page can differ from the top edge of the viewport at a page break.
#[derive(Clone, Copy, Serialize, Deserialize)]
struct Bookmark {
    #[serde(flatten)]
    position: Position,
    #[serde(default)]
    page: usize,
    #[serde(default)]
    count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fingerprint: Option<Fingerprint>,
}

impl Bookmark {
    fn progress(self) -> Option<(usize, usize)> {
        (self.page > 0 && self.page <= self.count && self.count <= 200_000)
            .then_some((self.page, self.count))
    }

    fn for_document(mut self, id: Fingerprint, count: usize) -> Option<Self> {
        if (self.count != 0 && self.count != count) || self.position.place.page >= count {
            return None;
        }
        self.position = checked(self.position)?;
        self.fingerprint = Some(id);
        Some(self)
    }
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Reading {
    entries: Vec<(PathBuf, Option<Bookmark>)>,
    tabs: Vec<Option<PathBuf>>,
    active: usize,
    #[serde(skip)]
    timer: bool,
    #[serde(skip)]
    unavailable: Vec<PathBuf>,
    // Opening the moved file can itself evict its former path from recents.
    // Keep just the evicted position until the next identification, in memory.
    #[serde(skip)]
    evicted: Option<Bookmark>,
}

fn includes(paths: &[PathBuf], path: &Path) -> bool {
    paths.iter().any(|p| same_path(p, path))
}

fn checked(mut pos: Position) -> Option<Position> {
    if pos.place.page >= 200_000 || !pos.place.fraction.is_finite() || !pos.place.x.is_finite() {
        return None;
    }
    pos.place.fraction = pos.place.fraction.clamp(0., 1.1);
    if let crate::layout::Scale::Custom(scale) = &mut pos.scale {
        *scale = scale.clamp(0.05, 10.);
    }
    Some(pos)
}

impl Reading {
    pub(super) fn load(recent: &RecentFiles) -> Self {
        let mut data: Self = Storage::get_item(KEY)
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        data.entries.retain(|(path, _)| valid(path));
        for path in recent.paths() {
            data.opened(path);
        }
        data
    }

    pub(super) fn opened(&mut self, path: &Path) {
        self.unavailable.retain(|p| !same_path(p, path));
        if valid(path) && !self.entries.iter().any(|(p, _)| same_path(p, path)) {
            self.entries.push((path.to_owned(), None));
        }
    }

    pub(super) fn failed(&mut self, path: PathBuf) {
        if !includes(&self.unavailable, &path) {
            self.unavailable.push(path);
        }
    }

    fn identify(&mut self, path: &Path, id: Fingerprint, count: usize) -> Option<Position> {
        // Do not recreate a recent entry removed while the worker was hashing.
        let index = self.entries.iter().position(|(p, _)| same_path(p, path))?;
        let prior = self.entries[index].1;
        let evicted = self.evicted.take();
        let matched = self
            .entries
            .iter()
            .filter_map(|(_, mark)| *mark)
            .chain(evicted)
            .find(|mark| mark.fingerprint == Some(id))
            // A pre-fingerprint bookmark can only be migrated at its old path.
            .or_else(|| prior.filter(|mark| mark.fingerprint.is_none()))
            .and_then(|mark| mark.for_document(id, count));
        self.entries[index].1 = matched;
        // A file may have been renamed, then immediately replaced at its old
        // path. Give the next open a chance to recover the moved document.
        self.evicted = prior.filter(|b| b.fingerprint.is_some_and(|old| old != id));
        matched.map(|mark| mark.position)
    }

    fn progress(
        &mut self,
        path: &Path,
        id: Fingerprint,
        position: Position,
        page: usize,
        count: usize,
    ) -> bool {
        let Some(index) = self.entries.iter().position(|(p, _)| same_path(p, path)) else {
            return false;
        };
        let Some(position) = checked(position) else {
            return false;
        };
        let mark = Bookmark {
            position,
            page,
            count,
            fingerprint: Some(id),
        };
        // Copies keep distinct recent-file and tab entries but share a position.
        for (i, (_, current)) in self.entries.iter_mut().enumerate() {
            if i == index || current.is_some_and(|b| b.fingerprint == Some(id)) {
                *current = Some(mark);
            }
        }
        !std::mem::replace(&mut self.timer, true)
    }

    pub(super) fn forget_removed(&mut self, old: &RecentFiles, new: &RecentFiles) {
        self.evicted = None;
        self.entries
            .retain(|(p, _)| !includes(old.paths(), p) || includes(new.paths(), p));
        if new.paths().is_empty() {
            self.entries.clear();
        }
    }

    fn bookmark(&self, path: &Path) -> Option<Option<Bookmark>> {
        self.entries
            .iter()
            .find(|(p, _)| same_path(p, path))
            .map(|(_, mark)| *mark)
    }

    fn lookup(&self, path: &Path) -> Option<Option<Position>> {
        // Wait for identity and page-count checks. Only the oldest entries
        // have neither, so their initial position still relies on the path.
        self.bookmark(path).map(|mark| {
            mark.filter(|b| b.fingerprint.is_none() && b.count == 0)
                .and_then(|b| checked(b.position))
        })
    }

    fn clear_positions(&mut self) {
        self.evicted = None;
        for (_, pos) in &mut self.entries {
            *pos = None;
        }
    }

    fn snapshot(
        &mut self,
        tabs: &[Option<PathBuf>],
        active: usize,
        recent: &[PathBuf],
        restore: bool,
    ) {
        self.tabs.clear();
        self.active = 0;
        if restore {
            for (i, slot) in tabs.iter().enumerate() {
                // Never resurrect removed history, cancelled passwords or failed opens.
                if slot
                    .as_ref()
                    .is_some_and(|p| self.lookup(p).is_none() || includes(&self.unavailable, p))
                {
                    continue;
                }
                if i <= active {
                    self.active = self.tabs.len();
                }
                self.tabs.push(slot.clone());
            }
            if self.tabs.iter().all(Option::is_none) {
                self.tabs.clear();
                self.active = 0;
            }
        }
        self.entries.retain(|(p, mark)| {
            let keep = includes(recent, p) || tabs.iter().flatten().any(|t| same_path(p, t));
            if !keep && mark.is_some_and(|b| b.fingerprint.is_some()) {
                self.evicted = *mark;
            }
            keep
        });
        self.unavailable
            .retain(|p| includes(recent, p) || tabs.iter().flatten().any(|t| same_path(p, t)));
    }

    fn restore(&self, positions: bool) -> Startup {
        let mut start = Startup::default();
        for (i, slot) in self.tabs.iter().enumerate() {
            let next = if let Some(path) = slot {
                let Some(pos) = self.lookup(path) else {
                    continue;
                };
                if !valid(path) || start.tabs.iter().flatten().any(|(p, _)| same_path(p, path)) {
                    continue;
                }
                Some((path.clone(), if positions { pos } else { None }))
            } else {
                if start.tabs.iter().any(Option::is_none) {
                    continue;
                }
                None
            };
            if i <= self.active {
                start.active = start.tabs.len();
            }
            start.tabs.push(next);
        }
        if start.tabs.iter().all(Option::is_none) {
            return Startup::default();
        }
        start
    }
}

impl Ui {
    fn logging(self) -> bool {
        self.remember_recent.get_untracked() && !crate::perf::isolated()
    }

    pub(super) fn saved_position(self, path: &Path) -> Option<Position> {
        if self.logging() && self.preferences.positions.get_untracked() {
            self.session.with(|s| s.lookup(path).flatten())
        } else {
            None
        }
    }

    pub(super) fn reading_progress(self, path: &Path) -> Option<(usize, usize)> {
        if !self.remember_recent.get()
            || !self.preferences.positions.get()
            || crate::perf::isolated()
        {
            return None;
        }
        self.session
            .with(|s| s.bookmark(path).flatten().and_then(Bookmark::progress))
    }

    pub(super) fn startup(self) -> Startup {
        let mut start = if self.logging() && self.preferences.restore.get_untracked() {
            self.session
                .with(|s| s.restore(self.preferences.positions.get_untracked()))
        } else {
            Startup::default()
        };
        start.zoom = self.preferences.zoom.get_untracked().to_string();
        #[cfg(feature = "pro")]
        {
            start.ocr_cache = pro::cache_enabled();
            start.ocr_tier = self.pro.ocr_tier();
        }
        for arg in std::env::args_os().skip(1) {
            if let Ok(path) = std::path::absolute(arg)
                && valid(&path)
            {
                let pos = self.saved_position(&path);
                start.files.push((path, pos));
            }
        }
        start
    }

    pub(super) fn reading_identified(self, id: Fingerprint) {
        let count = self.state.with_untracked(|s| s.count);
        let pos = if self.logging() && self.preferences.positions.get_untracked() {
            self.tabs.with_untracked(|(tabs, active)| {
                let path = tabs.get(*active)?.as_deref()?;
                self.session.with(|s| s.identify(path, id, count))
            })
        } else {
            None
        };
        // Even without a match the viewport must publish its current position.
        // It checks the id and rejects late restores after user navigation.
        self.viewport.command("restorePosition", json!([id, pos]));
    }

    pub(super) fn position_changed(self, data: &Value) {
        if !self.logging() || !self.preferences.positions.get_untracked() {
            return;
        }
        let Ok(position) = Position::deserialize(data) else {
            return;
        };
        let (page, count, Some(id)) = self
            .state
            .with_untracked(|s| (s.page, s.count, s.fingerprint))
        else {
            // The provisional first page may belong to a replacement file.
            return;
        };
        let start_timer = self.tabs.with_untracked(|(tabs, active)| {
            tabs.get(*active)
                .and_then(Option::as_ref)
                .is_some_and(|path| {
                    self.session
                        .with(|s| s.progress(path, id, position, page, count))
                })
        });
        if start_timer {
            set_timeout(Duration::from_millis(850), move || {
                self.session.with(|s| s.timer = false);
                self.flush_reading();
            });
        }
    }

    pub(super) fn flush_reading(self) {
        if crate::perf::isolated() {
            return;
        }
        let restore = self.logging() && self.preferences.restore.get_untracked();
        let positions = self.logging() && self.preferences.positions.get_untracked();
        self.session.with(|s| {
            self.tabs.with_untracked(|(tabs, i)| {
                self.recent
                    .with_untracked(|recent| s.snapshot(tabs, *i, recent.paths(), restore))
            });
            if !positions {
                s.clear_positions();
            }
            if !positions && !restore || s.entries.is_empty() {
                Storage::remove_item(KEY);
            } else if let Ok(value) = serde_json::to_string(s) {
                let _ = Storage::set_item(KEY, value);
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Place, Scale};

    const ID: Fingerprint = [7; 32];

    fn example() -> (PathBuf, PathBuf, Position) {
        let root = Path::new(if cfg!(windows) { "C:/" } else { "/" });
        let a = root.join("Books").join("手册.pdf");
        let b = root.join("Docs").join("手册.pdf");
        let pos = Position {
            place: Place {
                page: 131,
                fraction: 0.375,
                x: -12.5,
            },
            scale: Scale::Custom(1.2),
        };
        (a, b, pos)
    }

    #[test]
    fn startup_keeps_order_and_home_but_waits_for_identity_to_restore_a_position() {
        let (a, b, pos) = example();
        let mut s = Reading::default();
        s.opened(&a);
        s.opened(&b);
        assert!(s.progress(&a, ID, pos, 132, 200));
        assert!(!s.progress(&a, ID, pos, 133, 200));
        s.snapshot(&[Some(b.clone()), None, Some(a.clone())], 2, &[], true);
        let saved = serde_json::to_string(&s).unwrap();
        let mut s: Reading = serde_json::from_str(&saved).unwrap();
        assert_eq!(
            s.bookmark(&a).flatten().unwrap().progress(),
            Some((133, 200))
        );
        let start = s.restore(true);
        assert_eq!(start.active, 2);
        assert_eq!(
            start.tabs,
            vec![Some((b, None)), None, Some((a.clone(), None))]
        );
        assert_eq!(s.identify(&a, ID, 200), Some(pos));
        assert!(s.restore(false).tabs[2].as_ref().unwrap().1.is_none());
        assert!(!saved.contains("timer"));
    }

    #[test]
    fn remembered_file_survives_tab_close_but_never_a_history_clear() {
        let (a, b, pos) = example();
        let mut s = Reading::default();
        let mut recent = RecentFiles::default();
        for path in [&a, &b] {
            s.opened(path);
            recent.record(path.clone());
        }
        s.progress(&a, ID, pos, 132, 200);
        s.snapshot(&[], 0, recent.paths(), true);
        assert!(s.restore(true).tabs.is_empty());
        assert_eq!(s.identify(&a, ID, 200), Some(pos));
        assert_eq!(
            s.identify(&a.with_file_name("手册.PDF"), ID, 200),
            cfg!(windows).then_some(pos)
        );
        let mut remaining = recent.clone();
        remaining.remove(&a);
        s.forget_removed(&recent, &remaining);
        let tabs = [Some(a.clone()), Some(b.clone())];
        s.snapshot(&tabs, 1, remaining.paths(), true);
        assert_eq!(s.tabs, vec![Some(b.clone())]);
        assert_eq!(s.active, 0);
        s.forget_removed(&remaining, &RecentFiles::default());
        assert!(!s.progress(&b, ID, pos, 132, 200));
        s.snapshot(&tabs, 1, &[], true);
        assert!(s.entries.is_empty() && s.tabs.is_empty());
    }

    #[test]
    fn failed_or_unconfirmed_files_do_not_reopen_in_a_loop() {
        let (a, b, pos) = example();
        let mut s = Reading::default();
        s.opened(&a);
        s.progress(&a, ID, pos, 132, 200);
        let tabs = [Some(a.clone()), Some(b), None];
        s.failed(a.clone());
        s.snapshot(&tabs, 1, &[], true);
        assert!(s.tabs.is_empty());
        assert_eq!(s.identify(&a, ID, 200), Some(pos));
        s.opened(&a);
        s.snapshot(&tabs, 1, &[], true);
        assert_eq!(s.tabs, vec![Some(a), None]);
        s.snapshot(&tabs, 1, &[], false);
        assert!(s.tabs.is_empty());
    }

    #[test]
    fn older_positions_still_resume_without_inventing_progress() {
        let (_, _, position) = example();
        let old = serde_json::to_string(&position).unwrap();
        let mut mark: Bookmark = serde_json::from_str(&old).unwrap();
        assert_eq!(mark.position, position);
        assert!(mark.fingerprint.is_none());
        assert_eq!(mark.progress(), None);
        for (page, count) in [(0, 1), (101, 100), (1, usize::MAX)] {
            mark.page = page;
            mark.count = count;
            assert_eq!(mark.progress(), None);
        }
    }

    #[test]
    fn moved_or_copied_document_uses_latest_progress_and_separates_replacements() {
        let (a, b, pos) = example();
        let mut s = Reading::default();
        s.opened(&a);
        s.progress(&a, ID, pos, 132, 200);
        let mut s: Reading = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        s.opened(&b);
        assert_eq!(s.identify(&b, ID, 200), Some(pos));
        let mut later = pos;
        later.place.page = 170;
        s.progress(&b, ID, later, 171, 200);
        assert_eq!(s.identify(&a, ID, 200), Some(later));
        assert_eq!(
            s.bookmark(&a).flatten().unwrap().progress(),
            Some((171, 200))
        );
        assert_eq!(s.identify(&a, [3; 32], 200), None);
        assert!(s.bookmark(&a).flatten().is_none());
        s.progress(&a, [3; 32], pos, 132, 200);
        assert_eq!(s.identify(&b, ID, 200), Some(later));
    }

    #[test]
    fn opening_moved_file_at_history_limit_can_claim_the_evicted_mark_once() {
        let (a, b, pos) = example();
        let mut s = Reading::default();
        s.opened(&a);
        s.progress(&a, ID, pos, 132, 200);
        s.opened(&b);
        s.snapshot(&[], 0, std::slice::from_ref(&b), false);
        assert!(s.bookmark(&a).is_none());
        assert!(!serde_json::to_string(&s).unwrap().contains("fingerprint"));
        assert_eq!(s.identify(&b, ID, 200), Some(pos));
        assert!(s.evicted.is_none());
    }

    #[test]
    fn replacement_at_old_path_does_not_steal_a_moved_documents_position() {
        let (a, b, pos) = example();
        let mut s = Reading::default();
        s.opened(&a);
        s.progress(&a, ID, pos, 132, 200);
        assert_eq!(s.identify(&a, [3; 32], 200), None);
        s.progress(&a, [3; 32], Position::default(), 1, 200);
        s.opened(&b);
        assert_eq!(s.identify(&b, ID, 200), Some(pos));
        assert_eq!(s.identify(&a, [3; 32], 200), Some(Position::default()));
    }

    #[test]
    fn privacy_clear_or_removal_before_identification_prevents_late_restore() {
        let (a, b, pos) = example();
        let mut s = Reading::default();
        let mut recent = RecentFiles::default();
        for path in [&a, &b] {
            s.opened(path);
            recent.record(path.clone());
        }
        s.progress(&a, ID, pos, 132, 200);
        let mut kept = recent.clone();
        kept.remove(&b);
        s.forget_removed(&recent, &kept);
        assert_eq!(s.identify(&b, ID, 200), None);
        assert!(!s.progress(&b, ID, pos, 132, 200));
        s.opened(&b);
        s.clear_positions();
        assert_eq!(s.identify(&b, ID, 200), None);
        assert_eq!(s.identify(&a, ID, 200), None);
        assert!(!serde_json::to_string(&s).unwrap().contains("fingerprint"));
    }

    #[test]
    fn legacy_position_is_bound_only_after_reopening_the_original_path() {
        let (a, b, pos) = example();
        let mut s: Reading = serde_json::from_value(json!({
            "entries": [[a,pos]], "tabs":[a], "active":0
        }))
        .unwrap();
        assert_eq!(s.lookup(&a), Some(Some(pos)));
        s.opened(&b);
        assert_eq!(s.identify(&b, ID, 200), None);
        assert_eq!(s.identify(&a, ID, 200), Some(pos));
        assert_eq!(s.lookup(&a), Some(None));
        assert_eq!(s.identify(&b, ID, 200), Some(pos));
        assert_eq!(s.identify(&a, [5; 32], 200), None);
    }

    #[test]
    fn untagged_history_with_page_count_waits_for_a_compatible_document() {
        let (a, _, pos) = example();
        let old = Bookmark {
            position: pos,
            page: 132,
            count: 200,
            fingerprint: None,
        };
        let saved = json!({"entries": [[a, old]], "tabs":[a], "active":0});
        let mut s: Reading = serde_json::from_value(saved.clone()).unwrap();
        assert_eq!(s.lookup(&a), Some(None));
        assert_eq!(s.identify(&a, ID, 199), None);
        let mut s: Reading = serde_json::from_value(saved).unwrap();
        assert_eq!(s.identify(&a, ID, 200), Some(pos));
    }
}
