//! Geometry belongs to the open tab. A query or citation additionally belongs
//! to a particular PDF and must wait for the renderer to verify its contents.
use super::*;

pub(super) struct SavedPanel {
    panel: Panel,
    compact: Side,
    width: f32,
    content: Option<Box<Content>>,
}

struct Content {
    id: [u8; 32],
    query: String,
    options: crate::protocol::FindOptions,
    origin: usize,
    position: Option<results::ResultsPosition>,
    #[cfg(feature = "pro")]
    passage: Option<(usize, Vec<Rect>)>,
}

impl SavedPanel {
    pub(super) fn tool_visible(&self) -> bool {
        self.panel == Panel::Tool
    }

    fn new(panel: Panel, compact: Side, width: f32) -> Self {
        Self {
            panel,
            compact,
            width,
            content: None,
        }
    }

    fn remember(&mut self, id: Option<[u8; 32]>, search: &Search, _selection: &Selection) {
        // A → B → A → B can happen before the second Open or Identify
        // completes. Leave the last verified snapshot intact in that case.
        let Some(id) = id else { return };
        #[cfg(feature = "pro")]
        let has_passage = _selection.passage.is_some();
        #[cfg(not(feature = "pro"))]
        let has_passage = false;
        self.content = (!search.query.is_empty() || has_passage).then(|| {
            Box::new(Content {
                id,
                query: search.query.clone(),
                options: search.options,
                origin: search.origin,
                position: search.position(),
                #[cfg(feature = "pro")]
                passage: _selection.passage.clone(),
            })
        });
    }

    fn verified(&mut self, id: Option<[u8; 32]>) -> Option<Box<Content>> {
        self.content.take().filter(|saved| Some(saved.id) == id)
    }
}

impl Tabs {
    fn panel_geometry(&self, default: f32) -> (Panel, Side, f32) {
        self.current()
            .and_then(|tab| tab.right.as_ref())
            .map_or((Panel::Closed, Side::Right, default), |saved| {
                (saved.panel, saved.compact, saved.width)
            })
    }

    #[cfg(feature = "pro")]
    pub(super) fn disable_saved_ocr(&mut self) {
        for tab in self.slots.iter_mut().flatten() {
            if let Some(saved) = tab.right.as_mut().and_then(|s| s.content.as_mut()) {
                saved.options.ocr = false;
            }
        }
    }

    #[cfg(feature = "pro")]
    fn discard_citations(&mut self, only: Option<[u8; 32]>) {
        for tab in self.slots.iter_mut().flatten() {
            if let Some(content) = tab.right.as_mut().and_then(|s| s.content.as_mut())
                && only.is_none_or(|id| id == content.id)
            {
                content.passage = None;
            }
        }
    }
}

impl Reader {
    pub(super) fn remember_panel(&mut self) {
        let Some(tab) = self.tabs.current_mut() else {
            return;
        };
        if self.layout.is_none() && tab.right.is_none() && self.panel == Panel::Closed {
            return;
        }
        let saved = tab.right.get_or_insert_with(|| {
            SavedPanel::new(self.panel, self.compact_side, self.preferred_panel)
        });
        saved.panel = self.panel;
        saved.compact = self.compact_side;
        saved.width = self.preferred_panel;
        saved.remember(self.identity.id, &self.search, &self.selection);
    }

    pub(super) fn restore_panel(&mut self) {
        (self.panel, self.compact_side, self.preferred_panel) =
            self.tabs.panel_geometry(self.default_panel);
    }

    pub(super) fn restore_panel_content(&mut self, id: Option<[u8; 32]>) {
        let Some(saved) = self
            .tabs
            .current_mut()
            .and_then(|tab| tab.right.as_mut())
            .and_then(|panel| panel.verified(id))
        else {
            return;
        };
        if !saved.query.is_empty() {
            self.find(&saved.query, saved.options, Some(saved.origin));
            self.search.resume = saved.position;
        }
        #[cfg(feature = "pro")]
        if let Some((page, rects)) = saved.passage
            && self.layout.as_ref().is_some_and(|l| page < l.pages.len())
        {
            // Restore the tint alone. The user may have scrolled away from
            // this citation; another jump would also pollute navigation history.
            self.selection.passage = Some((page, rects));
        }
    }

    pub(super) fn forget_panel_content(&mut self) {
        if let Some(saved) = self.tabs.current_mut().and_then(|tab| tab.right.as_mut()) {
            saved.content = None;
        }
    }

    #[cfg(feature = "pro")]
    pub(super) fn clear_passage(&mut self) {
        self.selection.passage = None;
        if let Some(saved) = self
            .tabs
            .current_mut()
            .and_then(|tab| tab.right.as_mut())
            .and_then(|panel| panel.content.as_mut())
        {
            saved.passage = None;
        }
    }

