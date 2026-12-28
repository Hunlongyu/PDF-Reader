//! The document owns the options. Only the foreground document can own a job.
use super::*;
use crate::printing::{Job, parse_pages};
use nsh_core::EllipsizeMode;

const ERROR: AdaptiveColor = AdaptiveColor::rgb(0xb7352c, 0xff9c94);
const MAX_COPIES: u16 = 99;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    All,
    Current,
    Custom,
}

pub(super) struct Draft {
    scope: Scope,
    range: String,
    copies: String,
    fit: bool,
    auto_rotate: bool,
    grayscale: bool,
}

impl Default for Draft {
    fn default() -> Self {
        Self {
            scope: Scope::All,
            range: String::new(),
            copies: "1".into(),
            fit: true,
            auto_rotate: true,
            grayscale: false,
        }
    }
}

fn copies(text: &str) -> Result<u16, &'static str> {
    text.trim()
        .parse::<u16>()
        .ok()
        .filter(|n| (1..=MAX_COPIES).contains(n))
        .ok_or("print.invalid_copies")
}

// Keep contiguous ranges lazy. Rendering the summary for a large book should
// not allocate a vector for every page, particularly while scrolling.
enum Pages {
    Contiguous(std::ops::Range<usize>),
    Custom(Vec<usize>),
}

impl Pages {
    fn len(&self) -> usize {
        match self {
            Self::Contiguous(range) => range.len(),
            Self::Custom(pages) => pages.len(),
        }
    }

    fn into_vec(self) -> Vec<usize> {
        match self {
            Self::Contiguous(range) => range.collect(),
            Self::Custom(pages) => pages,
        }
    }
}

impl Scope {
    fn pages(self, range: &str, page: usize, count: usize) -> Result<Pages, &'static str> {
        match self {
            Self::All if count > 0 => Ok(Pages::Contiguous(0..count)),
            // The toolbar is one-based, the renderer is zero-based.
            Self::Current if (1..=count).contains(&page) => Ok(Pages::Contiguous(page - 1..page)),
            Self::Custom => parse_pages(range, count).map(Pages::Custom),
            _ => Err("print.invalid_range"),
        }
    }
}

#[derive(Default, PartialEq, Clone)]
struct Status {
    phase: String,
    done: usize,
    total: usize,
}

impl Status {
    fn busy(&self) -> bool {
        matches!(
            self.phase.as_str(),
            "print.waiting" | "print.progress" | "print.cancelling"
        )
    }
}

#[derive(Clone, Copy)]
pub(super) struct Panel {
    scope: Signal<Scope>,
    range: Signal<String>,
    copies: Signal<String>,
    fit: Signal<bool>,
    auto_rotate: Signal<bool>,
    grayscale: Signal<bool>,
    status: Signal<Status>,
}

impl Panel {
    pub(super) fn new() -> Self {
        let draft = Draft::default();
        Self {
            scope: signal(draft.scope),
            range: signal(draft.range),
            copies: signal(draft.copies),
            fit: signal(draft.fit),
            auto_rotate: signal(draft.auto_rotate),
            grayscale: signal(draft.grayscale),
            status: signal(Status::default()),
        }
    }

    pub(super) fn snapshot(self) -> Draft {
        Draft {
            scope: self.scope.get_untracked(),
            range: self.range.get_untracked(),
            copies: self.copies.get_untracked(),
            fit: self.fit.get_untracked(),
            auto_rotate: self.auto_rotate.get_untracked(),
            grayscale: self.grayscale.get_untracked(),
        }
    }

    pub(super) fn restore(self, draft: Draft) {
        self.scope.set(draft.scope);
        self.range.set(draft.range);
        self.copies.set(draft.copies);
        self.fit.set(draft.fit);
        self.auto_rotate.set(draft.auto_rotate);
        self.grayscale.set(draft.grayscale);
        self.status.set(Status::default());
    }

    pub(super) fn refreshed(self) {
        // A reload can follow the terminal notification immediately. Preserve
        // it and revalidate the user's selection against the new page count.
        if self.status.with_untracked(Status::busy) {
            self.status.set(Status {
                phase: "print.changed".into(),
                ..Status::default()
            });
        } else if !self
            .status
            .with_untracked(|s| matches!(s.phase.as_str(), "print.changed" | "print.failed"))
        {
            self.status.set(Status::default());
        }
    }

