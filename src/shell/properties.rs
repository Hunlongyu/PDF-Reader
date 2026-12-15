//! Request metadata only for the visible properties tab and its current page.
use super::*;
use crate::protocol::DocumentProperties;
use nsh_core::{EllipsizeMode, element::Text};

#[derive(Clone, Default, PartialEq)]
pub(super) struct Panel {
    token: u64,
    page: Option<usize>,
    data: Option<DocumentProperties>,
    failed: bool,
}

impl Panel {
    fn target(&mut self, page: Option<usize>) {
        self.token = self.token.wrapping_add(1);
        self.page = page;
        self.failed = false;
        if let Some(page) = page {
            // Keep stable document fields and the scroll position during page turns.
            if let Some(data) = &mut self.data {
                data.page = page;
                data.size = None;
            }
        } else {
            self.data = None;
        }
    }

    fn accept(&mut self, token: u64, data: Option<DocumentProperties>) {
        if self.token == token && self.page.is_some() {
            self.data = data.filter(|d| Some(d.page) == self.page);
            self.failed = self.data.is_none();
        }
    }
}

impl Ui {
    pub(super) fn reset_properties(self) {
        self.properties.update(|p| p.target(None));
        self.properties_revision.update(|r| *r = r.wrapping_add(1));
    }

    pub(super) fn watch_properties(self) {
        // A switch between two shell tools does not change viewport geometry.
        // The same file may also be replaced without changing the page number.
        let target = computed(move || {
            let revision = self.properties_revision.get();
            if self.panel.active() != Some(panel::Tab::Properties)
                || self.password.with(Option::is_some)
            {
                return None;
            }
            self.state.with(|s| {
                (s.panel_width > 0 && !s.results_open && s.page > 0 && s.page <= s.count)
                    .then(|| (revision, s.page - 1))
            })
        });
        effect(move || {
            let page = target.get().map(|(_, page)| page);
            let turning = self.properties.with_untracked(|p| p.data.is_some());
            self.properties.update(|p| p.target(page));
            let Some(page) = page else { return };
            let token = self.properties.with_untracked(|p| p.token);
            // Coalesce quick scrolls before asking PDFium for the exact size.
            set_timeout(
                Duration::from_millis(if turning { 80 } else { 0 }),
                move || {
                    if self.properties.with_untracked(|p| p.token == token) {
                        self.viewport.command("properties", json!([token, page]));
                    }
                },
            );
        });
    }

    pub(super) fn receive_properties(self, value: &Value) {
        let Some(token) = value[0].as_u64() else {
            return;
        };
        if self.properties.with_untracked(|p| p.token == token) {
            let data = DocumentProperties::deserialize(&value[1]).ok();
            self.properties.update(move |p| p.accept(token, data));
        }
    }
}

fn file_size(bytes: u64) -> String {
    let mut value = bytes as f64;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB"] {
        if value < 1024. {
            return if unit == "B" {
                format!("{bytes} B")
            } else {
                format!("{value:.2} {unit}  ({bytes} B)")
            };
        }
        value /= 1024.;
    }
    format!("{bytes} B")
}

// Preserve the document's time zone and precision. Nonstandard dates are
// still useful to readers, so show those as supplied by the PDF.
fn pdf_date(raw: &str) -> String {
    let value = raw.strip_prefix("D:").unwrap_or(raw);
    let end = value.bytes().take_while(u8::is_ascii_digit).count();
    if !matches!(end, 4 | 6 | 8 | 10 | 12 | 14) {
        return raw.to_owned();
    }
    let (date, zone) = value.split_at(end);
    let mut result = date[..4].to_owned();
    for (idx, separator) in [(4, '-'), (6, '-'), (8, ' '), (10, ':'), (12, ':')] {
        if let Some(pair) = date.get(idx..idx + 2) {
            result.push(separator);
            result.push_str(pair);
        }
    }
    match zone {
        "" => {}
        "Z" => result.push_str(" UTC"),
        z if z.starts_with(['+', '-']) => {
            let offset = z[1..].replace(['\'', ':'], "");
            if offset.len() != 4 || !offset.bytes().all(|b| b.is_ascii_digit()) {
                return raw.to_owned();
            }
            result.push_str(&format!(" UTC{}{}:{}", &z[..1], &offset[..2], &offset[2..]));
        }
        _ => return raw.to_owned(),
    }
    result
}

