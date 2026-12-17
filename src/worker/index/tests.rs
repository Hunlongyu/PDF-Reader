use super::*;

fn row(text: &str, y: f32) -> Line {
    Line {
        text: text.into(),
        rect: (0.1, y, 0.6, 0.03),
        chars: vec![],
    }
}

#[test]
fn translated_passages_keep_every_paragraph_and_its_original_order() {
    let mut lines = vec![row("设备的工", 0.1), row("作温度。", 0.14)];
    lines.extend((0..8).map(|n| row("Repeat.", 0.2 + n as f32 * 0.04)));
    let sources = passages(Page::from_lines(7, &lines)).unwrap();
    assert_eq!(sources.len(), 9);
    assert_eq!(sources[0].text, "设备的工作温度。");
    assert_eq!(sources[0].rects, [lines[0].rect, lines[1].rect]);
    for (source, line) in sources[1..].iter().zip(&lines[2..]) {
        assert_eq!(source.page, 7);
        assert_eq!(source.text, line.text);
        assert_eq!(source.rects, [line.rect]);
    }
}

#[test]
fn long_ocr_lines_split_at_scalar_boundaries_using_measured_geometry() {
    let mut line = row(&format!("{}尾", "🌏".repeat(MAX_CHARS)), 0.1);
    line.chars = vec![(0.1, 0.1, 0.5, 0.03); MAX_CHARS];
    line.chars.push((0.6, 0.1, 0.1, 0.03));
    let sources = passages(Page::from_lines(3, &[line])).unwrap();
    assert_eq!(sources.len(), 2);
    assert_eq!(sources[0].text.chars().count(), MAX_CHARS);
    assert_eq!(sources[1].text, "尾");
    assert_eq!(sources[1].rects, [(0.6, 0.1, 0.1, 0.03)]);
    assert!((sources[0].rects[0].2 - 0.5).abs() < 1e-6);
}

#[test]
fn missing_positions_and_excessive_page_geometry_do_not_return_truncated_text() {
    let mut page = Page::default();
    page.row(0, "Visible", &[(0.1, 0.2, 0.4, 0.03)]);
    page.row(0, "Hidden", &[]);
    assert_eq!(passages(page).unwrap_err().key(), "pdf.read_text");
    let mut page = Page::default();
    let boxes = vec![(0.1, 0.2, 0.4, 0.03); MAX_BOXES];
    for _ in 0..=crate::pdfium::MAX_RECTS / MAX_BOXES {
        page.row(0, "Repeat.", &boxes);
    }
    assert_eq!(passages(page).unwrap_err().key(), "pdf.selection_limit");
}

#[test]
fn wrapped_words_refer_to_the_original_rows() {
    let mut index = Index::default();
    let rows = [row("设备的工", 0.1), row("作温度为 25 ℃。", 0.14)];
    assert!(index.push_ocr(3, &rows));
    assert_eq!(index.paragraphs[0].raw, "设备的工\n作温度为 25 ℃。");
    let hits = index.query("请问这个设备的工作温度是多少？");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].page, 3);
    assert!(hits[0].text.contains("工作温度"));
    assert_eq!(hits[0].rects, [rows[0].rect, rows[1].rect]);

    let rows = [
        row("Display infor-", 0.1),
        row("mation and settings.", 0.14),
    ];
    assert!(index.push_ocr(6, &rows));
    let hits = index.query("What is the DISPLAY information?");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].page, 6);
    assert!(hits[0].text.contains("information"));
    assert_eq!(hits[0].rects, [rows[0].rect, rows[1].rect]);
}

#[test]
fn do_not_merge_columns_lists_or_unlocatable_rows() {
    let mut page = Page::default();
    page.row(0, "Section", &[(0.1, 0.1, 0.3, 0.03)]);
    page.row(0, "Other column", &[(0.6, 0.14, 0.3, 0.03)]);
    page.row(0, "1. First item", &[(0.6, 0.18, 0.3, 0.03)]);
    page.row(0, "Invisible", &[]);
    page.row(0, "Last", &[(0.6, 0.22, 0.3, 0.03)]);
    assert_eq!(page.paragraphs.len(), 4);
    let mut index = Index::default();
    assert!(index.insert(page));
    assert!(index.query("Invisible").is_empty());
    assert_eq!(index.query("first")[0].text, "1. First item");
}