    pub(super) fn receive(self, value: &Value) {
        let Ok((phase, done, total)) = <(String, usize, usize)>::deserialize(value) else {
            return;
        };
        let next = Status { phase, done, total };
        // Ignore a queued notification after switching books. While cancellation
        // is pending only the final result may replace the cancelling state.
        if self
            .status
            .with_untracked(|s| s.busy() && !(s.phase == "print.cancelling" && next.busy()))
        {
            self.status.set(next);
        }
    }

    fn edit<T: 'static>(self, input: Signal<T>, value: T) {
        if !self.status.with_untracked(Status::busy) {
            self.status.set(Status::default());
            input.set(value);
        }
    }

    fn start(self, ui: Ui, document: &Path) {
        if self.status.with_untracked(Status::busy)
            || ui.dialog_open()
            || ui.password.with(Option::is_some)
            || ui.picker.get()
            || ui.panel.active() != Some(panel::Tab::Print)
            || !ui.tabs.with_untracked(|(paths, i)| {
                paths.get(*i).and_then(Option::as_deref) == Some(document)
            })
        {
            return;
        }
        let draft = self.snapshot();
        let (page, count) = ui.state.with_untracked(|s| (s.page, s.count));
        let Ok(pages) = draft.scope.pages(&draft.range, page, count) else {
            return;
        };
        let Ok(copies) = copies(&draft.copies) else {
            return;
        };
        self.status.set(Status {
            phase: "print.waiting".into(),
            done: 0,
            total: pages.len(),
        });
        ui.viewport.command(
            "print",
            json!([
                document,
                Job {
                    title: String::new(),
                    owner: 0,
                    pages: pages.into_vec(),
                    copies,
                    fit: draft.fit,
                    auto_rotate: draft.auto_rotate,
                    grayscale: draft.grayscale,
                }
            ]),
        );
    }
}

fn label(key: &'static str) -> nsh_core::element::Text {
    text(move || t!(key)).text_size(px(BODY)).text_color(INK)
}

fn switch(p: Panel, key: &'static str, value: Signal<bool>) -> View {
    row()
        .min_h(px(34.))
        .gap(px(8.))
        .role(AccessibilityRole::Switch)
        .label(move || t!(key))
        .accessibility_state(move || settings::checked(value.get()))
        .cursor_pointer()
        .focus_visible(|s| s.inset_ring(px(2.)).inset_ring_color(ACCENT))
        .on_press(move || p.edit(value, !value.get_untracked()))
        .child(label(key).flex_1())
        .child(settings::thumb(move || value.get()))
}

fn quantity(p: Panel) -> View {
    let step = move |glyph, key, delta: i16| {
        let next = move || {
            let current = p.copies.with(|s| copies(s).unwrap_or(1));
            current.saturating_add_signed(delta).clamp(1, MAX_COPIES)
        };
        action(
            move || t!(key),
            move || p.edit(p.copies, next().to_string()),
        )
        .disabled(move || p.copies.with(|s| copies(s).ok()) == Some(next()))
        .child(icon(glyph, 16., SUBTLE))
    };
    row()
        .child(label("print.copies").flex_1())
        .child(step(Icon::Minus, "print.fewer", -1))
        .child(
            field()
                .w(px(46.))
                .text_center()
                .value(p.copies)
                .label(|| t!("print.copies"))
                .on_change(move |s: &str| p.edit(p.copies, s.to_owned())),
        )
        .child(step(Icon::Plus, "print.more", 1))
}

