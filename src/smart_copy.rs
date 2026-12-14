//! Plain-text cleanup for an explicitly requested smart copy. Only the selected
//! text is available here, so keep structural breaks whenever the layout matters.
use std::collections::HashSet;

// PDFium may emit STX for a discretionary hyphen at a line break.
const SOFT: [char; 2] = ['\u{ad}', '\u{2}'];

fn cjk(c: char) -> bool {
    matches!(c as u32, 0x3040..=0x30ff | 0x3400..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x3347f)
}

// Apply the same spacing rules to a run of blanks and to a soft line break.
// Preserve gaps between scripts, but never invent spaces inside a Chinese word.
fn needs_space(a: char, b: char) -> bool {
    const PUNCT: &str = "，。！？；：、…（）【】《》〈〉「」『』";
    !(cjk(a) && cjk(b)
        || PUNCT.contains(a)
        || PUNCT.contains(b)
        || "([{“‘".contains(a)
        || ")]}”’.,;:!?%".contains(b))
}

fn prose(out: &mut String, text: &str) {
    let mut gap = false;
    for c in text.chars() {
        if SOFT.contains(&c) {
            continue;
        }
        if c.is_whitespace() {
            gap = true;
            continue;
        }
        if gap && out.chars().next_back().is_some_and(|a| needs_space(a, c)) {
            out.push(' ');
        }
        out.push(c);
        gap = false;
    }
}

fn token_break(c: char) -> bool {
    !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_' | '\'' | '’')
}

// A hyphen between two ordinary words is ambiguous. Require an intact spelling
// elsewhere in this selection or a bound suffix. Never strip a product ID,
// number range, uppercase abbreviation or part of an existing compound.
fn divided_word(left: &str, right: &str, words: &HashSet<&str>) -> bool {
    let stem = left.rsplit(token_break).next().unwrap_or_default();
    let rest = right.split(token_break).next().unwrap_or_default();
    if stem.len() < 3
        || rest.len() < 2
        || stem.len() + rest.len() > 64
        || !stem.starts_with(|c: char| c.is_ascii_alphabetic())
        || !stem[1..].bytes().all(|b| b.is_ascii_lowercase())
        || !rest.bytes().all(|b| b.is_ascii_lowercase())
    {
        return false;
    }
    // If even one intact occurrence includes the hyphen, prefer that spelling.
    let mut joined = format!("{stem}-{rest}");
    if words.contains(joined.as_str()) {
        return false;
    }
    const SUFFIXES: &[&str] = &[
        "tion", "tions", "sion", "sions", "ation", "ations", "mation", "tional", "ational", "ment",
        "ments", "ness", "ity", "ities", "ing", "ingly", "ously", "ible", "ibility", "ated",
        "ating",
    ];
    if SUFFIXES.contains(&rest) {
        return true;
    }
    joined.remove(stem.len());
    if words.contains(joined.as_str()) {
        return true;
    }
    joined.make_ascii_lowercase();
    words.contains(joined.as_str())
}

fn join(out: &mut String, left: &str, right: &str, words: &HashSet<&str>) {
    if left.ends_with(SOFT) {
        return;
    }
    let (Some(a), Some(b)) = (left.chars().next_back(), right.chars().next()) else {
        return;
    };
    if matches!(a, '-' | '‐' | '‑') && b.is_alphanumeric() {
        let before = &left[..left.len() - a.len_utf8()];
        if before.ends_with(char::is_alphanumeric) {
            if a == '-' && divided_word(before, right, words) {
                out.pop();
            }
            return;
        }
    }
    if needs_space(a, b) {
        out.push(' ');
    }
}

fn list_item(s: &str) -> bool {
    if s.starts_with(['•', '●', '○', '▪', '◆', '✓', '►', '‣', '–', '—'])
        || matches!(s.chars().next(), Some('①'..='⑳'))
        || (s.starts_with(['-', '*', '+']) && s[1..].starts_with(char::is_whitespace))
    {
        return true;
    }
    let s = s.trim_start_matches(['(', '（']);
    let rest =
        s.trim_start_matches(|c: char| c.is_ascii_digit() || "一二三四五六七八九十".contains(c));
    if rest.len() < s.len() {
        return rest.starts_with([')', '）', '、', '．'])
            || rest
                .strip_prefix('.')
                .is_some_and(|r| !r.starts_with(|c: char| c.is_ascii_digit()));
    }
    s.starts_with(|c: char| c.is_ascii_alphabetic())
        && (s[1..].starts_with(')') || s[1..].starts_with(". "))
}

