//! In-memory positions for one open PDF. None in the transcript means
//! following the latest answer, distinct from reading at the very top.
use super::*;
use std::cell::Cell;

#[derive(Clone, Copy, Default)]
pub(super) struct Offsets {
    chat: Option<f32>,
    translation: f32,
    pub(super) question: Editor,
    pub(super) pages: Editor,
    pub(super) source: Editor,
    pub(super) ocr: Editor,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Editor {
    selection: Option<(u32, u32)>,
    y: Option<f32>,
}

impl Offsets {
    pub(super) fn clear_chat(&mut self) {
        self.chat = None;
        self.question = Editor::default();
        self.pages = Editor::default();
    }

    // A growing answer changes the extent before the scroll command takes
    // effect. Only an offset change at a stable extent can detach the reader.
    fn follow(&mut self, resized: bool, y: f32, limit: f32) -> bool {
        let y = y.clamp(0., limit);
        let at_end = limit - y <= 2.;
        if resized {
            return self.chat.is_none() && !at_end;
        }
        self.chat = (!at_end).then_some(y);
        false
    }
}

fn top(y: f32) -> Point<Points> {
    point(px(0.), px(y))
}

impl Workspace {
    pub(super) fn transcript(self, shown: Memo<bool>) -> Scroll {
        let node = element_ref();
        let previous = Cell::new(None);
        watch_scroll(
            move || node.node(),
            move |e| {
                if e.size.height.0 <= 0. || !shown.get_untracked() {
                    return;
                }
                let limit = (e.content_size.height.0 - e.size.height.0).max(0.);
                let resized = previous.replace(Some(limit)) != Some(limit);
                if self
                    .offsets
                    .with(|o| o.follow(resized, e.offset.y.0, limit))
                {
                    node.scroll_to_end(false);
                }
            },
        );
        // Returning to a mounted conversation, even one still generating,
        // isn't a new request. A fresh send explicitly resumes following.
        let was_busy = Cell::new(self.chat.busy.get_untracked());
        effect(move || {
            if !shown.get() {
                return;
            }
            let busy = self.chat.busy.get();
            if !was_busy.replace(busy) && busy {
                self.offsets.with(|o| o.chat = None);
                node.scroll_to_end(false);
            }
        });
        scroll()
            .wheel_momentum(true)
            .element_ref(&node)
            .content_offset(top(self.offsets.get().chat.unwrap_or_default()))
    }

    pub(super) fn translation_scroll(self, shown: Memo<bool>) -> Scroll {
        scroll()
            .wheel_momentum(true)
            .content_offset(top(self.offsets.get().translation))
            .on_scroll(move |e: &ScrollEvent| {
                if shown.get_untracked() {
                    self.offsets.with(|o| o.translation = e.offset.y.0.max(0.));
                }
            })
    }

    pub(super) fn editor(
        self,
        value: Signal<String>,
        node: ElementRef,
        field: fn(&mut Offsets) -> &mut Editor,
    ) -> Input {
        // The OCR editor is short-lived and has no retained panel context.
        let panel = use_context::<view::PanelVisible>();
        let active = move || panel.is_none_or(|p| p.0.get_untracked());
        let value = panel.map_or(value, |p| view::held(p.0, value));
        let saved = self.offsets.with(|o| *field(o));
        let mut input =
            input()
                .element_ref(&node)
                .value(value)
                .on_selection_change(move |s: &Selection| {
                    if active() {
                        self.offsets
                            .with(|o| field(o).selection = Some((s.start, s.end)));
                    }
                });
        // NSH uses UTF-16 offsets. The value might have been replaced while
        // the editor was closed, e.g. by an OCR request or a completed chat.
        if let Some(range) = saved.selection
            && value.with_untracked(|s| range.0.max(range.1) <= input_end(s))
        {
            input = input.selected_range(range);
        }
        // A multiline Input scrolls its own native text, independently of
        // the outer panel. Apply the offset once after its selection lands.
        let initial = Cell::new(saved.y);
        watch_scroll(
            move || node.node(),
            move |e| {
                if e.size.height.0 <= 0. || !active() || self.restoring.get_untracked() {
                    return;
                }
                let limit = (e.content_size.height.0 - e.size.height.0).max(0.);
                let mut y = e.offset.y.0.clamp(0., limit);
                if let Some(saved) = initial.take() {
                    y = saved.min(limit);
                    if (e.offset.y.0 - y).abs() > 0.5 {
                        node.scroll_to(top(y), false);
                    }
                }
                self.offsets.with(|o| field(o).y = Some(y));
            },
        );
        input
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn returning_to_old_messages_does_not_snap_to_the_end() {
        let mut positions = Offsets::default();
        assert!(positions.follow(true, 0., 300.));
        assert!(!positions.follow(false, 300., 300.));
        assert!(!positions.follow(false, 0., 300.));
        assert_eq!(positions.chat, Some(0.));
        assert!(!positions.follow(true, 0., 480.));
        positions.follow(false, 132., 480.);
        let mut other = Offsets::default();
        assert!(other.follow(true, 0., 220.));
        assert!(!positions.follow(true, 0., 480.));
        assert_eq!(positions.chat, Some(132.));
        positions.follow(false, 479., 480.);
        assert!(positions.follow(true, 479., 500.));
    }

    #[test]
    fn clear_chat_keeps_only_unrelated_editor_positions() {
        let editor = Editor {
            selection: Some((1, 3)),
            y: Some(32.),
        };
        let mut positions = Offsets {
            chat: Some(0.),
            translation: 40.,
            question: editor,
            pages: editor,
            source: editor,
            ocr: editor,
        };
        positions.clear_chat();
        assert!(positions.chat.is_none());
        assert!(positions.question.selection.is_none());
        assert!(positions.pages.selection.is_none());
        assert_eq!(positions.translation, 40.);
        assert_eq!(positions.source.selection, Some((1, 3)));
        assert_eq!(positions.ocr.y, Some(32.));
    }
}
