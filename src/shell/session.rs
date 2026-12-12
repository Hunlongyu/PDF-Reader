//! Persist lightweight bookmarks, never PDF data or credentials. File access
//! belongs to the worker and only starts when a restored tab becomes active.
use super::*;
use crate::protocol::{Position, Startup};
use recent::{same_path, valid};
use serde::Serialize;

const KEY: &str = "reader.session.v1";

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
}

impl Bookmark {
    fn progress(self) -> Option<(usize, usize)> {
        (self.page > 0 && self.page <= self.count && self.count <= 200_000)
            .then_some((self.page, self.count))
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

    fn progress(&mut self, path: &Path, position: Position, page: usize, count: usize) -> bool {
        let Some((_, current)) = self.entries.iter_mut().find(|(p, _)| same_path(p, path)) else {
            return false;
        };
        *current = checked(position).map(|position| Bookmark {
            position,
            page,
            count,
        });
        !std::mem::replace(&mut self.timer, true)
    }

    pub(super) fn forget_removed(&mut self, old: &RecentFiles, new: &RecentFiles) {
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
        self.bookmark(path)
            .map(|mark| mark.and_then(|b| checked(b.position)))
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
        self.entries
            .retain(|(p, _)| includes(recent, p) || tabs.iter().flatten().any(|t| same_path(p, t)));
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

    pub(super) fn position_changed(self, data: &Value) {
        if !self.logging() || !self.preferences.positions.get_untracked() {
            return;
        }
        let Ok(position) = Position::deserialize(data) else {
            return;
        };
        let (page, count) = self.state.with_untracked(|s| (s.page, s.count));
        let start_timer = self.tabs.with_untracked(|(tabs, active)| {
            tabs.get(*active)
                .and_then(Option::as_ref)
                .is_some_and(|path| {
                    self.session
                        .with(|s| s.progress(path, position, page, count))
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
                for (_, pos) in &mut s.entries {
                    *pos = None;
                }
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
    fn startup_round_trip_keeps_order_home_and_target_page_without_opening_files() {
        let (a, b, pos) = example();
        let mut s = Reading::default();
        s.opened(&a);
        s.opened(&b);
        assert!(s.progress(&a, pos, 132, 200));
        assert!(!s.progress(&a, pos, 133, 200));
        s.snapshot(&[Some(b.clone()), None, Some(a.clone())], 2, &[], true);
        let saved = serde_json::to_string(&s).unwrap();
        let s: Reading = serde_json::from_str(&saved).unwrap();
        assert_eq!(
            s.bookmark(&a).flatten().unwrap().progress(),
            Some((133, 200))
        );
        let start = s.restore(true);
        assert_eq!(start.active, 2);
        assert_eq!(
            start.tabs,
            vec![Some((b, None)), None, Some((a, Some(pos)))]
        );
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
        s.progress(&a, pos, 132, 200);
        s.snapshot(&[], 0, recent.paths(), true);
        assert!(s.restore(true).tabs.is_empty());
        assert_eq!(s.lookup(&a), Some(Some(pos)));
        assert_eq!(
            s.lookup(&a.with_file_name("手册.PDF")),
            cfg!(windows).then_some(Some(pos))
        );
        let mut remaining = recent.clone();
        remaining.remove(&a);
        s.forget_removed(&recent, &remaining);
        let tabs = [Some(a.clone()), Some(b.clone())];
        s.snapshot(&tabs, 1, remaining.paths(), true);
        assert_eq!(s.tabs, vec![Some(b.clone())]);
        assert_eq!(s.active, 0);
        s.forget_removed(&remaining, &RecentFiles::default());
        assert!(!s.progress(&b, pos, 132, 200));
        s.snapshot(&tabs, 1, &[], true);
        assert!(s.entries.is_empty() && s.tabs.is_empty());
    }

    #[test]
    fn failed_or_unconfirmed_files_do_not_reopen_in_a_loop() {
        let (a, b, pos) = example();
        let mut s = Reading::default();
        s.opened(&a);
        s.progress(&a, pos, 132, 200);
        let tabs = [Some(a.clone()), Some(b), None];
        s.failed(a.clone());
        s.snapshot(&tabs, 1, &[], true);
        assert!(s.tabs.is_empty());
        assert_eq!(s.lookup(&a), Some(Some(pos)));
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
        assert_eq!(mark.progress(), None);
        for (page, count) in [(0, 1), (101, 100), (1, usize::MAX)] {
            mark.page = page;
            mark.count = count;
            assert_eq!(mark.progress(), None);
        }
    }
}
