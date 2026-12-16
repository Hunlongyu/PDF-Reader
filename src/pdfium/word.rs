use super::*;
use crate::{protocol::Point, viewport::words::word_range};
use std::ops::Range;

struct Line {
    range: Range<usize>,
    left: f32,
    right: f32,
    center: f32,
    height: f32,
    item: bool,
    stop: bool,
    blank_before: bool,
}

// PDFium inserts a newline for each visual line. Rejoin wraps only within
// the same column and font size, using the available line width in PDF
// points. Explicit blank lines, indents and list items start a new block.
fn paragraph_range(
    text: &str,
    target: usize,
    bounds: impl Fn(usize) -> Option<FsRectF>,
) -> Option<Range<usize>> {
    let mut offset = 0;
    let mut lines = Vec::new();
    let mut blank_before = false;
    for raw in text.split_inclusive('\n') {
        let start = offset
            + raw[..raw.len() - raw.trim_start().len()]
                .encode_utf16()
                .count();
        offset += raw.encode_utf16().count();
        let value = raw.trim();
        let end = start + value.encode_utf16().count();
        if end <= start {
            blank_before = true;
            continue;
        }
        let first = bounds(start).unwrap_or_default();
        let last = bounds(end - 1).unwrap_or_default();
        let digits = value.trim_start_matches(|c: char| c.is_ascii_digit());
        lines.push(Line {
            range: start..end,
            left: first.left,
            right: last.right,
            center: (first.top + first.bottom) * 0.5,
            height: first.top - first.bottom,
            item: value.starts_with(['•', '●', '▪', '◦', '※', '◆'])
                || value.starts_with("- ")
                || (digits != value && digits.starts_with(['.', '、', ')', '）'])),
            stop: value.ends_with(['。', '！', '？', '：', '.', '!', '?', ':']),
            blank_before,
        });
        blank_before = false;
    }
    let index = lines.iter().position(|line| line.range.contains(&target))?;
    let hit = &lines[index];
    let within_column = |line: &Line| {
        hit.height > 0.
            && (line.height - hit.height).abs() <= 0.22 * hit.height
            && (line.left - hit.left).abs() <= 3. * hit.height
    };
    let margin = lines
        .iter()
        .filter(|l| within_column(l))
        .map(|l| l.right)
        .fold(hit.right, f32::max);
    let joins = |a: &Line, b: &Line| {
        let h = a.height.max(b.height);
        let indent = b.left - a.left;
        let gap = a.center - b.center;
        within_column(a)
            && within_column(b)
            && !b.blank_before
            && !b.item
            && (0.65 * h..=1.95 * h).contains(&gap)
            && (indent <= 0.75 * h || a.item)
            && margin - a.right <= h * if a.stop { 1.1 } else { 3. }
    };
    let (mut first, mut last) = (index, index);
    while first > 0 && joins(&lines[first - 1], &lines[first]) {
        first -= 1;
    }
    while last + 1 < lines.len() && joins(&lines[last], &lines[last + 1]) {
        last += 1;
    }
    Some(lines[first].range.start..lines[last].range.end)
}

// The recognizer returns normalized, top-down page coordinates. Use the same
// paragraph rules as native text after converting distances to PDF points.
#[cfg(feature = "pro")]
pub(crate) fn paragraph_from_boxes(
    text: &str,
    target: usize,
    boxes: &[Rect],
    size: Point,
) -> Option<Range<usize>> {
    paragraph_range(text, target, |i| {
        let &(x, y, w, h) = boxes.get(i)?;
        Some(FsRectF {
            left: x * size.0,
            right: (x + w) * size.0,
            top: (1. - y) * size.1,
            bottom: (1. - y - h) * size.1,
        })
    })
}

