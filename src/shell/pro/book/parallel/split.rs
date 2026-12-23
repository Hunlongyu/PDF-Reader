//! Only the ink belongs to the shell. The native PDF viewport paints both
//! sheets, including their shadows and gaps, using a shared scroll offset.
use super::super::super::view::{primary, small_action};
use super::selection::Highlight;
use super::*;
pub(super) use crate::protocol::ParallelFrames as Frames;
use crate::protocol::Rect;

impl Ui {
    pub(in crate::shell) fn parallel_frames(self, data: &Value) {
        let s = self.pro.book.parallel;
        if s.split.get_untracked()
            && let Ok(frames) = Frames::deserialize(data)
        {
            s.frames.set(Rc::new(frames));
        }
    }
}

fn bounds(frames: &Frames, page: usize) -> Option<Rect> {
    frames.pages.iter().find(|p| p.0 == page).map(|p| p.1)
}

// Keep a lightweight copy of recently read page geometry for the other
// visible sheets. Do not read or send a new page because an edge is visible.
fn visible(s: Parallel) -> Vec<Rc<Page>> {
    let frames = s.frames.get();
    let recent = s.recent.get();
    let next = s.next.get();
    let active = s.current.get();
    frames
        .pages
        .iter()
        .filter_map(|&(number, _)| {
            if number == frames.page {
                active.as_ref().filter(|p| p.number == number).cloned()
            } else {
                next.iter()
                    .chain(&recent)
                    .find(|p| p.number == number)
                    .cloned()
            }
        })
        .collect()
}

pub(super) fn reader(ui: Ui) -> View {
    let b = ui.pro.book;
    let s = b.parallel;
    let pages = computed(move || visible(s));
    let waiting = computed(move || {
        s.changes.get();
        s.current.with(|p| {
            p.as_ref().is_none_or(|p| {
                b.memory
                    .with(|m| !p.rows.iter().any(|row| m.answer(&row.key).is_some()))
            })
        })
    });
    let layer = view()
        .absolute()
        .left(px(0.))
        .top(px(0.))
        .w(move || px(s.frames.with(|f| f.view.0)))
        .h(move || px(s.frames.with(|f| f.view.1)))
        .overflow_hidden()
        .child(dynamic(move || {
            let mut sheets = view().absolute().inset_0();
            for page in pages.get() {
                sheets = sheets.child(sheet(ui, page));
            }
            sheets
        }))
        .child(when(waiting, move || {
            // A partially visible previous page must remain readable.
            let area = computed(move || s.frames.with(|f| visible_area(f)));
            view()
                .absolute()
                .left(move || px(area.get().0))
                .top(move || px(area.get().1))
                .w(move || px(area.get().2))
                .h(move || px(area.get().3))
                .overflow_hidden()
                .child(dynamic(move || empty(ui, s.current.get())))
        }));
    sync::gestures(ui, view().flex_1().min_h(px(0.)).overflow_hidden())
        .child(layer)
        .child(when(s.wide, move || {
            view()
                .absolute()
                .left(px(0.))
                .right(px(0.))
                .bottom(px(0.))
                .bg(BAR)
                .child(view().h(px(1.)).bg(LINE))
                .child(footer(ui))
        }))
}

fn visible_area(f: &Frames) -> Rect {
    let Some((x, y, w, h)) = bounds(f, f.page) else {
        return (0., 0., 0., 0.);
    };
    let (left, top) = (x.max(0.), y.max(0.));
    (
        left,
        top,
        ((x + w).min(f.view.0) - left).max(0.),
        ((y + h).min(f.view.1) - top).max(0.),
    )
}

