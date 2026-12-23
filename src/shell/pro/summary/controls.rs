use super::super::view::{citation, primary, small_action};
use super::*;
use batches::{ranges, span};

fn note(message: String) -> View {
    view().child(text(message).text_size(px(CONTROL)).text_color(SUBTLE))
}

pub(in crate::shell::pro) fn panel(ui: Ui, shown: Memo<bool>, editing: Signal<bool>) -> View {
    let s = ui.pro.summary;
    view().flex_1().min_h(px(0.)).child(when(shown, move || {
        scroll().flex_1().min_h(px(0.)).child(
            view()
                .px(px(11.))
                .pb(px(14.))
                .gap(px(9.))
                .child(dynamic(move || match s.error.get() {
                    Some(key) => view().child(text(t!(key)).text_color(INK).text_size(px(CONTROL))),
                    None => view(),
                }))
                .child(dynamic(move || match s.stage.get() {
                    Stage::Setup => setup(ui, editing),
                    Stage::Reading => {
                        let total = s.plan.with(|p| p.as_ref().map_or(0, Plan::pages));
                        row()
                            .gap(px(5.))
                            .child(
                                text(move || {
                                    t!("pro.book.reading", done = s.progress.get(), total = total)
                                })
                                .flex_1()
                                .text_color(ACCENT)
                                .text_size(px(BODY)),
                            )
                            .child(small_action("pro.prompt.cancel", move || s.reset()))
                    }
                    stage => review(ui, stage, editing),
                })),
        )
    }))
}

fn setup(ui: Ui, editing: Signal<bool>) -> View {
    let p = ui.pro;
    let s = p.summary;
    view()
        .gap(px(10.))
        .child(row().child(settings::panel_choices(
            ui,
            "pro.summary.scope",
            s.scope,
            [
                (Scope::Current, "pro.page"),
                (Scope::Chapter, "pro.book.chapter"),
                (Scope::All, "pro.summary.all"),
            ],
            move |scope| {
                s.scope.set(scope);
                s.error.set(None);
            },
        )))
        .child(dynamic(move || match s.scope.get() {
            Scope::Current => note(t!("find.page", page = ui.state.with(|st| st.page))),
            Scope::Chapter => book::chapters(ui, s.chapter, s.error, "pro.summary.no_chapters"),
            Scope::All => {
                p.book.request_chapters(ui);
                view()
                    .gap(px(5.))
                    .child(note(t!(
                        "pro.book.all_pages",
                        count = ui.state.with(|st| st.count)
                    )))
                    .child(when(
                        move || {
                            p.book
                                .chapters
                                .with(|c| c.as_ref().is_some_and(Vec::is_empty))
                        },
                        || note(t!("pro.summary.groups")),
                    ))
            }
        }))
        .child(note(t!("pro.summary.hint")))
        .child(note(t!("pro.book.local")))
        .child(when(
            move || p.book.reading(),
            || note(t!("pro.summary.wait")),
        ))
        .child(
            row().justify_end().child(
                primary("pro.book.prepare", move || {
                    if let Err(key) = s.prepare(ui) {
                        s.error.set(Some(key));
                    }
                })
                .px(px(12.))
                .disabled(move || {
                    editing.get()
                        || p.book.reading()
                        || match s.scope.get() {
                            Scope::Current => false,
                            Scope::Chapter => p
                                .book
                                .chapters
                                .with(|c| c.as_ref().is_none_or(Vec::is_empty)),
                            Scope::All => p.book.chapters.with(Option::is_none),
                        }
                }),
            ),
        )
}

fn warnings(p: &Plan, paused: bool) -> Vec<String> {
    let mut lines = vec![];
    if !p.missing.is_empty() {
        lines.push(t!("pro.summary.missing", pages = ranges(&p.missing)));
    }
    if !p.failed.is_empty() {
        lines.push(t!("pro.summary.failed", pages = ranges(&p.failed)));
    }
    if !p.partial.is_empty() {
        lines.push(t!("pro.summary.partial", pages = ranges(&p.partial)));
    }
    if paused {
        let pending = p.pending_pages();
        if !pending.is_empty() {
            lines.push(t!("pro.summary.pending", pages = ranges(&pending)));
        }
    }
    lines
}

fn heading(p: &Plan, index: usize) -> String {
    let (first, last, name) = if index == 0 && p.sections.len() > 1 {
        (p.first, p.last, t!("pro.summary.overview"))
    } else {
        let section = &p.sections[index.saturating_sub(1)];
        (section.first, section.last, section.title.clone())
    };
    let pages = t!("find.page", page = span(first, last));
    if name.is_empty() {
        pages
    } else {
        format!("{name} · {pages}")
    }
}

