//! On-demand double-click selection. Offsets are UTF-16 text offsets, not
//! PDFium's character indices or Rust byte offsets.
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;
#[cfg(windows)]
use windows::{
    Data::Text::WordsSegmenter,
    core::{HSTRING, h},
};

pub(crate) fn word_range(text: &str, utf16_index: usize) -> Option<Range<usize>> {
    let mut start = 0;
    for (byte, part) in text.split_word_bound_indices() {
        let end = start + part.encode_utf16().count();
        if utf16_index < end {
            let first = part.chars().next()?;
            if first.is_whitespace()
                || first.is_control()
                || matches!(first, '\u{200B}' | '\u{FEFF}')
            {
                return None;
            }
            // Unicode word boundaries keep a single Han character intact but
            // do not group Chinese words. Use the platform dictionary for Han and kana.
            if nsh_core::words::is_spaceless(first)
                && let Some(span) = dictionary_word(text, byte, start..end)
            {
                return Some(span);
            }
            return Some(start..end);
        }
        start = end;
    }
    None
}

fn dictionary_word(text: &str, byte: usize, hit: Range<usize>) -> Option<Range<usize>> {
    // Send only this run of ideographs and kana to the local dictionary. An
    // adjacent URL, number or punctuation mark cannot enter the selection.
    let left = text[..byte]
        .trim_end_matches(nsh_core::words::is_spaceless)
        .len();
    let right = text.len()
        - text[byte..]
            .trim_start_matches(nsh_core::words::is_spaceless)
            .len();
    let run = &text[left..right];
    let at = byte - left;
    let offset = run[..at].encode_utf16().count();
    let base = hit.start - offset;
    // NSH installs Windows ICU at UI startup. Never take the global slot
    // from it. Headless PDF workers and a cold dictionary use segment below.
    #[cfg(target_os = "macos")]
    nsh_platform_apple::words::install();
    #[cfg(target_os = "linux")]
    nsh_core::words::install(dictionary);
    if let Some(span) = nsh_core::words::spaceless_word_at(run, at) {
        let start = base + run[..span.start].encode_utf16().count();
        let end = start + run[span].encode_utf16().count();
        if start <= hit.start && end >= hit.end {
            return Some(start..end);
        }
    }
    let (start, end) = segment(run, offset)?;
    (start <= offset && base + end >= hit.end).then_some(base + start..base + end)
}

#[cfg(target_os = "linux")]
fn dictionary(run: &str, at: usize) -> Option<Range<usize>> {
    let (start, end) = segment(run, run[..at].encode_utf16().count())?;
    let byte = |unit| {
        let mut n = 0;
        for (i, c) in run.char_indices() {
            if n == unit {
                return Some(i);
            }
            n += c.len_utf16();
        }
        (n == unit).then_some(run.len())
    };
    Some(byte(start)?..byte(end)?)
}

#[cfg(target_os = "linux")]
fn segment(run: &str, offset: usize) -> Option<(usize, usize)> {
    // This runs in the PDF worker, which never initializes a GTK display.
    // Segment only the short Han run around the hit, in the same units as PDFium.
    let units: Vec<u16> = run.encode_utf16().collect();
    let words = icu_segmenter::WordSegmenter::new_dictionary(Default::default());
    let mut start = 0;
    for end in words.segment_utf16(&units) {
        if end > offset {
            return Some((start, end));
        }
        start = end;
    }
    None
}

#[cfg(target_os = "macos")]
fn segment(run: &str, offset: usize) -> Option<(usize, usize)> {
    use nsh_platform_macos::{
        objc2_app_kit::NSAttributedStringAppKitAdditions,
        objc2_foundation::{NSAttributedString, NSString},
    };
    let text = NSAttributedString::from_nsstring(&NSString::from_str(run));
    let span = text.doubleClickAtIndex(offset);
    let end = span.location.checked_add(span.length)?;
    (end <= text.length()).then_some((span.location, end))
}

#[cfg(windows)]
fn segment(run: &str, offset: usize) -> Option<(usize, usize)> {
    let run = HSTRING::from(run);
    if run.len() <= 1 {
        return None;
    }
    let language = if run.iter().any(|c| matches!(*c, 0x3040..=0x30ff)) {
        h!("ja")
    } else {
        h!("zh-Hans")
    };
    let segment = WordsSegmenter::CreateWithLanguage(language)
        .ok()?
        .GetTokenAt(&run, offset.try_into().ok()?)
        .ok()?
        .SourceTextSegment()
        .ok()?;
    let start = segment.StartPosition as usize;
    let end = start.checked_add(segment.Length as usize)?;
    let boundary = |i| i == run.len() || !matches!(run.get(i), Some(0xDC00..=0xDFFF));
    (end <= run.len() && boundary(start) && boundary(end)).then_some((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latin_words_and_numbers_keep_internal_joiners_and_exclude_neighbors() {
        assert_eq!(word_range("参考WinpowerG2手册", 6), Some(2..12));
        assert_eq!(word_range("don't stop", 3), Some(0..5));
        assert_eq!(word_range("v0.1.33，", 2), Some(0..7));
        assert_eq!(word_range("文件名 pdf_v2.", 8), Some(4..10));
        assert_eq!(word_range("cafe\u{301}?", 4), Some(0..5));
    }

    #[test]
    fn punctuation_selects_one_symbol_and_whitespace_does_not_select_neighbors() {
        assert_eq!(word_range("PDF，阅读", 3), Some(3..4));
        for i in 1..7 {
            assert_eq!(word_range("a \r\n\t\u{00A0}\u{200B}b", i), None);
        }
        assert_eq!(word_range("", 0), None);
        assert_eq!(word_range("end", 3), None);
        assert_eq!(word_range("end", usize::MAX), None);
    }

    #[test]
    fn utf16_offsets_cover_both_surrogates_and_preserve_combined_symbols() {
        for i in 0..4 {
            assert_eq!(word_range("👍🏽test", i), Some(0..4));
        }
        assert_eq!(word_range("👍🏽test", 6), Some(4..8));
        assert_eq!(word_range("A𫠜B", 2), Some(1..3));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn renderer_segments_chinese_without_a_display() {
        assert_eq!(word_range("自然地理读本", 3), Some(2..4));
        assert_eq!(word_range("📖PDF我们学习中文分词。", 10), Some(9..11));
    }

    #[test]
    fn kana_selection_stays_inside_the_utf16_run() {
        for i in 3..9 {
            let span = word_range("📄/東京かなカナ!", i).unwrap();
            assert!(span.contains(&i) && span.start >= 3 && span.end <= 9);
        }
    }

    #[test]
    fn chinese_words_stay_within_their_run_in_mixed_text() {
        let text = "📖PDF我们学习中文分词。";
        let result = word_range(text, 10).unwrap();
        assert!(result.contains(&10) && result.start >= 5 && result.end <= 13);
        // A minimal installation can lack the Chinese dictionary. It still
        // selects the clicked character, never the entire paragraph.
        assert!(result == (9..11) || result == (10..11));
        assert_eq!(word_range(text, 3), Some(2..5));
    }
}