fn sheet(ui: Ui, page: Rc<Page>) -> View {
    let s = ui.pro.book.parallel;
    let number = page.number;
    let frame = computed(move || s.frames.with(|f| bounds(f, number).unwrap_or_default()));
    // Scrolling changes two offsets, never the text nodes or a live selection.
    let size = computed(move || (frame.get().2, frame.get().3, s.frames.with(|f| f.rotation)));
    view()
        .absolute()
        .overflow_hidden()
        .left(move || px(frame.get().0))
        .top(move || px(frame.get().1))
        .w(move || px(frame.get().2))
        .h(move || px(frame.get().3))
        .child(dynamic(move || {
            let (w, h, rotation) = size.get();
            let (width, height) = if rotation % 2 == 0 { (w, h) } else { (h, w) };
            let mut paper = view()
                .absolute()
                .left(px((w - width) * 0.5))
                .top(px((h - height) * 0.5))
                .w(px(width))
                .h(px(height));
            if rotation != 0 {
                paper = paper.origin_center().rotate(deg(90. * rotation as f32));
            }
            for (index, block) in paper::layout(&page, width, height).into_iter().enumerate() {
                if block.width > 0. && block.height > 0. {
                    paper = paper.child(paragraph(ui, &page, index, block));
                }
            }
            paper
        }))
}

fn empty(ui: Ui, page: Option<Rc<Page>>) -> View {
    let b = ui.pro.book;
    let s = b.parallel;
    view()
        .flex_1()
        .min_h(px(0.))
        .justify_center()
        .items_center()
        .px(px(18.))
        .gap(px(10.))
        .child(dynamic(move || {
            let mut content = view().items_center().gap(px(10.));
            let title = match (s.error.get(), page.as_ref()) {
                (Some(key), _) => {
                    if s.wide.get() {
                        content = content.child(small_action("pro.parallel.expand", move || {
                            ui.show_tool(Tab::Translate)
                        }));
                    }
                    t!(key)
                }
                (_, None) => t!("pro.reading"),
                (_, Some(_)) if s.loading.get() => t!("pro.reading"),
                (_, Some(p)) if p.rows.is_empty() => t!("pro.book.empty"),
                (_, Some(_)) if s.run.get() != Run::Off => t!("pro.parallel.working"),
                (_, Some(p)) => {
                    let (_, chars) = b.memory.with(|m| p.summary(m));
                    content = content
                        .child(
                            text(t!("pro.parallel.send", chars = chars))
                                .text_color(AdaptiveColor::rgb(0x5c6472, 0x5c6472))
                                .text_size(px(CONTROL)),
                        )
                        .child(
                            primary("pro.parallel.once", move || s.start(Run::Once))
                                .px(px(14.))
                                .disabled(move || b.clearing.get() || b.workers.get() > 0),
                        );
                    t!("pro.parallel.blank", page = p.number + 1)
                }
            };
            view()
                .items_center()
                .gap(px(8.))
                .child(
                    text(title)
                        .text_color(AdaptiveColor::rgb(0x252d41, 0x252d41))
                        .text_size(px(HEADING)),
                )
                .child(content)
        }))
}

fn footer(ui: Ui) -> View {
    let b = ui.pro.book;
    let s = b.parallel;
    let label = move || {
        if s.wide.get() {
            t!("pro.parallel.expand")
        } else {
            t!("pro.parallel.collapse")
        }
    };
    row()
        .h(px(36.))
        .flex_none()
        .px(px(6.))
        .gap(px(3.))
        .child(
            text(move || {
                if let Some(error) = s.error.get() {
                    return t!(error);
                }
                if b.warning.get() {
                    return t!("pro.book.cache_warning");
                }
                if s.run.get() != Run::Off {
                    return if s.run.get() == Run::Follow {
                        t!("pro.parallel.following")
                    } else {
                        t!("pro.parallel.working")
                    };
                }
                if let Some(page) = s.current.get() {
                    s.changes.get();
                    let (done, _) = b.memory.with(|m| page.summary(m));
                    t!(
                        "pro.parallel.progress",
                        page = page.number + 1,
                        done = done,
                        total = page.rows.len()
                    )
                } else {
                    t!("pro.reading")
                }
            })
            .text_color(SUBTLE)
            .text_size(px(CONTROL))
            .flex_1()
            .truncate(),
        )
        .child(dynamic(move || {
            if s.run.get() != Run::Off {
                return small_action("pro.parallel.stop", move || s.stop()).bg(TINT);
            }
            if s.wide.get()
                && let Some(page) = s.current.get()
            {
                s.changes.get();
                let (done, pending) = b.memory.with(|m| page.summary(m));
                if done > 0 && pending > 0 {
                    // Show the remaining cost and service before resuming.
                    return small_action("pro.parallel.expand", move || {
                        ui.show_tool(Tab::Translate)
                    });
                }
            }
            view()
        }))
        .child(
            action(label, move || {
                if s.wide.get_untracked() {
                    ui.show_tool(Tab::Translate);
                } else {
                    ui.toggle_tools();
                }
            })
            .size(px(28.))
            .child(icon(Icon::RightPanel, 17., ACCENT)),
        )
        .child(
            action(|| t!("pro.parallel.exit"), move || b.mode.set(Mode::Single))
                .size(px(28.))
                .child(icon(Icon::Close, 16., SUBTLE)),
        )
}

