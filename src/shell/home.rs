//! Home reads only the local list of paths. Even a disconnected drive must
//! not delay displaying the page or cause a PDF to be opened in the background.
use super::*;
use nsh_core::EllipsizeMode;

const ROW_HOVER: AdaptiveColor = AdaptiveColor::rgb(0xe5eaf2, 0x252931);
const RULE: AdaptiveColor = AdaptiveColor::rgb(0xdce1ea, 0x30343e);
const GUTTER: f32 = 12.;

fn header(ui: Ui) -> View {
    row()
        .flex_none()
        .px(px(GUTTER))
        .justify_between()
        .child(
            view()
                .gap(px(6.))
                .child(
                    row().gap(px(10.)).child(logo().size(px(32.))).child(
                        text(TITLE)
                            .text_size(px(24.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(INK),
                    ),
                )
                .child(
                    text(move || {
                        let key = ui.key_label("mod+o");
                        if key.is_empty() {
                            t!("home.drop_only")
                        } else {
                            t!("home.drop_hint", key = key)
                        }
                    })
                    .text_size(px(CONTROL))
                    .text_color(SUBTLE),
                ),
        )
        .child(
            action(
                move || ui.key_hint("mod+o", t!("common.open_pdf_hint")),
                move || ui.pick(),
            )
            .flex_row()
            .w(px(132.))
            .h(px(40.))
            .gap(px(9.))
            .bg(rgb(0x4056c5))
            .hover(|s| s.bg(rgb(0x344ab5)))
            .active(|s| s.bg(rgb(0x2d3e99)))
            .child(icon(Icon::Open, 18., rgb(0xffffff)))
            .child(
                text(|| t!("common.open_pdf"))
                    .text_size(px(BODY))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(0xffffff)),
            ),
        )
}

fn percentage(page: usize, count: usize) -> String {
    // Never report completion before the last page, even in very long books.
    match page * 100 / count {
        0 => "<1%".into(),
        percent => format!("{percent}%"),
    }
}

pub(super) fn progress(
    page: usize,
    count: usize,
    hint_text: impl Fn() -> String + Copy + 'static,
) -> View {
    view()
        .flex_none()
        .w(px(52.))
        .gap(px(4.))
        .label(hint_text)
        .tooltip(hint(hint_text))
        .child(
            text(percentage(page, count))
                .text_right()
                .text_size(px(CONTROL))
                .text_color(SUBTLE),
        )
        .child(
            view().h(px(3.)).bg(LINE).rounded_full().child(
                view()
                    .w(px((52. * page as f32 / count as f32).max(2.)))
                    .h_full()
                    .rounded_full()
                    .bg(ACCENT),
            ),
        )
}

fn file_row(ui: Ui, path: &Path, opened: bool, narrow: bool) -> View {
    let name = file_label(path);
    let full = path.to_string_lossy().into_owned();
    let folder = path.parent().unwrap_or(path).to_string_lossy().into_owned();
    let open = path.to_owned();
    let remove = path.to_owned();
    let dismiss = action(
        || t!("recent.remove"),
        move || {
            ui.update_recent(|files| files.remove(&remove));
        },
    )
    .label(t!("recent.remove_file", name = name))
    .size(px(30.))
    .opacity(0.)
    .group_hover(|s| s.opacity(1.))
    .group_focus_within(|s| s.opacity(1.))
    .hover(|s| s.bg(PRESSED))
    .child(icon(Icon::Close, 16., SUBTLE));

    let title = row()
        .min_w(px(0.))
        .gap(px(10.))
        .child(
            text(name)
                .min_w(px(0.))
                .flex_shrink(1.)
                .number_of_lines(1u32)
                .text_overflow(EllipsizeMode::Middle)
                .text_size(px(BODY))
                .text_color(INK),
        )
        .when(opened, |title| {
            title.child(
                text(|| t!("home.open"))
                    .flex_none()
                    .text_size(px(CONTROL))
                    .text_color(ACCENT),
            )
        });
    let location = caption(folder)
        .number_of_lines(1u32)
        .text_overflow(EllipsizeMode::Middle)
        .text_color(SUBTLE)
        .tooltip(tabs::tab_hint(full.clone()));
    let details = if narrow {
        view().gap(px(3.)).child(title).child(location)
    } else {
        row()
            .gap(px(20.))
            .child(title.flex_1())
            .child(location.max_w(px(218.)).text_right())
    };
    let mut file = row()
        .h_full()
        .flex_1()
        .min_w(px(0.))
        .px(px(GUTTER))
        .gap(px(12.))
        .cursor_pointer()
        .rounded(px(8.))
        .role(AccessibilityRole::Button)
        .label(full)
        .focus_visible(|s| s.inset_ring(px(2.)).inset_ring_color(ACCENT))
        .on_press(move || ui.open(&open))
        .child(icon(
            Icon::Document,
            20.,
            if opened { ACCENT } else { SUBTLE },
        ))
        .child(details.flex_1().min_w(px(0.)));
    if let Some((page, count)) = ui.reading_progress(path) {
        file = file.child(progress(page, count, move || {
            t!("home.progress", page = page, count = count)
        }));
    }
    // Keep the remove button in the tab order without shifting the filename.
    row()
        .group()
        .h(px(if narrow { 58. } else { 48. }))
        .flex_none()
        .pr(px(GUTTER))
        .rounded(px(8.))
        .hover(|s| s.bg(ROW_HOVER))
        .child(file)
        .child(dismiss)
}

fn history(ui: Ui, narrow: bool) -> View {
    ui.recent.with(|files| {
        if files.paths().is_empty() {
            let msg = if ui.remember_recent.get() {
                t!("home.empty")
            } else {
                t!("home.disabled")
            };
            return row()
                .h(px(58.))
                .pl(px(GUTTER))
                .child(text(msg).text_size(px(CONTROL)).text_color(SUBTLE));
        }
        ui.tabs.with(|(tabs, _)| {
            view().children(files.paths().iter().map(|path| {
                let opened = tabs.iter().flatten().any(|p| recent::same_path(p, path));
                file_row(ui, path, opened, narrow)
            }))
        })
    })
}

pub(super) fn page(ui: Ui) -> View {
    let narrow = computed(|| window().width.0 < 760.);
    let controls = row().gap(px(6.));
    #[cfg(feature = "pro")]
    let controls = controls.child(stats::shortcut(ui));
    let controls = controls.child(when(
        move || ui.recent.with(|files| !files.paths().is_empty()),
        move || tab_menu::clear_recent(ui),
    ));
    let list = scroll()
        .flex_1()
        .min_h(px(0.))
        .child(dynamic(move || history(ui, narrow.get())));
    view()
        .absolute()
        .inset(px(0.))
        .bg(AdaptiveColor::rgb(0xf3f5f9, 0x17191e))
        .items_center()
        .px(px(24.))
        .pt(|| px(((window().height.0 - 340.) * 0.20).clamp(14., 112.)))
        .pb(px(16.))
        .child(
            view()
                .w_full()
                .max_w(px(744.))
                .flex_1()
                .min_h(px(0.))
                .child(header(ui))
                .child(
                    row()
                        .flex_none()
                        .mt(|| px(if window().height.0 < 500. { 10. } else { 30. }))
                        .ml(px(GUTTER))
                        .mr(px(GUTTER))
                        .mb(px(4.))
                        .h(px(38.))
                        .border_b_1()
                        .border_color(RULE)
                        .justify_between()
                        .child(
                            text(|| t!("home.recent"))
                                .text_size(px(BODY))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(INK),
                        )
                        .child(controls),
                )
                .child(list),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_last_page_shows_full_progress() {
        assert_eq!(percentage(1, 1), "100%");
        assert_eq!(percentage(1, 139), "<1%");
        assert_eq!(percentage(12, 24), "50%");
        assert_eq!(percentage(199_999, 200_000), "99%");
    }
}
