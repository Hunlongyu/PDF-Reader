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
                visit("", &[]);
            }
            // A page can be a single unbroken string. Split it before asking
            // for geometry, so each bounded excerpt points to its own text.
            while !body.is_empty() {
                let end = body
                    .char_indices()
                    .nth(max_chars)
                    .map_or(body.len(), |(i, _)| i);
                let part = &body[..end];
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
                visit(part, &rects);
                body = &body[end..];
            }
        }
        Ok(())
    }
}
