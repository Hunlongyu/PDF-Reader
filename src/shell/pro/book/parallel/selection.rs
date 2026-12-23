//! Resolve both directions locally, using byte ranges in the actual text.
//! Never guess by relative position: translated clauses can change order.
use super::*;
use pro_service::unique_phrase;
use std::{collections::HashSet, ops::Range};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Default, Clone, PartialEq)]
pub(super) struct Mark {
    indices: Vec<usize>,
    text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Highlight {
    None,
    Marker,
    Paragraph,
    Term(Range<usize>),
}

fn trim(text: &str) -> &str {
    text.trim_matches(|c: char| {
        c.is_whitespace() || ".,!?;:，。！？；：、‘’“”「」『』()（）\"".contains(c)
    })
}

fn oriented((a, b): &(String, String), reverse: bool) -> (&str, &str) {
    if reverse { (b, a) } else { (a, b) }
}

fn without_article(text: &str) -> &str {
    match text.split_once(char::is_whitespace) {
        Some((a, word)) if ["a", "an", "the"].iter().any(|s| a.eq_ignore_ascii_case(s)) => {
            word.trim_start()
        }
        _ => text,
    }
}

// Accept adjacent pairs even in a different order, but never span an
// unmatched word on either side.
fn joined(text: &str, ranges: &mut [Range<usize>]) -> Option<Range<usize>> {
    ranges.sort_unstable_by_key(|r| r.start);
    let mut span = ranges.first()?.clone();
    for next in &ranges[1..] {
        if !text.get(span.end..next.start)?.trim().is_empty() {
            return None;
        }
        span.end = next.end;
    }
    Some(span)
}

struct Selection<'a> {
    page: &'a Page,
    index: usize,
    memory: &'a Memory,
    reverse: bool,
    from: &'a str,
    to: &'a str,
}

impl Selection<'_> {
    fn counterpart(&self, selected: &str, id: &Identity) -> Option<Range<usize>> {
        let (from, to) = (self.from, self.to);
        let term = trim(selected);
        unique_phrase(from, term)?;
        let pairs = self.memory.pairs(&self.page.rows[self.index].key);
        let mut hints = pairs.iter().map(|p| oriented(p, self.reverse));
        if let Some((_, value)) = hints.clone().find(|&(a, _)| a == term) {
            return unique_phrase(to, value);
        }
        if let Some(r) = unique_phrase(to, term) {
            return Some(r);
        }

        let mut source = Vec::new();
        let mut target = Vec::new();
        let mut enclosing = Vec::new();
        for (a, b) in hints.clone() {
            if let Some(span) = unique_phrase(term, a) {
                source.push(span);
                target.push(unique_phrase(to, b)?);
            } else if a.unicode_words().count() <= 6
                && b.unicode_words().count() <= 6
                && unique_phrase(a, term).is_some()
            {
                enclosing.push((a.chars().count(), a, b));
            }
        }
        if !source.is_empty() {
            let covered = &term[joined(term, &mut source)?];
            if covered == term || covered == without_article(term) {
                return joined(to, &mut target);
            }
        }
        // A selection inside a mapped idiom can use its smallest unambiguous
        // translation, but a sentence-sized pair is not a word alignment.
        enclosing.sort_unstable_by_key(|p| p.0);
        if let Some(&(size, input, value)) = enclosing.first() {
            if enclosing.get(1).is_some_and(|p| p.0 == size) {
                return None;
            }
            // Words outside a verified phrase cannot compete with words
            // inside it. Still require a unique hit for the PDF overlay.
            if let Some(r) = lexicon::counterpart(id, self.reverse, input, value, term)
                && let Some(narrow) = unique_phrase(to, &value[r])
            {
                return Some(narrow);
            }
            return unique_phrase(to, value).filter(|_| trim(value) != trim(to));
        }

        // Reuse verified terms only from this page, with its current language
        // and service. Two plausible meanings must not silently pick the first.
        let bare = without_article(term);
        if bare != term {
            unique_phrase(from, bare)?;
        }
        let mut shared = None;
        let mut seen = HashSet::new();
        for (a, b) in self
            .page
            .rows
            .iter()
            .flat_map(|r| {
                let pairs = self.memory.pairs(&r.key);
                if pairs.is_empty() || !seen.insert(r.key) {
                    &[]
                } else {
                    pairs
                }
            })
            .map(|p| oriented(p, self.reverse))
        {
            if a.eq_ignore_ascii_case(bare) && to.contains(b) {
                if shared.is_some_and(|old| old != b) {
                    return None;
                }
                shared = Some(b);
            }
        }
        let range = match shared {
            Some(value) => unique_phrase(to, value)?,
            None => lexicon::counterpart(id, self.reverse, from, to, bare)?,
        };
        // A local hint cannot claim a word assigned to a different phrase.
        if hints.any(|(_, b)| {
            unique_phrase(to, b).is_some_and(|r| r.start < range.end && range.start < r.end)
        }) {
            return None;
        }
        Some(range)
    }
}

