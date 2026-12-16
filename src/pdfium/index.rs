//! Load a single text page for indexing. Unlike selection, this needs boxes
//! only for whole rows. PDFium's UTF-16 offsets omit some character indices.
use super::*;

impl Document<'_> {
    pub(crate) fn index_rows(
        &self,
        index: usize,
        max_chars: usize,
        mut visit: impl FnMut(&str, &[Rect]),
    ) -> Result<(), PdfError> {
        self.walk_rows(index, max_chars, false, |text, rects, _| visit(text, rects))
    }

    /// Preserve real glyph positions for native text mixed into a scan.
    pub(crate) fn native_lines(&self, index: usize) -> Result<Vec<crate::ocr::Line>, PdfError> {
        let mut lines = Vec::new();
        self.walk_rows(index, 1500, true, |text, rects, chars| {
            let Some(rect) = rects.iter().copied().reduce(|(x, y, w, h), (u, v, a, b)| {
                (
                    x.min(u),
                    y.min(v),
                    (x + w).max(u + a) - x.min(u),
                    (y + h).max(v + b) - y.min(v),
                )
            }) else {
                return;
            };
            lines.push(crate::ocr::Line {
                text: text.to_owned(),
                rect,
                chars,
            });
        })?;
        Ok(lines)
    }

    fn walk_rows(
        &self,
        index: usize,
        max_chars: usize,
        geometry: bool,
        mut visit: impl FnMut(&str, &[Rect], Vec<Rect>),
    ) -> Result<(), PdfError> {
        self.check_copy_permission()?;
        let page = self.page(index)?;
        let text = self.text(&page)?;
        let count = unsafe { (self.api.FPDFText_CountChars)(text.0) };
        if count < 0 {
            return Err("pdf.read_text".into());
        }
        if count == 0 {
            return Ok(());
        }
        if count as usize > MAX_SELECTION_BOXES || max_chars == 0 {
            return Err("pdf.selection_limit".into());
        }
        let value = self.range_text(text.0, 0, count as usize - 1)?;
        let char_index = |offset: usize| unsafe {
            (self.api.FPDFText_GetCharIndexFromTextIndex)(text.0, offset as i32)
        };
        let mut rects = Vec::new();
        let mut remaining = MAX_RECTS;
        let mut offset = 0;
        for raw in value.split_inclusive('\n') {
            let mut start = offset
                + raw[..raw.len() - raw.trim_start().len()]
                    .encode_utf16()
                    .count();
            offset += raw.encode_utf16().count();
            let mut body = raw.trim();
            if body.is_empty() {
                visit("", &[], Vec::new());
            }
            // A page can be a single unbroken string. Split it before asking
            // for geometry, so each bounded excerpt points to its own text.
            while !body.is_empty() {
                let end = body
                    .char_indices()
                    .nth(max_chars)
                    .map_or(body.len(), |(i, _)| i);
                let part = &body[..end];
                let mut cursor = start;
                let first = char_index(start);
                start += part.encode_utf16().count();
                let last = char_index(start - 1);
                if !(0..count).contains(&first) || !(first..count).contains(&last) {
                    return Err("pdf.read_text".into());
                }
                rects.clear();
                self.rects(page.0, text.0, first, last - first + 1, &mut rects);
                remaining = remaining
                    .checked_sub(rects.len().max(1))
                    .ok_or("pdf.selection_limit")?;
                let chars = if geometry {
                    part.chars()
                        .map(|c| {
                            let i = char_index(cursor);
                            cursor += c.len_utf16();
                            if (first..=last).contains(&i) {
                                self.char_box(page.0, text.0, i).unwrap_or_default()
                            } else {
                                Rect::default()
                            }
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                visit(part, &rects, chars);
                body = &body[end..];
            }
        }
        Ok(())
    }
}