fn literal(line: &str) -> bool {
    let s = line.trim_start();
    line.starts_with("    ")
        || line.contains(['\t', '|'])
        || list_item(s)
        || s.starts_with(['#', '>', '$', '{', '}', '@'])
        || s.starts_with("//")
        || s.contains('=')
        || s.starts_with("def ")
        || s.starts_with("return ")
        || s.ends_with([';', '{', '}'])
        || (s.contains('(') && s.ends_with(')'))
}

fn columns(line: &str) -> bool {
    line.trim().contains("  ")
}

// Leave CRLF intact, including the separators inserted between PDF pages.
fn lines(mut input: &str) -> impl Iterator<Item = (&str, &str)> {
    std::iter::from_fn(move || {
        if input.is_empty() {
            return None;
        }
        let end = input
            .find(['\r', '\n', '\u{c}', '\u{2028}', '\u{2029}'])
            .unwrap_or(input.len());
        let (line, rest) = input.split_at(end);
        let n = if rest.starts_with("\r\n") {
            2
        } else {
            rest.chars().next().map_or(0, char::len_utf8)
        };
        let (separator, tail) = rest.split_at(n);
        input = tail;
        Some((line, separator))
    })
}

pub(crate) fn clean(input: &str) -> String {
    let mut words = HashSet::new();
    if input.contains('-')
        && lines(input).any(|(line, end)| !end.is_empty() && line.trim_end().ends_with('-'))
    {
        words.extend(
            input
                .split(token_break)
                .filter(|s| (5..=65).contains(&s.len())),
        );
    }
    let mut out = String::with_capacity(input.len());
    let mut lines = lines(input).peekable();
    let mut previous_columns = false;
    let mut fence = None;
    let mut previous = None;
    while let Some((line, end)) = lines.next() {
        let body = line.trim_start();
        let indent = &line[..line.len() - body.len()];
        let indented = indent.starts_with('　') || indent.chars().nth(1).is_some();
        let marker = ["```", "~~~"].into_iter().find(|&m| body.starts_with(m));
        let aligned = columns(line);
        let table = aligned && (previous_columns || lines.peek().is_some_and(|(s, _)| columns(s)));
        previous_columns = aligned;
        let keep = fence.is_some() || marker.is_some() || table || literal(line);
        if fence.is_none() {
            fence = marker;
        } else if fence == marker {
            fence = None;
        }
        if let Some((left, separator, hard)) = previous {
            if hard || keep || indented || body.is_empty() {
                out.push_str(separator);
            } else {
                join(&mut out, left, body, &words);
            }
        }
        if keep {
            out.push_str(line);
        } else if !body.is_empty() {
            if indented {
                out.push_str(indent);
            }
            prose(&mut out, body);
        }
        let left = line.trim_end();
        let complete = left
            .trim_end_matches(['”', '’', '"', '\'', '」', '』', '）', ')'])
            .ends_with(['。', '！', '？', '：', '.', '!', '?', ':']);
        previous = Some((
            left,
            end,
            keep || complete || left.is_empty() || end == "\u{2029}",
        ));
    }
    if let Some((_, end, _)) = previous {
        out.push_str(end);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_wrapped_chinese_and_mixed_scripts() {
        assert_eq!(
            clean(" 读  取\u{a0}中 文 ，\r\n 文 字 。 "),
            "读取中文，文字。"
        );
        assert_eq!(
            clean("使用\nPDF   Reader\n查 找， 第 2 页。"),
            "使用 PDF Reader 查找，第 2 页。"
        );
        assert_eq!(clean("《 读 本 》的“ 摘\n录 ”。"), "《读本》的“摘录”。");
        assert_eq!(clean("𠮷\n野家  📖 "), "𠮷野家 📖");
    }

    #[test]
    fn every_chinese_character_survives_wrapping_at_every_boundary() {
        let original = "阅读器《智能复制》按页处理（含扩展字𠮷），保留中文。";
        let wrapped = original
            .chars()
            .map(|c| c.to_string())
            .collect::<Vec<_>>()
            .join("\r\n");
        assert_eq!(clean(&wrapped), original);
        assert_eq!(clean("中-\r\n文"), "中-文");
    }

    #[test]
    fn windows_page_separators_continue_words_and_preserve_paragraphs() {
        assert_eq!(
            clean("This is a\r\nlong docu-\r\nment across\r\npages.\r\n\r\nA well-\r\nknown fact."),
            "This is a long document across pages.\r\n\r\nA well-known fact."
        );
        assert_eq!(
            clean("well-known wellknown well-\r\nknown"),
            "well-known wellknown well-known"
        );
    }

    #[test]
    fn combines_plain_lines_and_page_boundaries_but_keeps_paragraphs() {
        assert_eq!(clean("跨页的中\r\n文内容"), "跨页的中文内容");
        assert_eq!(
            clean("across\u{c}pages\rwith\nmixed\u{2028}breaks"),
            "across pages with mixed breaks"
        );
        assert_eq!(
            clean("一段。\r\n第二段\r\n\r\n第三段"),
            "一段。\r\n第二段\r\n\r\n第三段"
        );
        assert_eq!(clean("One.\nTwo!\nThree?\n"), "One.\nTwo!\nThree?\n");
        assert_eq!(clean("第一段\u{2029}第二段"), "第一段\u{2029}第二段");
        assert_eq!(
            clean("上一段\n　　下一\n段\n  Another\nparagraph"),
            "上一段\n　　下一段\n  Another paragraph"
        );
    }

    #[test]
    fn removes_discretionary_hyphens_with_or_without_a_break() {
        assert_eq!(clean("co\u{ad}operate"), "cooperate");
        assert_eq!(clean("inter\u{ad}  \r\n national"), "international");
        assert_eq!(clean("read\u{2}\ning"), "reading");
    }

    #[test]
    fn removes_only_supported_word_splits() {
        assert_eq!(
            clean("A docu-\nment with infor-\rmation"),
            "A document with information"
        );
        assert_eq!(clean("Examp-\nle of an example."), "Example of an example.");
        assert_eq!(
            clean("inter-\nnational and international"),
            "international and international"
        );
        assert_eq!(
            clean("well-\nknown, state-\nof-the-art and re-\nsign"),
            "well-known, state-of-the-art and re-sign"
        );
        assert_eq!(
            clean("A non‑\nbreaking word, ISO-\n9001"),
            "A non‑breaking word, ISO-9001"
        );
        assert_eq!(
            clean("PDF-\ning, user-\ndefined, a -\nb"),
            "PDF-ing, user-defined, a - b"
        );
        assert_eq!(clean("infor-\n\nmation"), "infor-\n\nmation");
        assert_eq!(
            clean("high-\nlevel and higher-level"),
            "high-level and higher-level"
        );
    }

    #[test]
    fn protects_lists_and_nested_indentation() {
        let list = "标题\n一、列表\n（1）甲\n2)  乙\n  - 缩进\n  * nested\n• 第三项\n④ 末项\n结束";
        assert_eq!(clean(list), list);
        assert_eq!(
            clean("Value\n3.14\nis approximate."),
            "Value 3.14 is approximate."
        );
    }

    #[test]
    fn protects_code_fences_and_source_lines() {
        let block = "def add(a, b):\n  return a  +  b\n\nx = add(1, 2)\nprint(x)";
        assert_eq!(clean(block), block);
        for fence in ["```", "~~~"] {
            let source =
                format!("{fence}rust\n// 注 释\nraw  data\n  \n{{\n    f();  \n}}\n{fence}");
            assert_eq!(clean(&source), source);
        }
    }

    #[test]
    fn protects_tabs_pipes_and_space_aligned_tables() {
        for table in [
            "Name\tAge\r\nA\t19\r\nB\t20",
            "| 单价 | 件数 |\n| --- | --- |\n| 100 |  1 |",
            "    A   B\n    1   2",
            "Item   Cost\nA      3.45\nBB     5.10",
        ] {
            assert_eq!(clean(table), table);
        }
    }

    #[test]
    fn handles_empty_and_many_short_lines_without_revisiting_output() {
        for s in ["", "\n", "\r\n\r\n", "single", "✍🏾"] {
            assert_eq!(clean(s), s);
        }
        let text = "文\r\n".repeat(20_000);
        assert_eq!(clean(&text), "文".repeat(20_000) + "\r\n");
    }
}
