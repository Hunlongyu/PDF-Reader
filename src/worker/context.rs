use super::*;
use crate::ocr::Tier;
use crate::protocol::{MAX_PRO_TEXT_CHARS, OcrMode, Passage, ProTextRange, TranslationSource};

// Manual page quotations and batch translation share the same permission
// checks, native text priority, OCR polling and mixed-page deduplication.
#[derive(Default)]
struct PageSource {
    // Keep the native text while inference is running. A failed scan can
    // still yield the selectable text, with an explicit partial flag.
    native: Option<String>,
}

impl PageSource {
    fn poll(
        &mut self,
        doc: &Document<'_>,
        pages: &mut recognition::Pages,
        page: usize,
        tier: Option<Tier>,
    ) -> Option<Result<(String, bool), PdfError>> {
        if self.native.is_none() {
            // Read the whole page under PDFium's copy limit. In particular,
            // never use the bounded excerpts prepared for full-text search.
            let mut text = match doc.copy_page_range(page, 0, None) {
                Ok(text) => text,
                Err(error) => return Some(Err(error)),
            };
            if text.trim().is_empty() {
                text.clear();
            }
            let scan = doc.has_scan(page);
            if tier.is_none() || (!text.is_empty() && !scan) {
                return Some(Ok((text, scan)));
            }
            self.native = Some(text);
        }
        let tier = tier?;
        pages.select(tier);
        let result = pages.read(doc, page)?;
        let native = self.native.take().unwrap_or_default();
        Some(match result {
            Ok(scan) => match scan.layer() {
                Some(lines) => {
                    recognition::layer::copy_page_range(lines, 0, None).map(|text| (text, false))
                }
                None => Ok((native, scan.unmerged)),
            },
            Err(error) if error.key() != "pdf.no_copy" && !native.is_empty() => Ok((native, true)),
            Err(error) => Err(error),
        })
    }
}

pub(super) struct TranslationPage {
    pub(super) id: u64,
    page: usize,
    tier: Option<Tier>,
    mode: TranslationMode,
}

enum TranslationMode {
    Text(PageSource),
    Passages { waiting_for_ocr: bool },
}

// On mixed pages the OCR cache already has the deduplicated native + scan
// rows. Avoid extracting and retaining a redundant full page of native text
// while waiting for the OCR worker. Read it only if recognition fails.
fn located_page(
    doc: &Document<'_>,
    pages: &mut recognition::Pages,
    page: usize,
    tier: Option<Tier>,
    waiting_for_ocr: &mut bool,
) -> Option<Result<(Vec<Passage>, bool), PdfError>> {
    let native = || index::page_passages(doc, page, None);
    if !*waiting_for_ocr {
        if let Err(error) = doc.check_copy_permission() {
            return Some(Err(error));
        }
        let scan = doc.has_scan(page);
        if tier.is_none() || !scan {
            match native() {
                Ok(rows) if tier.is_none() || !rows.is_empty() => return Some(Ok((rows, scan))),
                Err(error) => return Some(Err(error)),
                // Empty native text can also mean characters drawn as paths.
                Ok(_) => {}
            }
        }
        *waiting_for_ocr = true;
    }
    pages.select(tier?);
    Some(match pages.read(doc, page)? {
        Ok(scan) => index::page_passages(doc, page, scan.layer()).map(|rows| (rows, scan.unmerged)),
        Err(error) if error.key() == "pdf.no_copy" => Err(error),
        Err(error) => native().and_then(|rows| {
            if rows.is_empty() {
                Err(error)
            } else {
                Ok((rows, true))
            }
        }),
    })
}

impl TranslationPage {
    pub(super) fn new(id: u64, page: usize, tier: Option<Tier>, passages: bool) -> Self {
        Self {
            id,
            page,
            tier,
            mode: if passages {
                TranslationMode::Passages {
                    waiting_for_ocr: false,
                }
            } else {
                TranslationMode::Text(PageSource::default())
            },
        }
    }

    pub(super) fn step(
        &mut self,
        doc: &Document<'_>,
        pages: &mut recognition::Pages,
    ) -> Option<Event> {
        let result = match &mut self.mode {
            TranslationMode::Text(source) => source
                .poll(doc, pages, self.page, self.tier)?
                .map(|(text, partial)| (TranslationSource::Text(text), partial)),
            TranslationMode::Passages { waiting_for_ocr } => {
                located_page(doc, pages, self.page, self.tier, waiting_for_ocr)?
                    .map(|(rows, partial)| (TranslationSource::Passages(rows), partial))
            }
        };
        Some(Event::TranslationPage {
            id: self.id,
            page: self.page,
            result,
        })
    }
}