#[test]
fn unrelated_or_empty_questions_do_not_choose_arbitrary_pages() {
    let mut index = Index::default();
    assert!(!index.push_ocr(0, &[]));
    assert!(index.query("summary").is_empty());
    assert!(index.push_ocr(3, &[row("设备的型号是 ABC。山谷位于北部。", 0.1)]));
    assert_eq!(index.query("请问山谷在哪里？")[0].page, 3);
    assert!(index.query("请问设备的防水等级是多少？").is_empty());
    assert!(index.query("What is the battery capacity?").is_empty());
    assert!(index.query("  ").is_empty());
    assert!(index.query("the").is_empty());
}

#[test]
fn specific_terms_outrank_repeated_headers() {
    let mut index = Index::default();
    for page in 0..4 {
        assert!(index.push_ocr(page, &[row("Pump Manual", 0.1)]));
    }
    assert_eq!(index.query("pump").len(), 1);
    assert!(index.push_ocr(7, &[row("Pump pressure is 15 kPa.", 0.1)]));
    let hits = index.query("pump pressure");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].page, 7);
}

#[test]
fn summary_samples_across_the_document_with_a_unicode_budget() {
    let mut index = Index::default();
    for page in 0..18 {
        let text = format!("{} page{page}", "山".repeat(MAX_CHARS - 10));
        assert!(index.push_ocr(page, &[row(&text, 0.1)]));
    }
    let hits = index.query("总结全文");
    assert_eq!(hits.len(), MAX_RESULTS);
    assert!(hits[0].page < 3);
    assert!(hits.last().unwrap().page >= 15);
    assert!(hits.iter().map(|p| p.text.chars().count()).sum::<usize>() <= 10_000);
}

#[test]
fn split_oversized_rows_and_cap_memory_without_partial_postings() {
    let mut index = Index::default();
    let text = format!("{} terminal", "光".repeat(2 * MAX_CHARS));
    assert!(index.push_ocr(1, &[row(&text, 0.1)]));
    assert_eq!(index.query("terminal")[0].text, "terminal");
    assert!(
        index
            .paragraphs
            .iter()
            .all(|p| p.raw.chars().count() <= MAX_CHARS)
    );
    index.bytes = MAX_BYTES - 1;
    assert!(!index.push_ocr(2, &[row("sentinel", 0.1)]));
    assert!(index.full());
    assert!(!index.postings.contains_key("sentinel"));
    assert_eq!(index.query("terminal")[0].page, 1);
}

#[test]
#[ignore = "Run scripts/prepare-pdfium.ps1 and python scripts/make-sample.py first"]
fn native_index_locates_the_same_text_as_pdfium_search_and_skips_scans() {
    use crate::pdfium::{ENGINE_TEST, Engine};
    let _exclusive = ENGINE_TEST.lock().unwrap();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/samples/reading.pdf");
    let engine = Engine::new().unwrap();
    let doc = engine.open(&path, None).unwrap();
    let mut index = Index::default();
    assert!(index.push(&doc, 0).unwrap());
    assert!(index.push(&doc, 2).unwrap());
    assert!(!index.push(&doc, 4).unwrap());
    let hits = index.query("休息");
    assert_eq!(hits[0].page, 0);
    assert!(page_passages(&doc, 0, None).unwrap().contains(&hits[0]));
    assert!(page_passages(&doc, 4, None).unwrap().is_empty());
    let (x, y, w, h) = doc.search(0, "休息").unwrap()[0];
    let at = (x + w * 0.5, y + h * 0.5);
    assert!(
        hits[0]
            .rects
            .iter()
            .any(|&(x, y, w, h)| { (x..=x + w).contains(&at.0) && (y..=y + h).contains(&at.1) })
    );
    assert_eq!(index.query("stream")[0].page, 2);
}
