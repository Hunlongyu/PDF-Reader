//! Local, document-scoped retrieval. A posting points to the original paragraph,
//! never a character offset in the cleaned, case-folded search string.
use crate::{
    ocr::Line,
    pdfium::Document,
    protocol::{
        MAX_PASSAGE_CHARS as MAX_CHARS, MAX_PASSAGE_RECTS as MAX_BOXES, Passage, PdfError, Rect,
    },
    smart_copy,
};
use std::collections::HashMap;

const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_RESULTS: usize = 6;

#[derive(Default)]
pub(super) struct Index {
    paragraphs: Vec<Paragraph>,
    postings: HashMap<Box<str>, Vec<u32>>,
    bytes: usize,
    full: bool,
}

struct Paragraph {
    page: usize,
    raw: String,
    rects: Vec<Rect>,
}

impl Paragraph {
    fn passage(&self) -> Passage {
        Passage {
            page: self.page,
            text: smart_copy::clean(&self.raw),
            rects: self.rects.clone(),
        }
    }

    // Only join adjacent rows with compatible line heights in one column.
    // Even when a rotated page has vertical rows, each individual row retains
    // the exact bounds supplied by PDFium instead of an inferred screen box.
    fn continues(&self, previous: Rect, text: &str, next: Rect) -> bool {
        let (x, y, w, h) = previous;
        let (left, top, width, height) = next;
        let gap = top + height * 0.5 - (y + h * 0.5);
        let rest = text.trim_start_matches(|c: char| c.is_ascii_digit());
        !self
            .raw
            .ends_with(['。', '！', '？', '.', '!', '?', '：', ':'])
            && !text.starts_with(['•', '●', '▪', '◦', '◆'])
            && !text.starts_with("- ")
            && (rest == text || !rest.starts_with(['.', '、', ')', '）']))
            && (0.55 * h..=2.25 * h).contains(&gap)
            && (height - h).abs() <= h * 0.35
            && (-3. * h..=0.8 * h).contains(&(left - x))
            && w >= 0.6 * width
    }
}

#[derive(Default)]
struct Page {
    paragraphs: Vec<Paragraph>,
    chars: usize,
    previous: Option<Rect>,
    unlocated: bool,
}

fn bounds(rects: &[Rect]) -> Rect {
    rects
        .iter()
        .copied()
        .reduce(|(x, y, w, h), (a, b, c, d)| {
            let (left, top) = (x.min(a), y.min(b));
            (
                left,
                top,
                (x + w).max(a + c) - left,
                (y + h).max(b + d) - top,
            )
        })
        .unwrap()
}

impl Page {
    fn native(doc: &Document<'_>, page: usize) -> Result<Self, PdfError> {
        let mut draft = Self::default();
        doc.index_rows(page, MAX_CHARS, |text, rects| draft.row(page, text, rects))?;
        Ok(draft)
    }

    fn from_lines(page: usize, lines: &[Line]) -> Self {
        let mut draft = Self::default();
        for line in lines {
            let mut text = line.text.as_str();
            let mut offset = 0;
            let measured = line.chars.len() > MAX_CHARS && line.chars.len() == text.chars().count();
            while !text.is_empty() {
                let end = text
                    .char_indices()
                    .nth(MAX_CHARS)
                    .map_or(text.len(), |(i, _)| i);
                let chunk = &text[..end];
                // Long OCR rows may span multiple passages. Prefer the
                // measured portion of the row when glyph boxes are available.
                let mut rect = line.rect;
                if measured {
                    let count = chunk.chars().count();
                    let boxes = &line.chars[offset..offset + count];
                    if boxes.iter().all(|r| r.2 > 0. && r.3 > 0.) {
                        rect = bounds(boxes);
                    }
                    offset += count;
                }
                draft.row(page, chunk, &[rect]);
                text = &text[end..];
            }
        }
        draft
    }

