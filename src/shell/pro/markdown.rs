//! Model output is untrusted. Render only NSH's native text and layout nodes.
use super::*;
use nsh_base::text_view::{
    Block, Document, Inline, MarkdownOptions, Parser, PartStyle, TextViewLinks, TextViewStyles,
    text_view,
};
use nsh_core::element::StyleRefinement;

const MAX_BYTES: usize = 24 * 1024;
const MAX_NODES: usize = 384;

pub(super) fn answer(source: String, streaming: bool) -> View {
    let body = view().min_w(px(0.)).selectable(true);
    let Some(document) = parse(&source, streaming) else {
        return body.child(
            text(source)
                .text_size(px(HEADING))
                .line_height(px(21.))
                .text_color(INK),
        );
    };
    body.child(
        text_view()
            .document(document)
            .styles(styles())
            .selectable(true)
            .links(TextViewLinks::Report)
            .context_menu(Vec::new())
            .min_w(px(0.))
            .gap(px(8.))
            .text_size(px(HEADING))
            .line_height(px(21.))
            .text_color(INK),
    )
}

fn styles() -> TextViewStyles {
    let style = StyleRefinement::default;
    let part = |s: StyleRefinement| Some(PartStyle(s.into()));
    let heading = |size: f32| {
        part(
            style()
                .text_size(px(size))
                .line_height(px(size + 7.))
                .mt(px(3.))
                .letter_spacing(px(0.)),
        )
    };
    TextViewStyles {
        heading: heading(15.),
        heading1: heading(17.),
        heading2: heading(16.),
        blockquote: part(style().ps(px(9.)).border_color(ACCENT).text_color(SUBTLE)),
        list_marker: part(style().text_color(SUBTLE)),
        code: part(style().bg(TINT).text_color(INK).text_size(px(BODY))),
        code_block: part(style().bg(CAPSULE).border_color(LINE).rounded(px(6.))),
        code_block_code: part(style().p(px(8.)).text_size(px(BODY)).line_height(px(19.))),
        table: part(style().text_size(px(BODY)).line_height(px(19.))),
        table_grid: part(style().border_color(LINE)),
        table_cell: part(style().px(px(7.)).py(px(5.)).border_color(LINE)),
        table_header_cell: part(style().bg(CAPSULE).font_weight(FontWeight::SEMIBOLD)),
        rule: part(style().border_color(LINE)),
        ..Default::default()
    }
}

fn parse(source: &str, streaming: bool) -> Option<Document> {
    // Bound parsing work before allocating a tree, including very wide tables
    // (the parser pads every row to the width of the header).
    if source.len() > MAX_BYTES
        || source.lines().count() > 256
        || source
            .lines()
            .any(|line| line.matches(['|', '>', '[']).count() > 64)
    {
        return None;
    }
    let mut doc = Parser::new()
        .options(MarkdownOptions {
            html: false,
            images: false,
            links: false,
            math: false,
            preserve_line_breaks: true,
            // Repair partial Markdown only while receiving tokens. A final
            // [1] is a citation, not the start of an unfinished hyperlink.
            streaming,
            ..Default::default()
        })
        .markdown(source);
    let mut budget = MAX_NODES;
    blocks(&mut doc.blocks, &mut budget)?;
    for note in &mut doc.footnotes {
        blocks(&mut note.children, &mut budget)?;
    }
    (!doc.blocks.is_empty()).then_some(doc)
}

// One budget for all nested content. Unknown nodes fall back to a single
// plain text view, so a future parser extension cannot load a resource.
fn blocks(nodes: &mut [Block], budget: &mut usize) -> Option<()> {
    *budget = budget.checked_sub(nodes.len())?;
    for block in nodes {
        match block {
            Block::Paragraph { content, .. } | Block::Heading { content, .. } => {
                spans(content, budget)?;
            }
            Block::Blockquote { children, .. } => blocks(children, budget)?,
            Block::List { items, .. } => {
                *budget = budget.checked_sub(items.len())?;
                for item in items {
                    blocks(&mut item.children, budget)?;
                }
            }
            Block::CodeBlock(code) => code.wrap = true,
            Block::Table(table) => {
                for row in std::iter::once(&table.head).chain(&table.rows) {
                    *budget = budget.checked_sub(row.len())?;
                    for cell in row {
                        spans(&cell.content, budget)?;
                    }
                }
            }
            Block::Rule => {}
            _ => return None,
        }
    }
    Some(())
}

fn spans(nodes: &[Inline], budget: &mut usize) -> Option<()> {
    *budget = budget.checked_sub(nodes.len())?;
    for inline in nodes {
        match inline {
            Inline::Strong { content }
            | Inline::Emphasis { content }
            | Inline::Strikethrough { content } => spans(content, budget)?,
            Inline::Text { .. }
            | Inline::Code { .. }
            | Inline::Break
            | Inline::FootnoteReference { .. } => {}
            _ => return None,
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_blocks_keep_structure_and_wrap_fenced_code() {
        let raw = "# 结论\n\n**重点** 和 `x`\n\n1. First\n2. 第二项\n\n> 摘录\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n```rust\n";
        let code = "x".repeat(500);
        let doc = parse(&format!("{raw}{code}\n```"), false).unwrap();
        let [
            Block::Heading { .. },
            Block::Paragraph { content, .. },
            Block::List { items, .. },
            Block::Blockquote { .. },
            Block::Table(table),
            Block::CodeBlock(block),
        ] = doc.blocks.as_slice()
        else {
            panic!("unexpected native Markdown blocks");
        };
        assert!(matches!(content.first(), Some(Inline::Strong { .. })));
        assert!(matches!(content.last(), Some(Inline::Code { .. })));
        assert_eq!(items.len(), 2);
        assert_eq!(table.columns(), 2);
        assert!(block.wrap);
        assert_eq!(block.code, code);
    }

    #[test]
    fn partial_emphasis_and_open_fences_remain_readable_during_streaming() {
        assert_eq!(parse("Some **bold", true), parse("Some **bold**", true));
        let doc = parse("```rust\nlet a = **b", true).unwrap();
        assert!(
            matches!(doc.blocks.as_slice(), [Block::CodeBlock(c)] if c.wrap && c.code == "let a = **b")
        );
    }

    #[test]
    fn links_and_images_only_leave_text_and_html_stays_literal() {
        let doc = parse("**[手册](https://example.org)** ![插图](file:///private.png)\n\n<img src=\"https://example.org/track\">", false).unwrap();
        let plain = doc.plain_text();
        assert!(plain.contains("手册") && plain.contains("插图"));
        assert!(!plain.contains("private.png"));
        assert!(plain.contains("<img"));
        assert!(
            spans(
                &[Inline::Image(nsh_base::text_view::Image::new("file:///a"))],
                &mut 8
            )
            .is_none()
        );
    }

    #[test]
    fn oversized_or_highly_fragmented_replies_use_plain_text() {
        assert!(parse(&"a".repeat(MAX_BYTES + 1), false).is_none());
        assert!(parse(&"- a\n".repeat(200), true).is_none());
        assert!(parse(&"| x ".repeat(100), false).is_none());
    }

    #[test]
    fn completed_answer_preserves_the_trailing_source_number() {
        let doc = parse("第一点 [1]，第二点 [2]", false).unwrap();
        assert!(doc.plain_text().contains("第一点 [1]，第二点 [2]"));
    }
}