fn paragraph(ui: Ui, page: &Page, index: usize, rect: paper::Block) -> View {
    let b = ui.pro.book;
    let s = b.parallel;
    let id = page.id;
    let key = page.rows[index].key;
    let answer = computed(move || {
        s.changes.get();
        b.memory.with(|m| m.answer(&key))
    });
    let highlight = computed(move || {
        if s.current.with(|p| p.as_ref().is_some_and(|p| p.id == id)) {
            s.highlight(b, index)
        } else {
            Highlight::None
        }
    });
    let (w, h, size) = (rect.width, rect.height, rect.font);
    // Center the font's ink rather than its line box. The native text
    // engine leaves a small ascender allowance above the glyphs.
    let line = view()
        .w(px(w))
        .h(px(h))
        .overflow_hidden()
        .selectable(true)
        .on_text_selection_change(move |e: &TextSelectionEvent| {
            ui.translated_selection(id, index, e)
        })
        .child(dynamic(move || {
            let Some(value) = answer.get() else {
                return view();
            };
            let color = move || {
                if s.reverse.get() {
                    CLEAR
                } else {
                    AdaptiveColor::rgb(0xffca70, 0xffca70)
                }
            };
            let line = match highlight.get() {
                Highlight::Term(r) if r.end <= value.len() => text("")
                    .child(text(value[..r.start].to_string()))
                    .child(text(value[r.clone()].to_string()).bg(color))
                    .child(text(value[r.end..].to_string())),
                Highlight::Paragraph => text("").child(text(value.to_string()).bg(color)),
                _ => text(value.to_string()),
            };
            let line = if rect.bold {
                line.font_weight(FontWeight::BOLD)
            } else {
                line
            };
            // Fit using the platform's own shaping and line breaking. Never
            // push the next paragraph down when a translation runs longer.
            view().flex_none().child(
                line.w(px(w))
                    .h(px(h))
                    .flex_none()
                    .text_size(px(size))
                    .line_height(px(size * 1.2))
                    .text_color(AdaptiveColor::rgb(0x151515, 0x151515))
                    .whitespace_normal()
                    .number_of_lines(0u32)
                    .shrink_to_fit(0.25),
            )
        }));
    let height = size.min(18.);
    view()
        .absolute()
        .left(px(rect.x))
        .top(px((rect.y - size * 0.08).max(0.)))
        .w(px(w))
        .h(px(h))
        .child(line)
        .child(
            view()
                .absolute()
                .left(px(-5.5))
                .top(px((size * 1.2 - height) * 0.5))
                .w(px(2.5))
                .h(px(height))
                .pointer_events(PointerEvents::None)
                .bg(move || {
                    if highlight.get() == Highlight::Marker && !s.reverse.get() {
                        AdaptiveColor::rgb(0xf59e0b, 0xf59e0b)
                    } else {
                        CLEAR
                    }
                }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame() -> Frames {
        Frames {
            page: 2,
            view: (805., 940.),
            rotation: 0,
            pages: vec![
                (1, (20., -1033., 750., 1237.)),
                (2, (20., 220., 750., 1237.)),
            ],
        }
    }

    #[test]
    fn pending_prompt_uses_only_the_visible_part_of_the_active_sheet() {
        let mut f = frame();
        assert_eq!(visible_area(&f), (20., 220., 750., 720.));
        f.pages[1].1 = (-470., -680., 1200., 1500.);
        assert_eq!(visible_area(&f), (0., 0., 730., 820.));
        f.pages.clear();
        assert_eq!(visible_area(&f), (0., 0., 0., 0.));
    }
}