impl Document<'_> {
    /// Double and triple clicks share hit testing, permissions, and the same
    /// character range for highlighting, copying, and web search.
    pub fn text_at(
        &self,
        index: usize,
        at: Point,
        paragraph: bool,
    ) -> Result<(String, Vec<Rect>), PdfError> {
        self.check_copy_permission()?;
        if !(0.0..=1.0).contains(&at.0) || !(0.0..=1.0).contains(&at.1) {
            return Ok(Default::default());
        }
        let page = self.page(index)?;
        let Some((x, y)) = self.page_point(page.0, at) else {
            return Ok(Default::default());
        };
        let text = self.text(&page)?;
        let api = self.api;
        // A comma may sit well below the middle of its line. PDFium's nearest
        // ink may belong to an adjacent letter. Confirm the actual line-height
        // character cell, rejecting clicks in the margins or between lines.
        let hit = unsafe { (api.FPDFText_GetCharIndexAtPos)(text.0, x, y, 6., 8.) };
        let count = unsafe { (api.FPDFText_CountChars)(text.0) };
        if !(0..count).contains(&hit) {
            return Ok(Default::default());
        }
        let Some(hit) = [hit, hit - 1, hit + 1].into_iter().find(|&i| {
            (0..count).contains(&i)
                && self
                    .char_box(page.0, text.0, i)
                    .is_some_and(|(u, v, w, h)| {
                        (u..=u + w).contains(&at.0) && (v..=v + h).contains(&at.1)
                    })
        }) else {
            return Ok(Default::default());
        };

        // Text indices omit some PDF characters. Take only a small context on
        // each side of the hit, trimming excluded characters like range_text.
        let context = if paragraph { 8192 } else { 256 };
        let left = (hit - context).max(0);
        let right = hit.saturating_add(context).min(count - 1);
        let text_index = |i| unsafe { (api.FPDFText_GetTextIndexFromCharIndex)(text.0, i) };
        let target = text_index(hit);
        if target < 0 {
            return Ok(Default::default());
        }
        let Some(first) = (left..=hit).map(text_index).find(|&i| i >= 0) else {
            return Ok(Default::default());
        };
        let snippet = self.range_text(text.0, left as usize, right as usize)?;
        let char_index = |offset: usize| {
            let i = i32::try_from(first as usize + offset).ok()?;
            Some(unsafe { (api.FPDFText_GetCharIndexFromTextIndex)(text.0, i) })
        };
        let target = (target - first) as usize;
        let range = if paragraph {
            paragraph_range(&snippet, target, |offset| {
                let index = char_index(offset)?;
                let mut rect = FsRectF::default();
                ((left..=right).contains(&index)
                    && unsafe { (api.FPDFText_GetLooseCharBox)(text.0, index, &mut rect) } != 0)
                    .then_some(rect)
            })
        } else {
            word_range(&snippet, target)
        };
        let Some(word) = range else {
            return Ok(Default::default());
        };
        let Some((start, end)) = char_index(word.start).zip(char_index(word.end - 1)) else {
            return Ok(Default::default());
        };
        if !(left..=hit).contains(&start) || !(hit..=right).contains(&end) {
            return Ok(Default::default());
        }
        let mut rects = Vec::new();
        self.rects(page.0, text.0, start, end - start + 1, &mut rects);
        let content = self.range_text(text.0, start as usize, end as usize)?;
        Ok((content, rects))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paragraphs_join_wrapped_text_but_stop_at_whitespace_lists_and_indents() {
        let text = "ABCDE\r\nFGH I\r\n\r\nJKLMN\r\n•PQRS\r\nTUVWX\r\nYZ";
        let bounds = |i: usize| {
            let row = text.encode_utf16().take(i).filter(|&ch| ch == 10).count();
            let top = 120. - 14. * row as f32;
            let left = if row == 6 { 20. } else { 0. };
            Some(FsRectF {
                left,
                right: 90.,
                top,
                bottom: top - 10.,
            })
        };
        for (needle, expected) in [
            ('H', "ABCDE\r\nFGH I"),
            ('M', "JKLMN"),
            ('T', "•PQRS\r\nTUVWX"),
            ('Y', "YZ"),
        ] {
            let target = text
                .encode_utf16()
                .position(|c| c == needle as u16)
                .unwrap();
            let range = paragraph_range(text, target, bounds).unwrap();
            let chars = text.encode_utf16().collect::<Vec<_>>();
            assert_eq!(String::from_utf16_lossy(&chars[range]), expected);
        }
    }

    fn click(doc: &Document<'_>, page: usize, query: &str) -> String {
        let (x, y, w, h) = doc.search(page, query).unwrap()[0];
        let at = (x + w / 2., y + h / 2.);
        let (word, boxes) = doc.text_at(page, at, false).unwrap();
        assert!(
            boxes.iter().any(|&(x, y, w, h)| {
                (x..=x + w).contains(&at.0) && (y..=y + h).contains(&at.1)
            })
        );
        word
    }

    #[test]
    #[ignore = "Run scripts/prepare-pdfium.ps1 and python scripts/make-sample.py first"]
    fn words_use_the_clicked_text_and_ignore_margins_and_scan_pages() {
        let _exclusive = ENGINE_TEST.lock().unwrap();
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/samples/reading.pdf");
        let engine = Engine::new().unwrap();
        let doc = engine.open(&path, None).unwrap();
        assert_eq!(click(&doc, 0, "TOU"), "CONTOUR");
        assert_eq!(click(&doc, 2, "TREA"), "STREAM");
        assert!(matches!(click(&doc, 0, "理").as_str(), "地理" | "理"));
        for paragraph in [false, true] {
            assert_eq!(
                doc.text_at(0, (0.01, 0.01), paragraph).unwrap(),
                Default::default()
            );
            assert_eq!(
                doc.text_at(4, (0.5, 0.5), paragraph).unwrap(),
                Default::default()
            );
        }
        let (x, y, w, h) = doc.search(0, "休息").unwrap()[0];
        let (paragraph, boxes) = doc.text_at(0, (x + w * 0.5, y + h * 0.5), true).unwrap();
        assert!(paragraph.starts_with("等高距相同"), "{paragraph}");
        assert!(paragraph.ends_with("停下来休息的地方。"), "{paragraph}");
        assert!(boxes.len() >= 2);
    }

    #[test]
    #[ignore = "Optional local WinpowerG2 manual, page 7"]
    fn winpower_words_stop_at_punctuation_and_chinese_text() {
        let Some(path) = std::env::var_os("LEAF_TEST_WINPOWER") else {
            return;
        };
        let _exclusive = ENGINE_TEST.lock().unwrap();
        let engine = Engine::new().unwrap();
        let doc = engine.open(Path::new(&path), None).unwrap();
        assert_eq!(click(&doc, 6, "RedHat"), "RedHat");
        assert_eq!(click(&doc, 6, "Linux"), "Linux");
        let (x, y, w, h) = doc.search(6, "RedHat").unwrap()[0];
        let paragraph = doc.text_at(6, (x + w * 0.5, y + h * 0.5), true).unwrap().0;
        assert!(paragraph.starts_with("RedHat, Ubuntu"), "{paragraph}");
        assert!(paragraph.ends_with("Linux系统"), "{paragraph}");
        let (x, y, w, h) = doc.search(6, "MQTT").unwrap()[0];
        let paragraph = doc.text_at(6, (x + w * 0.5, y + h * 0.5), true).unwrap().0;
        assert!(paragraph.starts_with("Winpower G2"), "{paragraph}");
        assert!(
            paragraph.contains("MQTT, SNMP") && !paragraph.contains("PDU"),
            "{paragraph}"
        );
        let cells = doc.selection_boxes(6).unwrap().unwrap();
        for (i, expected) in [(76, ","), (77, ""), (118, "，")] {
            let (x, y, w, h) = cells[i];
            for fraction in [0.25, 0.5, 0.75] {
                let point = (x + w * 0.5, y + h * fraction);
                assert_eq!(doc.text_at(6, point, false).unwrap().0, expected);
            }
        }
    }
}
