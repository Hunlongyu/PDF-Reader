//! Split one page locally. Only the masked text leaves the reader, never the
//! glossary or the translations that will replace the numbered markers.
use sha2::{Digest, Sha256};
use std::{collections::HashMap, fmt::Write, sync::Arc};
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

const GLOSSARY: &str = "pro.book.glossary_error";
const TERM: &str = "pro.book.term_error";
const LIMIT: &str = "pro.error.limit";
const CHUNK: usize = 2_000;
// Reserve room for a few markers on long pages. An edited term near the
// beginning then needn't move every later cut and invalidate cached work.
const TARGET: usize = 1_900;
const PREFIX: &str = "[[T";
const MARKER_LEN: usize = "[[T0001]]".len();

// A prefix tree makes the longest match independent of glossary order and
// avoids trying every term at every character on long pages.
#[derive(Default)]
pub(super) struct Glossary {
    next: HashMap<char, Glossary>,
    target: Option<Arc<str>>,
}

pub(super) fn parse(input: &str) -> Result<Glossary, &'static str> {
    if input.len() > 64 * 1024 {
        return Err(LIMIT);
    }
    let mut terms = Glossary::default();
    let lines = input.trim_start_matches('\u{feff}').lines().map(str::trim);
    for (i, line) in lines.filter(|line| !line.is_empty()).enumerate() {
        let (source, target) = line.split_once('=').ok_or(GLOSSARY)?;
        let (source, target) = (source.trim(), target.trim());
        if i >= 512 || source.chars().count() > 256 || target.chars().count() > 256 {
            return Err(LIMIT);
        }
        if source.is_empty() || target.is_empty() || line.contains(char::is_control) {
            return Err(GLOSSARY);
        }
        let mut node = &mut terms;
        for c in source.chars() {
            node = node.next.entry(c).or_default();
        }
        if node.target.replace(Arc::from(target)).is_some() {
            return Err(GLOSSARY);
        }
    }
    Ok(terms)
}

// Avoid matching "art" in "part" or "artist". Han and kana terms can be
// adjacent to each other and to Latin acronyms without intervening spaces.
fn word(c: char) -> bool {
    let cjk = matches!(
        c as u32,
        0x3040..=0x30ff | 0x3400..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x3347f
    );
    c == '_' || c.is_alphanumeric() && !cjk
}

impl Glossary {
    fn at(&self, text: &str, start: usize) -> Option<(usize, &Arc<str>)> {
        let rest = &text[start..];
        if self.next.is_empty() || rest.starts_with(word) && text[..start].ends_with(word) {
            return None;
        }
        let mut node = self;
        let mut longest = None;
        for (i, c) in rest.char_indices() {
            let Some(child) = node.next.get(&c) else {
                break;
            };
            node = child;
            let end = start + i + c.len_utf8();
            if let Some(target) = &node.target
                && !(word(c) && text[end..].starts_with(word))
                && GraphemeCursor::new(end, text.len(), true)
                    .is_boundary(text, 0)
                    .unwrap_or(false)
            {
                longest = Some((end, target));
            }
            if node.next.is_empty() {
                break;
            }
        }
        longest
    }
}

pub(super) struct Segment {
    pub(super) original: String,
    masked: String,
    replacements: Vec<Arc<str>>,
    digest: [u8; 32],
}

struct Hit<'a> {
    start: usize,
    end: usize,
    target: &'a Arc<str>,
}

impl Segment {
    fn build(text: &str, hits: &[Hit<'_>]) -> Self {
        let mut hash = Sha256::new().chain_update(b"book-segment-v1");
        let mut field = |s: &[u8]| {
            hash.update((s.len() as u64).to_le_bytes());
            hash.update(s);
        };
        field(text.as_bytes());
        let mut masked = String::new();
        let mut replacements = Vec::new();
        if !hits.is_empty() {
            let mut cursor = 0;
            for hit in hits {
                // A hard cut inside a word may exclude a match at one edge
                // but leave the same word protected at the other edge.
                field(&(hit.start as u64).to_le_bytes());
                field(&text.as_bytes()[hit.start..hit.end]);
                field(hit.target.as_bytes());
                escape(&text[cursor..hit.start], &mut masked, &mut replacements);
                replacements.push(Arc::clone(hit.target));
                write!(masked, "[[T{:04}]]", replacements.len()).unwrap();
                cursor = hit.end;
            }
            escape(&text[cursor..], &mut masked, &mut replacements);
        }
        Self {
            original: text.to_owned(),
            masked,
            replacements,
            digest: hash.finalize().into(),
        }
    }

    pub(super) fn digest(&self) -> [u8; 32] {
        self.digest
    }

    pub(super) fn request(&self) -> &str {
        if self.replacements.is_empty() {
            &self.original
        } else {
            &self.masked
        }
    }

    pub(super) fn restore(&self, mut reply: &str) -> Result<String, &'static str> {
        if self.replacements.is_empty() {
            return Ok(reply.to_owned());
        }
        // Translation may reorder terms. Require each occurrence exactly once
        // and never rescan a replacement as if it were part of the response.
        let mut seen = vec![false; self.replacements.len()];
        let mut out = String::with_capacity(reply.len());
        while let Some(i) = reply.find(PREFIX) {
            let n = number(&reply[i..]).ok_or(TERM)?;
            if n == 0 || n > seen.len() || seen[n - 1] {
                return Err(TERM);
            }
            seen[n - 1] = true;
            out.push_str(&reply[..i]);
            out.push_str(&self.replacements[n - 1]);
            reply = &reply[i + MARKER_LEN..];
        }
        if !seen.into_iter().all(|v| v) {
            return Err(TERM);
        }
        out.push_str(reply);
        Ok(out)
    }
}

