//! Keep filtered row indices independent of bookmark destinations. A PDF may
//! contain grouping headings, repeated pages and skipped nesting levels.
use super::*;
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct Tree {
    pub rows: Outline,
    pub visible: Vec<usize>,
    pub folded: HashSet<usize>,
    filter: String,
    matches: HashSet<usize>,
    branches: Vec<usize>,
}

impl Tree {
    pub fn install(&mut self, rows: Outline) {
        self.rows = rows;
        self.branches = (0..self.rows.len()).filter(|&i| self.branch(i)).collect();
        self.folded
            .retain(|i| self.branches.binary_search(i).is_ok());
        self.rebuild();
    }

    pub fn branch(&self, i: usize) -> bool {
        self.rows
            .get(i + 1)
            .is_some_and(|next| next.2 > self.rows[i].2)
    }

    pub fn take_filter(&mut self) -> String {
        std::mem::take(&mut self.filter)
    }

    pub fn filtering(&self) -> bool {
        !self.filter.is_empty()
    }

    pub fn set_filter(&mut self, filter: &str) {
        self.filter = filter.trim().to_lowercase();
        self.rebuild();
    }

    pub fn folding(&self) -> Option<bool> {
        (!self.branches.is_empty() && !self.filtering())
            .then_some(self.folded.len() == self.branches.len())
    }

    pub fn toggle_all(&mut self) {
        let Some(expand) = self.folding() else { return };
        self.folded.clear();
        if !expand {
            self.folded.extend(&self.branches);
        }
        self.rebuild();
    }

    pub fn toggle(&mut self, index: usize) {
        if self.filtering() || !self.branch(index) {
            return;
        }
        if !self.folded.remove(&index) {
            self.folded.insert(index);
        }
        self.rebuild();
    }

    fn rebuild(&mut self) {
        self.visible.clear();
        self.matches.clear();
        if self.filtering() {
            // Walk backwards: the most recent matching descendant also
            // requires its chain of parent headings. Never mutate folds.
            let mut depth = None;
            for (i, (_, title, level)) in self.rows.iter().enumerate().rev() {
                let found = title.to_lowercase().contains(&self.filter);
                if found {
                    self.matches.insert(i);
                }
                if found || depth.is_some_and(|d| *level < d) {
                    self.visible.push(i);
                    depth = Some(*level);
                }
            }
            self.visible.reverse();
            return;
        }
        let mut hidden = None;
        for (i, (_, _, level)) in self.rows.iter().enumerate() {
            if hidden.is_some_and(|d| *level > d) {
                continue;
            }
            self.visible.push(i);
            hidden = self.folded.contains(&i).then_some(*level);
        }
    }

    pub fn matched(&self, idx: usize) -> bool {
        self.matches.contains(&idx)
    }

    pub fn first_match(&self) -> Option<usize> {
        self.visible.iter().copied().find_map(|i| {
            if self.matched(i) {
                self.rows[i].0
            } else {
                None
            }
        })
    }

    pub fn selected(&self, page: usize) -> Option<usize> {
        if self.filtering() {
            self.visible
                .iter()
                .rposition(|&i| self.matched(i) && self.rows[i].0 == Some(page))
        } else {
            self.visible
                .iter()
                .rposition(|&i| self.rows[i].0.is_some_and(|target| target <= page))
        }
    }

    pub fn inset(&self, i: usize, rail: f32) -> f32 {
        10. + (self.rows[i].2 as f32 * 13.).min((rail - 140.).clamp(0., 130.))
    }
}

fn chapters_at(x: f32, rail: f32) -> bool {
    let index = usize::from(x >= rail * 0.5);
    SIDEBAR_VIEWS[index].0
}

impl Reader {
    pub(super) fn list_top(&self) -> f32 {
        if self.sidebar.chapters && !self.results_open {
            HEAD + FILTER_HEIGHT
        } else {
            HEAD
        }
    }