fn options(ui: Ui, p: Panel) -> View {
    let scope = settings::panel_choices(
        ui,
        "print.pages",
        p.scope,
        [
            (Scope::All, "print.all"),
            (Scope::Current, "print.current"),
            (Scope::Custom, "print.custom"),
        ],
        move |value| p.edit(p.scope, value),
    );
    let fit = settings::panel_choices(
        ui,
        "print.scale",
        p.fit,
        [(true, "print.fit"), (false, "print.actual")],
        move |value| p.edit(p.fit, value),
    );
    view()
        .px(px(11.))
        .py(px(14.))
        .gap(px(12.))
        .child(
            view()
                .gap(px(7.))
                .child(
                    row().child(label("print.pages").flex_1()).child(
                        text(move || {
                            ui.state
                                .with(|s| t!("print.page_number", page = s.page, total = s.count))
                        })
                        .text_size(px(CONTROL))
                        .text_color(SUBTLE),
                    ),
                )
                .child(row().child(scope))
                .child(when(
                    move || p.scope.get() == Scope::Custom,
                    move || {
                        field()
                            .label(|| t!("print.custom"))
                            .placeholder(|| t!("print.example"))
                            .value(p.range)
                            .on_change(move |s: &str| p.edit(p.range, s.to_owned()))
                    },
                )),
        )
        .child(quantity(p))
        .child(view().h(px(1.)).bg(LINE))
        .child(
            view()
                .gap(px(7.))
                .child(label("print.scale"))
                .child(row().child(fit))
                .child(when(
                    move || !p.fit.get(),
                    || {
                        label("print.clip")
                            .text_color(SUBTLE)
                            .text_size(px(CONTROL))
                    },
                )),
        )
        .child(
            view()
                .child(switch(p, "print.rotate", p.auto_rotate))
                .child(switch(p, "print.grayscale", p.grayscale)),
        )
}

fn actions(ui: Ui, p: Panel, document: PathBuf) -> View {
    let position = computed(move || ui.state.with(|s| (s.page, s.count)));
    let selection = computed(move || {
        let (page, count) = position.get();
        p.range.with(|range| {
            p.scope
                .get()
                .pages(range, page, count)
                .map(|pages| pages.len())
        })
    });
    let summary = computed(move || {
        let pages = selection.get()?;
        let copies = p.copies.with(|text| copies(text))?;
        Ok::<_, &'static str>((pages, copies))
    });
    let (button, note) = if cfg!(windows) {
        ("print.dialog", "print.dialog_hint")
    } else {
        ("print.direct", "print.direct_hint")
    };
    view()
        .flex_none()
        .px(px(11.))
        .py(px(12.))
        .gap(px(8.))
        .border_t_1()
        .border_color(LINE)
        .child(when(
            move || p.status.with(|s| !s.phase.is_empty()),
            move || {
                text(move || p.status.with(|s| t!(s.phase.as_str())))
                    .text_size(px(BODY))
                    .text_color(move || {
                        p.status.with(|s| match s.phase.as_str() {
                            "print.done" => ACCENT,
                            "print.cancelled" => SUBTLE,
                            _ => ERROR,
                        })
                    })
            },
        ))
        .child(
            text(move || match summary.get() {
                Ok((pages, copies)) => t!("print.summary", pages = pages, copies = copies),
                Err(key) => t!(key),
            })
            .text_size(px(BODY))
            .text_color(move || if summary.get().is_err() { ERROR } else { INK }),
        )
        .child(label(note).text_color(SUBTLE).text_size(px(CONTROL)))
        .child(
            popup::command(button, BAR, move || p.start(ui, &document))
                .h(px(36.))
                .rounded(px(6.))
                .bg(ACCENT)
                .hover(|s| s.opacity(0.9))
                .active(|s| s.opacity(0.8))
                .disabled(move || summary.get().is_err())
                .disabled_style(|s| s.opacity(0.45)),
        )
}

fn progress(ui: Ui, p: Panel) -> View {
    view()
        .p(px(12.))
        .gap(px(12.))
        .child(
            text(move || {
                p.status.with(|s| {
                    if s.phase == "print.progress" {
                        t!("print.progress", done = s.done, total = s.total)
                    } else {
                        t!(s.phase.as_str())
                    }
                })
            })
            .text_size(px(BODY))
            .text_color(INK),
        )
        .child(
            popup::command("print.cancel", ACCENT, move || {
                p.status.update(|s| s.phase = "print.cancelling".into());
                ui.send("cancelPrint");
            })
            .bg(TINT)
            .disabled(move || p.status.with(|s| s.phase == "print.cancelling"))
            .disabled_style(|s| s.opacity(0.5)),
        )
}

