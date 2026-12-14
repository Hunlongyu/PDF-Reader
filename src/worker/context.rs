use super::*;
use crate::protocol::{MAX_PRO_TEXT_CHARS, OcrMode, ProTextRange};

pub(super) struct Read {
    range: ProTextRange,
    page: usize,
    text: String,
    chars: usize,
}

impl Read {
    pub(super) fn new(range: ProTextRange) -> Self {
        Self {
            page: range.page,
            range,
            text: String::new(),
            chars: 0,
        }
    }

    fn append(&mut self, item: &str) -> Result<(), PdfError> {
        if item.is_empty() {
            return Ok(());
        }
        let separate = !self.text.is_empty()
            && !self.text.ends_with(['\r', '\n'])
            && !item.starts_with(['\r', '\n']);
        self.chars +=
            item.chars().take(MAX_PRO_TEXT_CHARS + 1).count() + if separate { 2 } else { 0 };
        if self.chars > MAX_PRO_TEXT_CHARS {
            return Err("pdf.selection_limit".into());
        }
        if separate {
            self.text.push_str("\r\n");
        }
        self.text.push_str(item);
        Ok(())
    }

    pub(super) fn waiting_for_image(&self) -> bool {
        self.range.ocr == OcrMode::Image
    }

    pub(super) fn step(
        &mut self,
        doc: &Document<'_>,
        pages: &mut recognition::Pages,
    ) -> Option<Event> {
        let last = self.page == self.range.last_page;
        let start = if self.page == self.range.page {
            self.range.start
        } else {
            0
        };
        let end = if last { self.range.end } else { None };
        // Only an explicit whole-page request may fall back to OCR. Never
        // expand a selected range to a full page, even when the range is empty.
        let whole = last && self.page == self.range.page && start == 0 && end.is_none();
        let native = if whole && self.waiting_for_image() {
            Ok(String::new())
        } else {
            doc.copy_page_range(self.page, start, end)
        };
        let result = if whole
            && self.range.ocr != OcrMode::Off
            && native.as_ref().is_ok_and(|text| text.trim().is_empty())
        {
            self.range.ocr = OcrMode::Image;
            pages.select(self.range.tier);
            pages
                .read(doc, self.page)?
                .and_then(|lines| lines.iter().try_for_each(|line| self.append(&line.text)))
        } else {
            native.and_then(|item| self.append(&item))
        };
        if result.is_ok() && !last {
            self.page += 1;
            return None;
        }
        Some(Event::ProText {
            id: self.range.id,
            page: self.range.page,
            result: result.map(|_| std::mem::take(&mut self.text)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cross_page_limit_includes_separators_without_splitting_scalars() {
        let mut read = Read::new(ProTextRange {
            id: 0,
            ocr: OcrMode::Off,
            tier: Default::default(),
            page: 0,
            start: 0,
            last_page: 3,
            end: Some(1),
        });
        read.append(&"🌏".repeat(MAX_PRO_TEXT_CHARS - 3)).unwrap();
        read.append("").unwrap();
        read.append("文").unwrap();
        assert_eq!(read.text.chars().count(), MAX_PRO_TEXT_CHARS);
        assert!(read.text.ends_with("\r\n文"));
        assert_eq!(read.append("本").unwrap_err().key(), "pdf.selection_limit");
        assert!(!read.text.ends_with('本'));
    }
}