fn number(text: &str) -> Option<usize> {
    let digits = text
        .get(..MARKER_LEN)?
        .strip_prefix(PREFIX)?
        .strip_suffix("]]")?;
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

// A literal marker in the PDF must not alias a protected term.
fn escape(mut text: &str, masked: &mut String, replacements: &mut Vec<Arc<str>>) {
    while let Some(i) = text.find(PREFIX) {
        masked.push_str(&text[..i]);
        let len = if number(&text[i..]).is_some() {
            MARKER_LEN
        } else {
            PREFIX.len()
        };
        replacements.push(Arc::from(&text[i..i + len]));
        write!(masked, "[[T{:04}]]", replacements.len()).unwrap();
        text = &text[i + len..];
    }
    masked.push_str(text);
}

pub(super) fn split(text: &str, terms: &Glossary) -> Result<Vec<Segment>, &'static str> {
    if text.len() > 4 * 1024 * 1024 {
        return Err(LIMIT);
    }
    let mut segments = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let mut hits = Vec::new();
        let mut end = start;
        let mut used = 0;
        let mut chars = 0;
        let mut cuts = [0; 4];
        while end < text.len() {
            let rest = &text[end..];
            let hit = terms.at(text, end);
            let unit = if let Some((next, _)) = hit {
                &text[end..next]
            } else {
                rest.graphemes(true).next().unwrap()
            };
            let count = unit.chars().count();
            let cost = if hit.is_some() {
                count.max(MARKER_LEN)
            } else if rest.starts_with(PREFIX) {
                count + MARKER_LEN - PREFIX.len()
            } else {
                count
            };
            if used + cost > CHUNK {
                break;
            }
            used += cost;
            chars += count;
            if let Some((next, target)) = hit {
                hits.push(Hit {
                    start: end - start,
                    end: next - start,
                    target,
                });
            }
            end += unit.len();
            // Pack short paragraphs together. Prefer a line break, then a
            // sentence or word boundary, without generating tiny requests.
            if chars <= TARGET {
                cuts[3] = end;
            }
            if (CHUNK / 2..=TARGET).contains(&chars) {
                if unit.ends_with(['\r', '\n', '\u{2028}', '\u{2029}']) {
                    cuts[0] = end;
                } else if unit.ends_with(['。', '！', '？', '!', '?'])
                    || unit.ends_with('.') && text[end..].starts_with(char::is_whitespace)
                {
                    cuts[1] = end;
                } else if unit.ends_with(char::is_whitespace) {
                    cuts[2] = end;
                }
            }
        }
        if end == start {
            return Err(LIMIT);
        }
        if end < text.len() {
            end = cuts.into_iter().find(|&cut| cut != 0).unwrap_or(end);
            hits.retain(|hit| hit.end <= end - start);
        }
        let part = &text[start..end];
        if !part.trim().is_empty() {
            if segments.len() >= 2048 {
                return Err(LIMIT);
            }
            segments.push(Segment::build(part, &hits));
        }
        start = end;
    }
    Ok(segments)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(text: &str, glossary: &str) -> Segment {
        let mut parts = split(text, &parse(glossary).unwrap()).unwrap();
        assert_eq!(parts.len(), 1);
        parts.pop().unwrap()
    }

    #[test]
    fn invalid_or_duplicate_entries_are_never_silently_skipped() {
        for bad in [
            "term",
            " =value",
            "key = ",
            "x=y\nx = z",
            "x=y\ninvalid",
            "x=\0",
        ] {
            assert!(matches!(parse(bad), Err(GLOSSARY)), "{bad:?}");
        }
        assert!(matches!(
            parse(&format!("{}=x", "字".repeat(257))),
            Err(LIMIT)
        ));
        assert!(parse(&format!("{}=x", "字".repeat(256))).is_ok());
        assert!(split(" \r\n ", &parse("").unwrap()).unwrap().is_empty());
    }

    #[test]
    fn longest_exact_match_preserves_word_boundaries_and_allows_reordering() {
        let glossary =
            "\u{feff} 星河 = 银河 \r\n\r\n 星河漫游 = Book \r\n art = 艺术 \nAI=人工智能";
        let s = one("星河漫游与星河，AI技术 art part artist Art", glossary);
        assert_eq!(
            s.request(),
            "[[T0001]]与[[T0002]]，[[T0003]]技术 [[T0004]] part artist Art"
        );
        assert_eq!(
            s.restore("[[T0002]] and [[T0001]] / [[T0004]] [[T0003]]")
                .unwrap(),
            "银河 and Book / 艺术 人工智能"
        );
    }

    #[test]
    fn reject_lost_corrupt_duplicated_or_invented_terms() {
        let s = one("water and water", "water=水");
        for bad in [
            "water",
            "[[T0001]]",
            "[[T0001]][[T0001]][[T0002]]",
            "[[T0001]][[T0002]][[T0003]]",
            "[[T0000]][[T0002]]",
            "[[T0001]][[T+002]]",
            "[[T0001]][[T0002]",
            "[[T0001]][[T0中文]]",
        ] {
            assert_eq!(s.restore(bad), Err(TERM), "{bad}");
        }
        assert_eq!(s.restore(s.request()).unwrap(), "水 and 水");
    }

    #[test]
    fn literal_markers_in_either_language_are_not_interpreted_as_terms() {
        let s = one("code [[T0002]] and book", "book=title [[T0002]]");
        assert_eq!(s.request(), "code [[T0001]] and [[T0002]]");
        assert_eq!(
            s.restore(s.request()).unwrap(),
            "code [[T0002]] and title [[T0002]]"
        );
        let plain = one("[[T0001]]", "book=title");
        assert_eq!(plain.request(), plain.original);
        assert_eq!(plain.restore(plain.request()).unwrap(), plain.original);
    }

    #[test]
    fn only_applicable_mappings_affect_the_digest() {
        let s = one("the book", "book=书\npen=笔");
        assert_eq!(s.digest(), one("the book", "pen=钢笔\nbook=书").digest());
        assert_eq!(s.digest(), one("the book", "book=书").digest());
        assert_ne!(s.digest(), one("the book", "book=书本").digest());
        assert_ne!(s.digest(), one("a book", "book=书").digest());
        assert_ne!(s.digest(), one("the book", "").digest());
        assert_eq!(
            one("art", "").digest(),
            one("art", "artist=艺术家").digest()
        );
    }

    #[test]
    fn long_pages_pack_short_lines_and_prefer_natural_breaks() {
        let terms = parse("").unwrap();
        let text = "短行\r\n".repeat(25_000);
        let parts = split(&text, &terms).unwrap();
        assert_eq!(parts.len(), 53);
        assert_eq!(parts.iter().map(Segment::request).collect::<String>(), text);
        assert_eq!(one(&"月".repeat(CHUNK), "").original.chars().count(), CHUNK);
        for delimiter in ["\r\n", "。", ". ", " "] {
            let head = "文".repeat(1_500) + delimiter;
            let text = head.clone() + &"后".repeat(1_500);
            let parts = split(&text, &terms).unwrap();
            assert_eq!(parts.len(), 2);
            assert_eq!(parts[0].original.trim_end(), head.trim_end());
            assert_eq!(parts.iter().map(Segment::request).collect::<String>(), text);
        }
    }

    #[test]
    fn adding_a_term_on_a_long_page_keeps_unaffected_segments_cacheable() {
        let text = format!("星河{}", "月".repeat(8_000));
        let before = split(&text, &parse("").unwrap()).unwrap();
        let after = split(&text, &parse("星河=galaxy").unwrap()).unwrap();
        assert_eq!(before.len(), after.len());
        assert_ne!(before[0].digest(), after[0].digest());
        for (a, b) in before[1..].iter().zip(&after[1..]) {
            assert_eq!(a.digest(), b.digest());
        }
    }

    #[test]
    fn hard_breaks_do_not_split_terms_or_graphemes_or_exceed_the_wire_budget() {
        let terms = parse("星河漫游=book\n星=star\n👩=woman\na=letter").unwrap();
        let head = "月".repeat(TARGET - 1);
        for tail in ["星河漫游", "👩‍🚀", "a\u{301}"] {
            let tail = format!("{tail}{}", "月".repeat(200));
            let text = format!("{head}{tail}");
            let parts = split(&text, &terms).unwrap();
            assert_eq!(parts[0].original, head);
            assert_eq!(parts[1].original, tail);
            assert_eq!(
                parts[1].restore(parts[1].request()).unwrap(),
                tail.replace("星河漫游", "book")
            );
        }
        let parts = split(&"星".repeat(2_000), &terms).unwrap();
        assert!(parts.iter().all(|s| s.request().chars().count() <= CHUNK));
        let restored = parts
            .iter()
            .map(|s| s.restore(s.request()).unwrap())
            .collect::<String>();
        assert_eq!(restored, "star".repeat(2_000));
    }
}