    fn row(&mut self, page: usize, text: &str, rects: &[Rect]) {
        let text = text.trim();
        // Do not send invisible text with no locatable source.
        if text.is_empty() || rects.is_empty() {
            self.unlocated |= !text.is_empty();
            self.previous = None;
            return;
        }
        let chars = text.chars().count();
        let next = bounds(rects);
        if let Some(previous) = self.previous.replace(next)
            && self.chars + 1 + chars <= MAX_CHARS
            && let Some(last) = self.paragraphs.last_mut()
            && last.rects.len() + rects.len() <= MAX_BOXES
            && last.continues(previous, text, next)
        {
            last.raw.push('\n');
            last.raw.push_str(text);
            last.rects.extend_from_slice(rects);
            self.chars += chars + 1;
            return;
        }
        self.chars = chars;
        // A PDF can emit a separate text object per glyph. Coalesce small
        // groups in reading order rather than sending thousands of rectangles.
        let rects = if rects.len() <= MAX_BOXES {
            rects.to_vec()
        } else {
            rects
                .chunks(rects.len().div_ceil(MAX_BOXES))
                .map(bounds)
                .collect()
        };
        self.paragraphs.push(Paragraph {
            page,
            raw: text.to_owned(),
            rects,
        });
    }
}

// A bilingual page needs all paragraphs in reading order, including
// repetitions. Consume the draft directly without building a postings map
// or retaining a second copy of the rectangles and text in the index.
pub(super) fn page_passages(
    doc: &Document<'_>,
    page: usize,
    layer: Option<&[Line]>,
) -> Result<Vec<Passage>, PdfError> {
    let draft = match layer {
        None => Page::native(doc, page)?,
        Some(lines) => {
            doc.check_copy_permission()?;
            if lines.len() > crate::pdfium::MAX_RECTS {
                return Err("pdf.selection_limit".into());
            }
            Page::from_lines(page, lines)
        }
    };
    passages(draft)
}

fn passages(draft: Page) -> Result<Vec<Passage>, PdfError> {
    if draft.unlocated {
        return Err("pdf.read_text".into());
    }
    let mut remaining = crate::pdfium::MAX_RECTS;
    draft
        .paragraphs
        .into_iter()
        .map(|paragraph| {
            remaining = remaining
                .checked_sub(paragraph.rects.len())
                .ok_or("pdf.selection_limit")?;
            let text = smart_copy::clean(&paragraph.raw);
            if text.trim().is_empty() {
                return Err("pdf.read_text".into());
            }
            Ok(Passage {
                page: paragraph.page,
                text,
                rects: paragraph.rects,
            })
        })
        .collect()
}

fn cjk(c: char) -> bool {
    matches!(c as u32, 0x3040..=0x30ff | 0x3400..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x3347f)
}

// Adjacent CJK pairs match words embedded in continuous text without a
// dictionary. Use whole words for Latin text and keep alphanumeric model IDs.
fn terms(text: &str) -> Vec<&str> {
    let mut result = Vec::new();
    let mut word = None;
    let mut prior = None;
    for (i, c) in text.char_indices().chain([(text.len(), ' ')]) {
        if !cjk(c) && c.is_alphanumeric() {
            word.get_or_insert(i);
        } else if let Some(first) = word.take() {
            result.push(&text[first..i]);
        }
        if cjk(c) {
            if let Some(first) = prior.replace(i) {
                result.push(&text[first..i + c.len_utf8()]);
            }
        } else {
            prior = None;
        }
    }
    result.sort_unstable();
    result.dedup();
    result
}

fn keywords(query: &mut String) -> Vec<&str> {
    // Remove whole question phrases *before* forming pairs: otherwise
    // "请问山谷在哪里" would search for spurious "问山" and "谷在" as well.
    for filler in [
        "请问",
        "告诉我",
        "这个",
        "怎么",
        "为什么",
        "什么",
        "是多少",
        "多少",
        "在哪里",
        "哪些",
        "如何",
        "本文",
        "文档中",
        "文档里",
        "文中",
        "一下",
    ] {
        if query.contains(filler) {
            *query = query.replace(filler, " ");
        }
    }
    const STOP: &str = "a an and are at be by can do does explain for from how i in is it of on or please tell the this to what when where which who why with";
    let mut words = terms(query);
    words.retain(|token| {
        !token.contains(['的', '了', '是', '吗', '呢', '请'])
            && !STOP.split_ascii_whitespace().any(|w| w == *token)
    });
    words
}