impl Page {
    pub(super) fn selection(
        &self,
        memory: &Memory,
        index: usize,
        selected: &str,
        reverse: bool,
        id: &Identity,
    ) -> Highlight {
        let Some(row) = self.rows.get(index) else {
            return Highlight::None;
        };
        let Some(answer) = memory.answer(&row.key) else {
            return Highlight::None;
        };
        let original = row.source.text.as_str();
        let (from, to) = if reverse {
            (answer.as_ref(), original)
        } else {
            (original, answer.as_ref())
        };
        if selected.trim().is_empty() {
            return Highlight::Marker;
        }
        // Match the cleanup used to extract native and OCR passages.
        let cleaned;
        let selected = if reverse {
            selected
        } else {
            cleaned = crate::smart_copy::clean(selected);
            &cleaned
        };
        if trim(from) == trim(selected) {
            return Highlight::Paragraph;
        }
        Selection {
            page: self,
            index,
            memory,
            reverse,
            from,
            to,
        }
        .counterpart(selected, id)
        .map_or(Highlight::Marker, Highlight::Term)
    }
}

impl Parallel {
    pub(super) fn reset_selection(self) {
        self.reverse.set(false);
        self.mark.set(Mark::default());
        self.selected.replace(None);
    }

    pub(super) fn highlight(self, book: Book, index: usize) -> Highlight {
        self.mark.with(|mark| {
            if !mark.indices.contains(&index) {
                return Highlight::None;
            }
            if mark.indices.len() > 1 {
                return Highlight::Paragraph;
            }
            let (Some(page), Some(focus)) = (self.current.get_untracked(), self.focus.get()) else {
                return Highlight::None;
            };
            self.changes.get();
            book.memory
                .with(|m| page.selection(m, index, &mark.text, false, &focus.id))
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
        let Some(focus) = s.focus.get() else {
            return;
        };
        if s.selected.replace(Some(index)) == Some(index) && e.dragging {
            return;
        }
        // Hide the previous highlight without replacing the text node
        // underneath the user's pointer, even on the very same line.
        s.reverse.set(true);
        let source = &row.source.text;
        let highlight = if e.dragging {
            Highlight::Marker
        } else {
            book.memory
                .with(|m| page.selection(m, index, &e.text, true, &focus.id))
        };
        let (phrase, partial) = match highlight {
            Highlight::None => return,
            Highlight::Paragraph => (None, false),
            Highlight::Term(r) => (Some(&source[r]), true),
            Highlight::Marker => (None, true),
        };
        if !e.dragging && s.position.get_untracked().index != index {
            self.viewport
                .command("parallelScroll", json!([id, index, true]));
        }
        self.viewport
            .command("parallelMark", json!([id, [index], phrase, partial]));
    }
}
