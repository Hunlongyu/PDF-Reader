//! Native checks for the isolated two-sample tab-switch benchmark.
//! Direct assignments exercise rendering without sending any text.
use super::*;

#[derive(Default)]
pub(super) struct Probe {
    editors: Vec<(ElementRef, Memo<bool>)>,
    answers: usize,
}

impl Workspace {
    pub(super) fn observe_editor(self, editor: ElementRef, shown: Memo<bool>) {
        self.probe.with(|probe| {
            if let Some(probe) = probe {
                probe.editors.push((editor, shown));
            }
        });
    }

    pub(super) fn observe_answer(self) {
        self.probe.with(|probe| {
            if let Some(probe) = probe {
                probe.answers += 1;
            }
        });
    }
}

impl Ui {
    pub(in crate::shell) fn seed_switch_draft(self, tab: Tab) {
        let book = self.state.with_untracked(|s| s.active);
        let p = self.pro;
        p.probe.with(|probe| {
            probe.get_or_insert_default();
        });
        batch(|| {
            match tab {
                Tab::Chat => {
                    p.question.set(format!("chat draft {book}"));
                    p.turns.set(vec![Turn {
                        question: format!("Question {book}"),
                        answer: format!("**Answer** {book}"),
                        model: "Offline sample".into(),
                        account: String::new(),
                        excerpt: None,
                        sources: vec![],
                        skipped: None,
                    }]);
                }
                Tab::Translate => {
                    p.source.set(format!("translation draft {book}"));
                    p.translation.set(Some((
                        "Offline sample".into(),
                        format!("Translation {book}"),
                    )));
                }
                _ => unreachable!(),
            }
            self.show_tool(tab);
        });
    }

    pub(in crate::shell) fn verify_switch_draft(self, step: u64) {
        let book = step % 2;
        let expected = match step {
            0 => None,
            1 | 3..=6 => Some(Tab::Chat),
            _ => Some(Tab::Translate),
        };
        assert_eq!(self.state.with_untracked(|s| s.active) as u64, book);
        assert_eq!(self.panel.active(), expected);
        assert_eq!(
            self.state.with_untracked(|s| s.panel_width > 0),
            expected.is_some()
        );
        let chat = book == 1 || step >= 4;
        let translation = book == 0 && step >= 2 || step >= 7;
        assert_eq!(
            self.pro.question.get_untracked(),
            if chat {
                format!("chat draft {book}")
            } else {
                String::new()
            }
        );
        assert_eq!(
            self.pro.source.get_untracked(),
            if translation {
                format!("translation draft {book}")
            } else {
                String::new()
            }
        );
        // Hidden editors must still have native nodes. A rebuild of just
        // the Markdown/translation body must fail the check too.
        let mounted = [0, 2, 4, 7].into_iter().filter(|&at| step >= at).count();
        self.pro.probe.with(|probe| {
            let probe = probe.as_ref().unwrap();
            assert_eq!(probe.editors.len(), mounted);
            assert_eq!(probe.answers, mounted);
            assert!(
                probe
                    .editors
                    .iter()
                    .all(|(editor, _)| editor.node().is_some())
            );
            assert_eq!(
                probe
                    .editors
                    .iter()
                    .filter(|(_, shown)| shown.get_untracked())
                    .count(),
                usize::from(expected.is_some())
            );
        });
    }
}
