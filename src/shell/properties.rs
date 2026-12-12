//! File details are requested from the active PDF worker only while this dialog is open.
use super::*;
use crate::protocol::DocumentProperties;
use nsh_core::{EllipsizeMode, element::Text};

pub(super) const PANEL_HEIGHT: f32 = 396.;
const MIN_HEIGHT: f32 = 310.;

// Keep all ten values visible at the minimum reader size without shrinking text.
struct Spacing {
    header: f32,
    file: f32,
    gap: f32,
    row: f32,
    bottom: f32,
}

fn spacing_for(height: f32) -> Spacing {
    let height = height.clamp(MIN_HEIGHT, PANEL_HEIGHT);
    let t = (height - MIN_HEIGHT) / (PANEL_HEIGHT - MIN_HEIGHT);
    let fit = |min: f32, max: f32| (min + (max - min) * t).round();
    let header = fit(44., popup::HEADER_HEIGHT);
    let file = fit(46., 56.);
    let gap = fit(4., 8.);
    let bottom = fit(8., 12.);
    // Two borders, two rules with a gap on each side, and eight detail rows.
    let row = (height - header - file - bottom - 4. - 4. * gap) / 8.;
    Spacing {
        header,
        file,
        gap,
        row,
        bottom,
    }
}

fn spacing() -> Spacing {
    spacing_for(popup::available_height())
}

#[derive(Default, PartialEq)]
pub(super) struct Panel {
    token: u64,
    open: bool,
    data: Option<DocumentProperties>,
}

impl Ui {
    pub(super) fn properties_open(self) -> bool {
        self.properties.with(|p| p.open)
    }

    pub(super) fn show_properties(self) {
        if self.state.with(|s| s.count == 0) || !self.prepare_dialog() {
            return;
        }
        let token = self.properties.with(|p| p.token.wrapping_add(1));
        self.properties.set(Panel {
            token,
            open: true,
            data: None,
        });
        self.viewport.command("properties", json!(token));
    }

    pub(super) fn hide_properties(self) {
        if self.properties_open() {
            let token = self.properties.with(|p| p.token);
            self.properties.set(Panel {
                token,
                ..Default::default()
            });
        }
    }

    pub(super) fn receive_properties(self, value: &Value) {
        let Ok((token, data)) = <(u64, DocumentProperties)>::deserialize(value) else {
            self.hide_properties();
            return;
        };
        // A closed dialog must not reappear on a late reply, even on the same tab.
        if self.properties.with(|p| p.open && p.token == token) {
            self.properties.set(Panel {
                token,
                open: true,
                data: Some(data),
            });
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
        .number_of_lines(1u32)
        .text_overflow(EllipsizeMode::Middle)
        .text_size(px(BODY))
        .text_color(INK)
        .tooltip(tabs::tab_hint(value))
}

fn group(rows: [(String, String); 4]) -> View {
    view()
        .flex_none()
        .child(view().h(px(1.)).my(|| px(spacing().gap)).bg(popup::RULE))
        .children(rows.into_iter().map(|(label, value)| {
            let value = if value.is_empty() {
                text("—").text_size(px(BODY)).text_color(SUBTLE)
            } else {
                value_text(value)
            };
            row()
                .flex_none()
                .h(|| px(spacing().row))
                .child(
                    text(label)
                        .w(px(120.))
                        .flex_none()
                        .text_size(px(BODY))
                        .text_color(SUBTLE),
                )
                .child(value.flex_1())
        }))
}

fn details(ui: Ui) -> View {
    let Some(rows) = property_rows(ui) else {
        return view().py(px(40.)).items_center().child(
            text(|| t!("reader.loading"))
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
        .px(px(popup::INSET))
        .pb(|| px(spacing().bottom))
        .child(
            row()
                .flex_none()
                .h(|| px(spacing().file))
                .gap(px(12.))
                .child(icon(Icon::Document, 28., ACCENT))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.))
                        .gap(px(4.))
                        .child(
                            value_text(name)
                                .text_size(px(HEADING))
                                .font_weight(FontWeight::SEMIBOLD),
                        )
                        .child(value_text(path).text_color(SUBTLE)),
                ),
        )
        .child(group([bytes, version, count, size]))
        .child(group([title, author, created, modified]))
}

fn copy(ui: Ui) {
    let Some(rows) = property_rows(ui) else {
        return;
    };
    let text = rows
        .into_iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(key, value)| format!("{key}\t{value}"))
        .collect::<Vec<_>>()
        .join("\r\n");
    drop(set_clipboard_text(text));
}

pub(super) fn dialog(ui: Ui) -> Dialog {
    let close = move || ui.hide_properties();
    let header = popup::header(|| t!("properties.title"))
        .h(|| px(spacing().header))
        .child(
            popup::icon_button(Icon::Copy, || t!("properties.copy"), move || copy(ui))
                .disabled(move || ui.properties.with(|p| p.data.is_none())),
        )
        .child(popup::icon_button(
            Icon::Close,
            || t!("properties.close"),
            close,
        ));
    let panel = popup::surface().max_w(px(520.)).child(header).child(
        scroll()
            .flex_1()
            .min_h(px(0.))
            .child(dynamic(move || details(ui))),
    );
    popup::dialog("properties.title", PANEL_HEIGHT, close, panel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_groups_fit_without_clipping_the_last_row() {
        for height in 310..=520 {
            let height = height as f32;
            let s = spacing_for(height);
            let used = s.header + s.file + 2. * (1. + 2. * s.gap + 4. * s.row) + s.bottom + 2.;
            assert_eq!(used, height.min(PANEL_HEIGHT));
            assert!(s.row >= 24. && s.header >= 44. && s.file >= 46.);
        }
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