    #[cfg(feature = "pro")]
    pub(super) fn clear_chat_passages(&mut self, all: bool) {
        self.clear_passage();
        if all || self.identity.id.is_some() {
            self.tabs
                .discard_citations(if all { None } else { self.identity.id });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query() -> Search {
        Search {
            query: "查找内容".into(),
            options: crate::protocol::FindOptions {
                whole_word: true,
                ..Default::default()
            },
            origin: 20,
            ..Default::default()
        }
    }

    #[test]
    fn each_open_document_owns_visibility_compact_side_and_unclamped_width() {
        let mut tabs = Tabs::default();
        let mut a = tabs.new_file("a.pdf".into());
        a.right = Some(SavedPanel::new(Panel::Tool, Side::Left, 480.));
        tabs.open(a);
        tabs.open(tabs.new_file("b.pdf".into()));
        assert_eq!(
            tabs.panel_geometry(300.),
            (Panel::Closed, Side::Right, 300.)
        );
        tabs.current_mut().unwrap().right = Some(SavedPanel::new(Panel::Search, Side::Right, 255.));
        assert!(tabs.activate(0));
        assert!(tabs.move_to(0, 1));
        assert_eq!(tabs.panel_geometry(300.), (Panel::Tool, Side::Left, 480.));
        assert!(tabs.home());
        assert_eq!(
            tabs.panel_geometry(300.),
            (Panel::Closed, Side::Right, 300.)
        );
        tabs.close(tabs.active);
        assert_eq!(tabs.panel_geometry(300.), (Panel::Tool, Side::Left, 480.));
        assert!(tabs.activate(0));
        assert_eq!(
            tabs.panel_geometry(300.),
            (Panel::Search, Side::Right, 255.)
        );
    }

    #[test]
    fn reopening_a_closed_document_never_restores_a_hidden_search() {
        let mut tabs = Tabs::default();
        let mut a = tabs.new_file("a.pdf".into());
        let mut panel = SavedPanel::new(Panel::Closed, Side::Left, 480.);
        panel.remember(Some([1; 32]), &query(), &Selection::default());
        a.right = Some(panel);
        tabs.open(a);
        tabs.close(0);
        let reopened = tabs.closed.pop().unwrap();
        assert!(reopened.right.is_none());
        tabs.open(reopened);
        assert_eq!(
            tabs.panel_geometry(300.),
            (Panel::Closed, Side::Right, 300.)
        );
    }

    #[test]
    fn switching_while_identifying_keeps_the_last_verified_search() {
        let mut panel = SavedPanel::new(Panel::Search, Side::Right, 280.);
        let id = Some([7; 32]);
        panel.remember(id, &query(), &Selection::default());
        panel.remember(None, &Search::default(), &Selection::default());
        let saved = panel.verified(id).unwrap();
        assert_eq!(saved.query, query().query);
        assert!(saved.options.whole_word);
        assert_eq!(saved.origin, 20);
        assert!(panel.verified(id).is_none());
    }

    #[test]
    fn changed_or_unverifiable_content_drops_private_state() {
        for other in [Some([8; 32]), None] {
            let mut panel = SavedPanel::new(Panel::Tool, Side::Right, 340.);
            let id = Some([7; 32]);
            panel.remember(id, &query(), &Selection::default());
            assert!(panel.verified(other).is_none());
            assert!(panel.verified(id).is_none());
        }
    }

    #[cfg(feature = "pro")]
    #[test]
    fn changing_ocr_model_preserves_the_query_but_stops_scan_search() {
        let mut tabs = Tabs::default();
        let mut tab = tabs.new_file("scan.pdf".into());
        let mut panel = SavedPanel::new(Panel::Search, Side::Right, 300.);
        let mut search = query();
        search.options.ocr = true;
        panel.remember(Some([3; 32]), &search, &Selection::default());
        tab.right = Some(panel);
        tabs.open(tab);
        tabs.disable_saved_ocr();
        let saved = tabs
            .current()
            .unwrap()
            .right
            .as_ref()
            .unwrap()
            .content
            .as_ref()
            .unwrap();
        assert!(!saved.options.ocr);
        assert!(saved.options.whole_word);
        assert_eq!(saved.query, search.query);
    }

    #[cfg(feature = "pro")]
    #[test]
    fn restoring_a_citation_keeps_only_its_geometry() {
        let mut panel = SavedPanel::new(Panel::Tool, Side::Right, 340.);
        let id = Some([7; 32]);
        let mut selection = Selection::default();
        selection.passage = Some((12, vec![(0.1, 0.2, 0.3, 0.01), (0.1, 0.21, 0.3, 0.01)]));
        panel.remember(id, &Search::default(), &selection);
        let saved = panel.verified(id).unwrap();
        assert_eq!(saved.passage, selection.passage);
        assert!(saved.query.is_empty());
    }

    #[cfg(feature = "pro")]
    #[test]
    fn clearing_chat_history_also_drops_suspended_citations_but_keeps_search() {
        let mut tabs = Tabs::default();
        let mut selection = Selection::default();
        selection.passage = Some((4, vec![(0.1, 0.2, 0.3, 0.04)]));
        for n in [1, 2] {
            let mut tab = tabs.new_file(format!("{n}.pdf").into());
            let mut panel = SavedPanel::new(Panel::Tool, Side::Right, 340.);
            panel.remember(Some([n; 32]), &query(), &selection);
            tab.right = Some(panel);
            tabs.open(tab);
        }
        let saved = |tabs: &Tabs| {
            tabs.slots
                .iter()
                .flatten()
                .filter_map(|tab| tab.right.as_ref()?.content.as_ref())
                .map(|s| (s.passage.is_some(), !s.query.is_empty()))
                .collect::<Vec<_>>()
        };
        tabs.discard_citations(Some([1; 32]));
        assert_eq!(saved(&tabs), [(false, true), (true, true)]);
        tabs.discard_citations(None);
        assert_eq!(saved(&tabs), [(false, true), (false, true)]);
    }
}