fn review(ui: Ui, stage: Stage, editing: Signal<bool>) -> View {
    let s = ui.pro.summary;
    let Some((title, label, count, total, chars, notes, issues)) = s.plan.with(|plan| {
        let p = plan.as_ref()?;
        Some((
            if p.sections.len() > 1 {
                t!(
                    "pro.summary.sections",
                    pages = span(p.first, p.last),
                    count = p.sections.len()
                )
            } else {
                heading(p, 0)
            },
            p.label.clone(),
            p.sections.len(),
            p.total(),
            p.chars,
            p.note_budget(),
            warnings(p, stage == Stage::Paused),
        ))
    }) else {
        return view();
    };
    let mut content = view()
        .gap(px(8.))
        .child(text(title).text_color(INK).text_size(px(BODY)))
        .child(note(label))
        .children(issues.into_iter().map(note));
    if stage == Stage::Review && total == 0 {
        return content
            .child(note(t!("pro.summary.empty")))
            .child(small_action("pro.book.new", move || s.reset()));
    }
    if stage == Stage::Review || stage == Stage::Paused {
        content = content
            .child(note(t!(
                "pro.summary.size",
                chars = chars,
                notes = notes,
                count = total
            )))
            .child(note(t!("pro.book.cost")));
    }
    if matches!(stage, Stage::Running | Stage::Paused) {
        content = content.child(
            text(move || {
                t!(
                    "pro.summary.progress",
                    done = s.progress.get(),
                    total = total
                )
            })
            .text_size(px(CONTROL))
            .text_color(ACCENT),
        );
    }
    let mut actions = row().gap(px(5.)).justify_end();
    if stage == Stage::Running {
        return content
            .child(actions.child(small_action("pro.book.pause", move || s.pause()).bg(TINT)));
    }
    actions = actions.child(small_action("pro.book.new", move || s.reset()));
    if stage == Stage::Complete {
        actions = actions.child(
            small_action("pro.summary.copy", move || {
                if let Some(value) = s.plan.with(|p| p.as_ref().map(copy_text)) {
                    drop(set_clipboard_text(value));
                }
            })
            .bg(TINT),
        );
        content = content.child(actions).child(view().h(px(1.)).bg(LINE));
        if count > 1 {
            content = content.child(book::pager(s.index, count + 1));
        }
        return content.child(dynamic(move || {
            let index = s.index.get();
            s.plan.with(|plan| {
                let Some(p) = plan.as_ref() else {
                    return view();
                };
                results(ui, p, index)
            })
        }));
    }
    let label = if stage == Stage::Paused {
        content = content.child(note(t!("pro.summary.paused")));
        "pro.summary.resume"
    } else {
        "pro.summary.send"
    };
    content.child(
        actions.child(
            primary(label, move || s.confirm(ui))
                .px(px(10.))
                .disabled(move || editing.get() || s.busy.get()),
        ),
    )
}

const KINDS: [(Kind, &str); 3] = [
    (Kind::Key, "pro.summary.key"),
    (Kind::Data, "pro.summary.data"),
    (Kind::Conclusion, "pro.summary.conclusion"),
];

fn report(p: &Plan, index: usize) -> Option<&[Point]> {
    let job = if index == 0 {
        p.results.len().checked_sub(1)?
    } else {
        p.sections.get(index - 1)?.root?
    };
    p.results.get(job).map(Vec::as_slice)
}

fn results(ui: Ui, p: &Plan, index: usize) -> View {
    let mut body = view().gap(px(7.));
    if p.sections.len() > 1 && index <= p.sections.len() {
        let title = if index == 0 {
            t!("pro.summary.overview")
        } else {
            heading(p, index)
        };
        body = body.child(text(title).text_size(px(BODY)).text_color(INK));
    }
    let Some(points) = report(p, index) else {
        return body.child(note(t!("pro.summary.empty")));
    };
    for (kind, label) in KINDS {
        let mut group = points.iter().filter(|point| point.kind == kind).peekable();
        if group.peek().is_none() {
            continue;
        }
        body = body.child(text(t!(label)).text_size(px(CONTROL)).text_color(ACCENT));
        for point in group {
            let links = point
                .refs
                .iter()
                .map(|&i| citation(ui, p.sources[i].clone(), None));
            body = body.child(
                view()
                    .gap(px(3.))
                    .child(text(point.text.clone()).text_size(px(BODY)).text_color(INK))
                    .children(links),
            );
        }
    }
    body
}

fn copy_text(p: &Plan) -> String {
    let mut lines = warnings(p, false);
    let chapters = if p.sections.len() > 1 {
        p.sections.len()
    } else {
        0
    };
    for index in 0..=chapters {
        lines.push(heading(p, index));
        if let Some(points) = report(p, index) {
            for (kind, label) in KINDS {
                for point in points.iter().filter(|point| point.kind == kind) {
                    let mut pages: Vec<_> = point.refs.iter().map(|&i| p.sources[i].page).collect();
                    pages.sort_unstable();
                    pages.dedup();
                    lines.push(format!(
                        "{} · {} [{}]",
                        t!(label),
                        point.text,
                        t!("find.page", page = ranges(&pages))
                    ));
                }
            }
        } else {
            lines.push(t!("pro.summary.empty"));
        }
        lines.push(String::new());
    }
    lines.join("\n")
}