fn overview(query: &str) -> bool {
    let q = query.trim_end_matches(['。', '？', '?', '.', '！', '!']);
    matches!(
        q.trim_start_matches("请"),
        "总结"
            | "总结全文"
            | "总结文档"
            | "总结本文"
            | "概述全文"
            | "概述本文"
            | "提取要点"
            | "总结一下这份文档"
            | "总结一下全文"
            | "主要讲了什么"
            | "讲了什么"
            | "概述"
            | "概括"
            | "总结这几页"
            | "这几页讲了什么"
            | "这篇文档讲了什么"
            | "这份文档讲了什么"
            | "摘要"
            | "概括全文"
            | "summary"
            | "summarize"
            | "summarize the document"
            | "summarize this document"
            | "summarize this pdf"
    )
}

impl Index {
    pub(super) fn push(&mut self, doc: &Document<'_>, page: usize) -> Result<bool, PdfError> {
        let added = self.insert(Page::native(doc, page)?);
        if self.full() {
            return Err("pdf.selection_limit".into());
        }
        Ok(added)
    }

    pub(super) fn push_ocr(&mut self, page: usize, lines: &[Line]) -> bool {
        self.insert(Page::from_lines(page, lines))
    }

    pub(super) fn full(&self) -> bool {
        self.full
    }

    fn insert(&mut self, draft: Page) -> bool {
        let old = self.paragraphs.len();
        for paragraph in draft.paragraphs {
            let folded = smart_copy::clean(&paragraph.raw).to_lowercase();
            let tokens = terms(&folded);
            // Account for spare vector capacity, hash buckets, and small
            // allocations conservatively. Never insert a partial paragraph.
            let mut cost =
                160 + paragraph.raw.capacity() + paragraph.rects.capacity() * size_of::<Rect>();
            for &term in &tokens {
                cost += if self.postings.contains_key(term) {
                    12
                } else {
                    160 + term.len()
                };
            }
            if self.bytes + cost > MAX_BYTES || self.full {
                self.full = true;
                return false;
            }
            self.bytes += cost;
            let id = self.paragraphs.len() as u32;
            for term in tokens {
                if let Some(list) = self.postings.get_mut(term) {
                    list.push(id);
                } else {
                    self.postings.insert(term.into(), vec![id]);
                }
            }
            self.paragraphs.push(paragraph);
        }
        old != self.paragraphs.len()
    }

    pub(super) fn query(&self, question: &str) -> Vec<Passage> {
        let mut query = smart_copy::clean(question.trim()).to_lowercase();
        let n = self.paragraphs.len();
        if query.is_empty() || n == 0 {
            return vec![];
        }
        if overview(&query) {
            // Prefer substantive body paragraphs to running headers. Never
            // use document-wide excerpts for an unrelated, unanswered query.
            let count = n.min(MAX_RESULTS);
            return (0..count)
                .filter_map(|i| {
                    self.paragraphs[i * n / count..(i + 1) * n / count]
                        .iter()
                        .max_by_key(|p| p.raw.len())
                })
                .map(Paragraph::passage)
                .collect();
        }
        if query.chars().count() == 1 && query.starts_with(cjk) {
            return self
                .paragraphs
                .iter()
                .filter(|p| p.raw.contains(&query))
                .take(MAX_RESULTS)
                .map(Paragraph::passage)
                .collect();
        }
        let mut scores = vec![(0f32, 0usize); n];
        let mut words = keywords(&mut query);
        words.truncate(64);
        let min_hits = words.len().div_ceil(2).clamp(1, 3);
        for term in words {
            let Some(matches) = self.postings.get(term) else {
                continue;
            };
            let weight = 1. + ((n + 1) as f32 / (matches.len() + 1) as f32).ln();
            for &id in matches {
                let (score, hits) = &mut scores[id as usize];
                *score += weight;
                *hits += 1;
            }
        }
        let mut ranked: Vec<_> = scores
            .into_iter()
            .enumerate()
            .filter(|(_, (_, hits))| *hits >= min_hits)
            .map(|(id, (score, _))| (id, score))
            .collect();
        ranked.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        let mut selected: Vec<&Paragraph> = Vec::new();
        for (id, score) in &ranked {
            if *score < ranked[0].1 * 0.5 || selected.len() == MAX_RESULTS {
                break;
            }
            let paragraph = &self.paragraphs[*id];
            if !selected.iter().any(|p| p.raw == paragraph.raw) {
                selected.push(paragraph);
            }
        }
        selected.into_iter().map(Paragraph::passage).collect()
    }
}

#[cfg(test)]
mod tests;
