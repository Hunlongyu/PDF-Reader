//! Selection mapping is local and conservative. Use only verified alignments or
//! an unchanged, unambiguous term (e.g. a model number) in both paragraphs.
use super::*;
use pro_service::unique_phrase;
use std::ops::Range;

#[derive(Default, Clone, PartialEq)]
pub(super) struct Mark {
    indices: Vec<usize>,
    text: String,
}

#[derive(Clone, PartialEq)]
pub(super) enum Highlight {
    None,
    Paragraph,
    Term(Range<usize>),
}

fn counterpart(
    from: &str,
    to: &str,
    pairs: &[(String, String)],
    reverse: bool,
    selected: &str,
) -> Option<Range<usize>> {
    let term = selected.trim();
    unique_phrase(from, term)?;
    let mapped = pairs.iter().find_map(|(a, b)| {
        let (input, output) = if reverse { (b, a) } else { (a, b) };
        (input == term).then_some(output.as_str())
    });
    unique_phrase(to, mapped.unwrap_or(term))
}

impl Parallel {
    pub(super) fn reset_selection(self) {
        self.reverse.set(false);
        self.mark.set(Mark::default());
        self.selected.replace(None);
    }

    pub(super) fn highlight(self, book: Book, index: usize, answer: Option<&str>) -> Highlight {
        self.mark.with(|mark| {
            if !mark.indices.contains(&index) {
                return Highlight::None;
            }
            if mark.indices.len() == 1
                && !mark.text.is_empty()
                && let Some(target) = answer
                && let Some(page) = self.current.get_untracked()
                && let Some(row) = page.rows.get(index)
                && let Some(range) = book.memory.with(|m| {
                    counterpart(
                        &row.source.text,
                        target,
                        m.pairs(&row.key),
                        false,
                        &mark.text,
                    )
                })
            {
                return Highlight::Term(range);
            }
            Highlight::Paragraph
        })
    }
}

impl Ui {
    pub(in crate::shell) fn parallel_selection(self, data: &Value) {
        let s = self.pro.book.parallel;
        if !s.split.get_untracked() {
            return;
        }
        let Some(page) = s.current.get_untracked().filter(|p| {
            data["id"].as_u64() == Some(p.id) && data["page"].as_u64() == Some(p.number as u64)
        }) else {
            return;
        };
        let Ok(indices) = Vec::<usize>::deserialize(&data["indices"]) else {
            return;
        };
        if indices.iter().any(|&i| i >= page.rows.len()) {
            return;
        }
        s.selected.replace(None);
        s.reverse.set(false);
        s.mark.set(Mark {
            indices,
            text: data["text"].as_str().unwrap_or_default().to_owned(),
        });
    }

    pub(super) fn translated_selection(self, id: u64, index: usize, e: &TextSelectionEvent) {
        let book = self.pro.book;
        let s = book.parallel;
        if !s.split.get_untracked() {
            return;
        }
        let Some(page) = s.current.get_untracked().filter(|p| p.id == id) else {
            return;
        };
        if e.text.trim().is_empty() {
            if s.selected.get() == Some(index) {
                s.selected.replace(None);
                self.viewport.command("parallelMark", json!([id, []]));
            }
            return;
        }
        let Some(row) = page.rows.get(index) else {
            return;
        };
        let Some(answer) = book.memory.with(|m| m.answer(&row.key)) else {
            return;
        };
        if s.selected.replace(Some(index)) == Some(index) && e.dragging {
            return;
        }
        // Hide the previous highlight without replacing the text node
        // underneath the user's pointer, even on the very same line.
        s.reverse.set(true);
        let source = &row.source.text;
        let range = if e.dragging {
            None
        } else {
            book.memory
                .with(|m| counterpart(&answer, source, m.pairs(&row.key), true, &e.text))
        };
        let phrase = range.map(|r| &source[r]);
        if !e.dragging && s.position.get_untracked().index != index {
            self.viewport
                .command("parallelScroll", json!([id, index, true]));
        }
        self.viewport
            .command("parallelMark", json!([id, [index], phrase]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_map_both_ways_even_when_sentence_order_changes() {
        let pairs = [("valley".into(), "山谷".into())];
        let (a, b) = ("A valley below.", "下面是山谷。");
        assert_eq!(
            &b[counterpart(a, b, &pairs, false, " valley ").unwrap()],
            "山谷"
        );
        assert_eq!(
            &a[counterpart(b, a, &pairs, true, "山谷").unwrap()],
            "valley"
        );
        assert_eq!(counterpart(a, b, &pairs, false, "below"), None);
        assert_eq!(counterpart(a, b, &pairs, false, "vall"), None);
    }

    #[test]
    fn shared_identifiers_need_no_alignment_but_ambiguous_substrings_do() {
        assert_eq!(
            counterpart("ID R42", "型号 R42", &[], false, "R42"),
            Some(7..10)
        );
        for (a, b) in [("ID 42", "142"), ("42 42", "42"), ("42", "42, 42")] {
            assert_eq!(counterpart(a, b, &[], false, "42"), None);
        }
    }
}