pub(super) fn content(ui: Ui) -> View {
    let Some(document) = ui
        .tabs
        .with_untracked(|(paths, i)| paths.get(*i).cloned().flatten())
    else {
        return view();
    };
    let p = ui.panel.print;
    let busy = computed(move || p.status.with(Status::busy));
    view()
        .flex_1()
        .min_h(px(0.))
        .child(
            row()
                .px(px(11.))
                .pt(px(12.))
                .gap(px(6.))
                .child(icon(Icon::Document, 18., ACCENT))
                .child(
                    text(file_label(&document))
                        .flex_1()
                        .number_of_lines(1u32)
                        .text_overflow(EllipsizeMode::Middle)
                        .text_size(px(BODY))
                        .text_color(INK)
                        .font_weight(FontWeight::SEMIBOLD),
                ),
        )
        .child(when(busy, move || progress(ui, p)).otherwise(move || {
            // Keep the action visible in normal windows. At minimum height,
            // allow even a multi-line error and the action to scroll together.
            let document = document.clone();
            let compact = computed(move || panel::body_height(ui) < 350.);
            dynamic(move || {
                let body = scroll().flex_1().min_h(px(0.)).child(options(ui, p));
                let footer = actions(ui, p, document.clone());
                let form = view().flex_1().min_h(px(0.));
                if compact.get() {
                    form.child(body.child(footer))
                } else {
                    form.child(body).child(footer)
                }
            })
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_summary_and_job_use_the_same_zero_based_selection() {
        for (scope, expected) in [
            (Scope::All, vec![0, 1, 2, 3, 4]),
            (Scope::Current, vec![4]),
            (Scope::Custom, vec![2, 3, 4, 0]),
        ] {
            let pages = scope.pages("3-5,1,3", 5, 5).unwrap();
            assert_eq!(pages.len(), expected.len());
            assert_eq!(pages.into_vec(), expected);
        }
        assert!(Scope::All.pages("", 0, 0).is_err());
        assert!(Scope::Current.pages("", 0, 5).is_err());
        assert!(Scope::Current.pages("", 6, 5).is_err());
        assert!(Scope::Custom.pages("", 1, 5).is_err());
        assert!(Scope::Custom.pages("3-6", 1, 5).is_err());
    }

    #[test]
    fn invalid_copy_counts_are_not_silently_clamped() {
        for invalid in ["", "0", "1.5", "100", "-1", "abc"] {
            assert_eq!(copies(invalid), Err("print.invalid_copies"));
        }
        assert_eq!(copies("1"), Ok(1));
        assert_eq!(copies(" 99 "), Ok(99));
    }

    #[test]
    fn cancellation_ignores_progress_and_reload_keeps_the_error() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let (owner, panel) = nsh_core::element::create_root(Panel::new);
        panel.status.set(Status {
            phase: "print.cancelling".into(),
            ..Status::default()
        });
        panel.receive(&json!(["print.progress", 1, 2]));
        assert_eq!(panel.status.get().phase, "print.cancelling");
        panel.receive(&json!(["print.cancelled", 0, 0]));
        assert_eq!(panel.status.get().phase, "print.cancelled");
        panel.status.set(Status {
            phase: "print.waiting".into(),
            ..Status::default()
        });
        panel.receive(&json!(["print.changed", 0, 0]));
        panel.refreshed();
        assert_eq!(panel.status.get().phase, "print.changed");
        assert!(!panel.status.with(Status::busy));
        owner.dispose();
    }

    #[test]
    fn options_follow_the_document_but_progress_does_not() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let (owner, panel) = nsh_core::element::create_root(Panel::new);
        panel.edit(panel.scope, Scope::Custom);
        panel.edit(panel.range, "2,4".into());
        panel.edit(panel.copies, "7".into());
        panel.edit(panel.fit, false);
        panel.edit(panel.auto_rotate, false);
        panel.edit(panel.grayscale, true);
        panel.status.set(Status {
            phase: "print.waiting".into(),
            ..Status::default()
        });
        panel.receive(&json!(["print.progress", 1, 2]));
        assert_eq!(panel.status.get().done, 1);
        panel.edit(panel.copies, "2".into());
        let saved = panel.snapshot();
        panel.restore(Draft::default());
        panel.receive(&json!(["print.done", 0, 0]));
        assert!(panel.status.get().phase.is_empty());
        assert_eq!(panel.scope.get(), Scope::All);
        assert!(panel.range.get().is_empty());
        assert_eq!(panel.copies.get(), "1");
        assert!(panel.fit.get() && panel.auto_rotate.get() && !panel.grayscale.get());
        panel.restore(saved);
        assert_eq!(panel.scope.get(), Scope::Custom);
        assert_eq!(panel.range.get(), "2,4");
        assert_eq!(panel.copies.get(), "7");
        assert!(!panel.fit.get() && !panel.auto_rotate.get() && panel.grayscale.get());
        assert!(!panel.status.with(Status::busy));
        owner.dispose();
    }
}