pub(super) struct Read {
    range: ProTextRange,
    page: usize,
    text: String,
    chars: usize,
    source: PageSource,
}

impl Read {
    pub(super) fn new(range: ProTextRange) -> Self {
        Self {
            page: range.page,
            range,
            text: String::new(),
            chars: 0,
            source: PageSource::default(),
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
        self.source.native.is_some()
            || matches!(self.range.ocr, OcrMode::Image | OcrMode::Region(_))
    }

    fn whole_page(
        &mut self,
        doc: &Document<'_>,
        pages: &mut recognition::Pages,
    ) -> Option<Result<(), PdfError>> {
        if self.range.ocr == OcrMode::IfNeeded {
            let result = self
                .source
                .poll(doc, pages, self.page, Some(self.range.tier))?;
            return Some(result.and_then(|(text, _)| self.append(&text)));
        }
        pages.select(self.range.tier);
        if let OcrMode::Region(rect) = self.range.ocr {
            return Some(
                pages
                    .region(doc, self.page, rect)?
                    .and_then(|lines| lines.iter().try_for_each(|line| self.append(&line.text))),
            );
        }
        Some(
            pages
                .read(doc, self.page)?
                .and_then(|scan| scan.raw.iter().try_for_each(|line| self.append(&line.text))),
        )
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
        let result = if whole && self.range.ocr != OcrMode::Off {
            self.whole_page(doc, pages)?
        } else if matches!(self.range.ocr, OcrMode::Region(_)) {
            Err("pdf.render_area".into())
        } else {
            pages
                .copy(
                    doc,
                    self.page,
                    start,
                    end,
                    self.page != self.range.page && !last,
                )
                .and_then(|item| self.append(&item))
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
    #[ignore = "Requires the platform PDFium library under runtime/"]
    fn translation_keeps_a_long_native_page_intact_and_skips_a_blank_page() {
        use std::fmt::Write;
        let _lock = crate::pdfium::ENGINE_TEST.lock().unwrap();
        // Generate a long page without depending on fonts or network access.
        let row = format!("({}) Tj T*\n", "stream ".repeat(20));
        let body = format!(
            "BT /F 6 Tf 10 1100 Td 9 TL {}(FINAL) Tj ET",
            row.repeat(100)
        );
        let stream = format!("<< /Length {} >>\nstream\n{body}\nendstream", body.len());
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 600 1200] >>",
            "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F 5 0 R >> >> /Contents 6 0 R >>",
            "<< /Type /Page /Parent 2 0 R /Resources << >> >>",
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
            &stream,
        ];
        let mut pdf = String::from("%PDF-1.4\n");
        let mut xref = String::from("xref\n0 7\n0000000000 65535 f \n");
        for (i, object) in objects.iter().enumerate() {
            writeln!(xref, "{:010} 00000 n ", pdf.len()).unwrap();
            writeln!(pdf, "{} 0 obj\n{object}\nendobj", i + 1).unwrap();
        }
        let offset = pdf.len();
        writeln!(
            pdf,
            "{xref}trailer\n<< /Size 7 /Root 1 0 R >>\nstartxref\n{offset}\n%%EOF"
        )
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("long.pdf");
        std::fs::write(&path, pdf).unwrap();
        let engine = Engine::new().unwrap();
        let doc = engine.open(&path, None).unwrap();
        let mut pages = recognition::Pages::new();
        let mut pull = |page, passages| {
            let mut task = TranslationPage::new(42, page, None, passages);
            let Some(Event::TranslationPage { id: 42, result, .. }) = task.step(&doc, &mut pages)
            else {
                panic!("native page should not start OCR")
            };
            result.unwrap()
        };
        let (TranslationSource::Text(text), partial) = pull(0, false) else {
            panic!("expected complete page text")
        };
        assert!(!partial && text.chars().count() > MAX_PRO_TEXT_CHARS);
        assert_eq!(text.matches("stream").count(), 2000);
        assert!(text.ends_with("FINAL"));
        assert_eq!(
            pull(1, false),
            (TranslationSource::Text(String::new()), false)
        );
        let (TranslationSource::Passages(rows), false) = pull(0, true) else {
            panic!("expected complete page passages")
        };
        assert!(rows.len() > 6);
        assert!(rows.iter().all(|p| p.page == 0 && !p.rects.is_empty()));
        assert_eq!(
            rows.iter()
                .map(|p| p.text.matches("stream").count())
                .sum::<usize>(),
            2000
        );
        assert!(rows.last().unwrap().text.ends_with("FINAL"));
        assert_eq!(pull(1, true), (TranslationSource::Passages(vec![]), false));
    }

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
