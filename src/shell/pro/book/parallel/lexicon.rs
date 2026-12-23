//! Last resort for English/Chinese pages without usable alignment metadata.
//! Look up the actual English words in the paragraph in both directions.
//! A gloss is evidence only when it exists verbatim on the facing page.
use super::Identity;
use crate::pro_service::unique_phrase;
use std::{ops::Range, sync::LazyLock};
use unicode_segmentation::UnicodeSegmentation;

static WORDS: LazyLock<Vec<(&str, &str)>> = LazyLock::new(|| {
    include_str!("../../../../../assets/translation/en-zh.txt")
        .lines()
        .skip_while(|line| *line != "---")
        .skip(1)
        .filter_map(|line| line.split_once(' '))
        .collect()
});

fn glosses(word: &str) -> Option<&'static str> {
    let i = WORDS.binary_search_by_key(&word, |&(key, _)| key).ok()?;
    Some(WORDS[i].1)
}

fn lookup(word: &str) -> Option<&'static str> {
    if !(3..=26).contains(&word.len()) || !word.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let w = word.to_ascii_lowercase();
    // Always prefer a real entry, e.g. "woods" over "wood".
    glosses(&w).or_else(|| {
        if let Some(stem) = w.strip_suffix("ies") {
            return glosses(&format!("{stem}y"));
        }
        let stem = w.strip_suffix('s')?;
        if stem.ends_with(['s', 'u', 'i']) {
            return None;
        }
        glosses(stem).or_else(|| glosses(stem.strip_suffix('e')?))
    })
}

fn chinese(text: &str, glosses: &str) -> Option<Range<usize>> {
    let mut found: Option<Range<usize>> = None;
    for gloss in glosses
        .split_ascii_whitespace()
        .filter(|s| text.contains(s))
    {
        let next = unique_phrase(text, gloss)?;
        if let Some(old) = &found {
            // e.g. 文件 is also contained in 文件夹. Separate hits are ambiguous.
            if old.start <= next.start && next.end <= old.end {
                continue;
            }
            if old.start < next.start || next.end < old.end {
                return None;
            }
        }
        found = Some(next);
    }
    found
}

pub(super) fn counterpart(
    id: &Identity,
    reverse: bool,
    from: &str,
    to: &str,
    term: &str,
) -> Option<Range<usize>> {
    let english_first = match (id.from, id.to) {
        ("" | "EN", "ZH") => !reverse,
        ("" | "ZH", "EN") => reverse,
        _ => return None,
    };
    let (en, zh) = if english_first {
        (from, to)
    } else {
        (to, from)
    };
    if id.from.is_empty() && zh.chars().any(|c| matches!(c, '\u{3040}'..='\u{30ff}')) {
        return None;
    }
    let range = if english_first {
        chinese(zh, lookup(term)?)?
    } else {
        unique_phrase(zh, term)?
    };
    let gloss = &zh[range.clone()];
    let mut matches = en.unicode_word_indices().filter_map(|(start, word)| {
        let terms = lookup(word)?;
        terms
            .split_ascii_whitespace()
            .any(|g| g == gloss)
            .then_some((start, word, terms))
    });
    let (start, word, terms) = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    if english_first {
        (word == term).then_some(range)
    } else {
        (chinese(zh, terms)? == range).then_some(start..start + word.len())
    }
}