fn dimensions((w, h): (f32, f32)) -> String {
    const MM_PER_PT: f32 = 25.4 / 72.;
    format!("{:.1} × {:.1} mm", w * MM_PER_PT, h * MM_PER_PT)
}

fn fields(path: &Path, data: &DocumentProperties) -> [(String, String); 10] {
    let version = data
        .version
        .map(|v| format!("{}.{}", v / 10, v % 10))
        .unwrap_or_default();
    [
        (t!("properties.file"), file_label(path)),
        (t!("properties.path"), path.to_string_lossy().into_owned()),
        (t!("properties.bytes"), file_size(data.bytes)),
        (t!("properties.title_field"), data.title.clone()),
        (t!("properties.author"), data.author.clone()),
        (t!("properties.created"), pdf_date(&data.created)),
        (t!("properties.modified"), pdf_date(&data.modified)),
        (t!("properties.version"), version),
        (t!("properties.count"), data.count.to_string()),
        (
            t!("properties.size", page = data.page + 1),
            data.size.map(dimensions).unwrap_or_default(),
        ),
    ]
}

fn property_rows(ui: Ui) -> Option<[(String, String); 10]> {
    ui.properties.with(|p| {
        let data = p.data.as_ref()?;
        ui.tabs.with(|(paths, active)| {
            let path = paths.get(*active)?.as_deref()?;
            Some(fields(path, data))
        })
    })
}

fn value_text(value: String) -> Text {
    text(value.clone())
        .min_w(px(0.))
        .text_size(px(BODY))
        .text_color(INK)
        .tooltip(hint(value).max_w(px(420.)))
}

fn group(rows: [(String, String); 4], stacked: bool) -> View {
    view()
        .flex_none()
        .gap(px(12.))
        .child(view().h(px(1.)).bg(popup::RULE))
        .children(rows.into_iter().map(|(label, value)| {
            let label = text(label).text_size(px(CONTROL)).text_color(SUBTLE);
            let value = if value.is_empty() {
                text("—").text_size(px(BODY)).text_color(SUBTLE)
            } else {
                value_text(value).number_of_lines(4u32)
            };
            if stacked {
                view().gap(px(3.)).child(label).child(value)
            } else {
                view()
                    .flex_row()
                    .gap(px(10.))
                    .child(label.w(px(96.)).flex_none())
                    .child(value.flex_1())
            }
        }))
}

fn details(ui: Ui, stacked: bool) -> View {
    let Some(rows) = property_rows(ui) else {
        return view().py(px(40.)).items_center().child(
            text(move || {
                t!(if ui.properties.with(|p| p.failed) {
                    "properties.failed"
                } else {
                    "reader.loading"
                })
            })
            .text_color(SUBTLE)
            .text_size(px(BODY)),
        );
    };
    let [
        (_, name),
        (_, path),
        bytes,
        title,
        author,
        created,
        modified,
        version,
        count,
        size,
    ] = rows;
    view()
        .selectable(true)
        .px(px(14.))
        .pt(px(10.))
        .pb(px(18.))
        .gap(px(15.))
        .child(
            view()
                .gap(px(4.))
                .child(
                    row()
                        .gap(px(7.))
                        .child(icon(Icon::Document, 21., ACCENT))
                        .child(
                            value_text(name)
                                .flex_1()
                                .number_of_lines(1u32)
                                .text_overflow(EllipsizeMode::Middle)
                                .text_size(px(HEADING))
                                .font_weight(FontWeight::SEMIBOLD),
                        )
                        .child(
                            action(|| t!("properties.copy"), move || copy(ui))
                                .size(px(28.))
                                .child(icon(Icon::Copy, 16., SUBTLE)),
                        ),
                )
                .child(
                    value_text(path)
                        .number_of_lines(3u32)
                        .text_size(px(CONTROL))
                        .text_color(SUBTLE),
                ),
        )
        .child(group([bytes, version, count, size], stacked))
        .child(group([title, author, created, modified], stacked))
}

