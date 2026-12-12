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
            // do not group Chinese words. Ask the OS to expand them.
            if is_han(first)
                && let Some(span) = chinese_word(text, byte, start..end)
            {
                return Some(span);
            }
            return Some(start..end);
        }
        start = end;
    }
    None
}

fn is_han(c: char) -> bool {
    matches!(c as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF |
        0x20000..=0x2A6DF | 0x2A700..=0x2EE5F | 0x2F800..=0x2FA1F | 0x30000..=0x3347F)
}

fn chinese_word(text: &str, byte: usize, hit: Range<usize>) -> Option<Range<usize>> {
    // Send only this run of Han characters to the local OS dictionary. An
    // adjacent URL, number or punctuation mark cannot enter the selection.
    let left = text[..byte].trim_end_matches(is_han).len();
    let right = text.len() - text[byte..].trim_start_matches(is_han).len();
    let offset = text[left..byte].encode_utf16().count();
    let base = hit.start - offset;
    let (start, end) = segment(&text[left..right], offset)?;
    (start <= offset && base + end >= hit.end).then_some(base + start..base + end)
}

#[cfg(target_os = "linux")]
fn segment(run: &str, offset: usize) -> Option<(usize, usize)> {
    use nsh_platform_linux::gtk4::{self, TextBuffer, TextTagTable, prelude::*};
    if !gtk4::is_initialized_main_thread() {
        return None;
    }
    // GTK indexes Unicode scalar values. Translate its boundaries to PDF UTF-16.
    let mut end = 0;
    let hit = run.chars().position(|c| {
        end += c.len_utf16();
        end > offset
    })?;
    let buffer = TextBuffer::new(None::<&TextTagTable>);
    buffer.set_text(run);
    let mut left = buffer.iter_at_offset(hit.try_into().ok()?);
    let mut right = left;
    if !left.starts_word() {
        left.backward_word_start();
    }
    right.forward_word_end();
    if !left.starts_word() || !right.ends_word() {
        return None;
    }
    let start = buffer.start_iter().text(&left).encode_utf16().count();
    let len = left.text(&right).encode_utf16().count();
    // Some locales classify an entire Han run as one word.
    (len <= 8).then_some((start, start + len))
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
    let segment = WordsSegmenter::CreateWithLanguage(h!("zh-Hans"))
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