    pub(super) fn reset_rail(&mut self) {
        self.rail_current = None;
        self.rail_scroll = 0.;
        self.rail_row = 0.;
    }

    pub(super) fn results(&mut self, open: bool) {
        if self.results_open != open {
            self.results_open = open;
            self.reset_rail();
        }
    }

    pub(super) fn rail_click(&mut self, x: f32, y: f32) {
        if y < HEAD {
            if !self.results_open {
                self.sidebar.chapters = chapters_at(x, self.rail());
                self.reset_rail();
            }
            return;
        }
        if y < self.list_top() {
            return;
        }
        let i = ((y - self.list_top() + self.rail_scroll) / self.row_height()) as usize;
        if self.results_open {
            if let Some(hit) = self.search.order().hit(i) {
                self.search.index = hit;
                self.show_hit(0);
            }
        } else if self.sidebar.chapters {
            if let Some(&index) = self.outline.visible.get(i) {
                let page = self.outline.rows[index].0;
                if !self.outline.filtering()
                    && self.outline.branch(index)
                    && (page.is_none() || x < self.outline.inset(index, self.rail()) + 22.)
                {
                    self.outline.toggle(index);
                    // Keep the clicked branch under the pointer when the
                    // current chapter is on a different page.
                    self.rail_current = self
                        .layout
                        .as_ref()
                        .and_then(|l| self.outline.selected(l.current()));
                } else if let Some(page) = page {
                    self.jump(page);
                }
            }
        } else if self.layout.as_ref().is_some_and(|l| i < l.pages.len()) {
            self.jump(i)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outline_is_the_default_left_tab_and_thumbnails_start_at_the_midpoint() {
        assert!(Sidebar::default().chapters);
        assert_eq!(SIDEBAR_VIEWS[0], (true, "settings.sidebar.outline"));
        assert_eq!(SIDEBAR_VIEWS[1], (false, "settings.sidebar.thumbnails"));
        for width in [MIN_RAIL, DEFAULT_RAIL, 303., MAX_RAIL] {
            assert!(chapters_at(0., width));
            assert!(chapters_at(width * 0.5 - 0.25, width));
            assert!(!chapters_at(width * 0.5, width));
            assert!(!chapters_at(width - 1., width));
        }
    }

    fn tree() -> Tree {
        let mut t = Tree::default();
        t.install(vec![
            (None, "A".into(), 0),
            (Some(2), "First".into(), 1),
            (Some(2), "Nested".into(), 1),
            (Some(5), "用户 Guide".into(), 3),
            (Some(6), "B".into(), 0),
            (Some(8), "Guide".into(), 1),
        ]);
        t
    }

    #[test]
    fn filtering_shows_only_matches_and_ancestors_without_changing_folds() {
        let mut t = tree();
        t.toggle(0);
        assert_eq!(t.visible, [0, 4, 5]);
        t.set_filter("  gUiDe ");
        assert_eq!(t.visible, [0, 2, 3, 4, 5]);
        assert_eq!(t.first_match(), Some(5));
        assert_eq!(t.folding(), None);
        t.set_filter("用户");
        assert_eq!(t.visible, [0, 2, 3]);
        t.set_filter("无匹配");
        assert!(t.visible.is_empty());
        t.set_filter("");
        assert_eq!(t.visible, [0, 4, 5]);
    }

    #[test]
    fn individual_and_bulk_folds_keep_child_state_and_ignore_leaves() {
        let mut t = tree();
        t.toggle(2);
        t.toggle(0);
        t.toggle(0);
        t.toggle(1);
        assert_eq!(t.visible, [0, 1, 2, 4, 5]);
        assert_eq!(t.selected(5), Some(2));
        t.toggle_all();
        assert_eq!(t.visible, [0, 4]);
        assert_eq!(t.folding(), Some(true));
        t.toggle_all();
        assert_eq!(t.visible.len(), 6);
        t.install(vec![(Some(0), "Leaf".into(), 0)]);
        assert_eq!(t.folding(), None);
    }
}