fn clipboard_text(rows: impl IntoIterator<Item = (String, String)>) -> String {
    rows.into_iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(key, value)| format!("{key}\t{value}"))
        .collect::<Vec<_>>()
        .join("\r\n")
}

fn copy(ui: Ui) {
    if let Some(rows) = property_rows(ui) {
        drop(set_clipboard_text(clipboard_text(rows)));
    }
}

pub(super) fn content(ui: Ui) -> View {
    // A narrow panel needs the whole line for timestamps and long titles.
    let stacked = computed(move || ui.state.with(|s| s.panel_width < 360));
    let position = ui.panel.properties_y;
    let node = element_ref();
    let saved = std::cell::Cell::new(position.get());
    watch_scroll(
        move || node.node(),
        move |e| {
            if e.size.height.0 <= 0. || !ui.properties.with_untracked(|p| p.data.is_some()) {
                return;
            }
            // The first layout only contains the loading label.
            let max = (e.content_size.height.0 - e.size.height.0).max(0.);
            if max > 0. && saved.get() > 0. {
                node.scroll_to(point(px(0.), px(saved.take().min(max))), false);
            } else if saved.get() == 0. {
                position.replace(e.offset.y.0.max(0.));
            }
        },
    );
    view().flex_1().min_h(px(0.)).child(
        scroll()
            .element_ref(&node)
            .flex_1()
            .min_h(px(0.))
            .child(dynamic(move || details(ui, stacked.get()))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_property_replies_cannot_replace_another_page_or_document() {
        let reply = |page| {
            Some(DocumentProperties {
                bytes: 2048,
                title: "Example".into(),
                author: String::new(),
                created: String::new(),
                modified: String::new(),
                version: Some(14),
                page,
                count: 3,
                size: Some((612., 792.)),
            })
        };
        let mut panel = Panel::default();
        panel.target(Some(1));
        let first = panel.token;
        panel.accept(first, reply(1));
        assert!(panel.data.as_ref().unwrap().size.is_some());
        panel.target(Some(2));
        let second = panel.token;
        panel.accept(first, reply(1));
        assert_eq!(panel.data.as_ref().unwrap().page, 2);
        assert_eq!(panel.data.as_ref().unwrap().size, None);
        panel.accept(second, reply(2));
        assert_eq!(panel.data.as_ref().unwrap().size, Some((612., 792.)));
        panel.target(None);
        panel.target(Some(2));
        panel.accept(second, reply(2));
        assert!(panel.data.is_none());
        panel.accept(panel.token, reply(1));
        assert!(panel.data.is_none() && panel.failed);
    }

    #[test]
    fn clipboard_preserves_long_values_and_omits_missing_metadata() {
        let path = format!("/docs/{}/report.pdf", "research/".repeat(28));
        let rows = [
            ("Path".into(), path.clone()),
            ("Author".into(), String::new()),
            ("Pages".into(), "42".into()),
        ];
        assert_eq!(clipboard_text(rows), format!("Path\t{path}\r\nPages\t42"));
    }

    #[test]
    fn document_dates_preserve_precision_zone_and_nonstandard_values() {
        assert_eq!(pdf_date("D:2026"), "2026");
        assert_eq!(pdf_date("20260902"), "2026-09-02");
        assert_eq!(pdf_date("D:20200101010101Z"), "2020-01-01 01:01:01 UTC");
        assert_eq!(
            pdf_date("D:20261212181427+08'00'"),
            "2026-12-12 18:14:27 UTC+08:00"
        );
        assert_eq!(pdf_date("2021-05-01"), "2021-05-01");
        assert_eq!(pdf_date("D:2021+中"), "D:2021+中");
        assert_eq!(pdf_date(""), "");
    }

    #[test]
    fn sizes_preserve_orientation_and_large_file_lengths() {
        assert_eq!(dimensions((792., 612.)), "279.4 × 215.9 mm");
        assert_eq!(file_size(876), "876 B");
        assert_eq!(file_size(1 << 32), "4.00 GiB  (4294967296 B)");
    }
}
