//! The summary and calendar can follow one document. Selecting a date
//! filters the document list, keeping cumulative progress visible.
use super::*;
use chrono::{Datelike, Months, NaiveDate};
use model::Book;
use std::collections::BTreeMap;

mod calendar;
const BATCH: usize = 12;
const DANGER: AdaptiveColor = AdaptiveColor::rgb(0xb83541, 0xffadb3);

#[derive(Clone, Copy, PartialEq)]
struct Filter {
    month: NaiveDate,
    date: Option<NaiveDate>,
    book: Option<Id>,
    limit: usize,
}

impl Filter {
    fn new(today: NaiveDate) -> Self {
        Self {
            month: today.with_day(1).unwrap(),
            date: None,
            book: None,
            limit: BATCH,
        }
    }

    fn pick(&mut self, date: Option<NaiveDate>) {
        self.date = date.filter(|d| Some(*d) != self.date);
        self.limit = BATCH;
    }
}

#[derive(Default, Clone, Copy)]
struct Totals {
    millis: u64,
    pages: usize,
}

#[derive(Default)]
struct Report {
    total: Totals,
    days: BTreeMap<NaiveDate, Totals>,
}

impl Report {
    fn from(library: &Library, book: Option<Id>) -> Self {
        let mut report = Self::default();
        for (id, b) in &library.books {
            if book.is_some_and(|selected| selected != *id) {
                continue;
            }
            // A page revisited on another day counts on both days but only
            // once in the book's progress and in the all-time total.
            report.total.pages += b.pages();
            report.total.millis += b.millis();
            for (&date, day) in &b.days {
                let entry = report.days.entry(date).or_default();
                entry.millis += day.millis;
                entry.pages += day.pages.len();
            }
        }
        report
    }
}

fn duration(millis: u64) -> String {
    let seconds = (millis / 1000).max(u64::from(millis > 0));
    match seconds {
        0 => t!("pro.stats.minutes", n = 0),
        1..60 => t!("pro.stats.seconds", n = seconds),
        60..3600 => t!("pro.stats.minutes", n = seconds / 60),
        _ => t!("pro.stats.hours", h = seconds / 3600, m = seconds / 60 % 60),
    }
}

fn day_label(date: NaiveDate, totals: Totals) -> String {
    t!(
        "pro.stats.day",
        date = date.format("%Y-%m-%d").to_string(),
        time = duration(totals.millis),
        pages = totals.pages
    )
}

fn metric(title: &'static str, value: String) -> View {
    view()
        .flex_1()
        .min_w(px(0.))
        .gap(px(4.))
        .items_center()
        .child(text(t!(title)).text_size(px(CONTROL)).text_color(SUBTLE))
        .child(
            text(value)
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(|| px(if window().width.0 < 700. { 16. } else { 20. }))
                .text_color(INK),
        )
}

fn summary(report: &Report) -> View {
    let divider = || view().w(px(1.)).h(px(32.)).bg(LINE);
    row()
        .py(px(13.))
        .bg(AdaptiveColor::rgb(0xf3f6ff, 0x202431))
        .rounded(px(9.))
        .child(metric("pro.stats.time", duration(report.total.millis)))
        .child(divider())
        .child(metric("pro.stats.pages", report.total.pages.to_string()))
        .child(divider())
        .child(metric("pro.stats.days", report.days.len().to_string()))
}

fn link(title: &'static str, press: impl Fn() + 'static) -> View {
    popup::command(title, ACCENT, press)
        .h(px(28.))
        .px(px(7.))
        .hover(|s| s.bg(HOVER))
}

#[derive(Clone, Copy, PartialEq)]
enum Removal {
    All,
    Book(Id),
}

#[derive(Clone, Copy)]
struct Dashboard {
    stats: Stats,
    filter: Signal<Filter>,
    removal: Signal<Option<Removal>>,
    today: NaiveDate,
}

impl Dashboard {
    fn confirm(self, which: Removal, message: String) -> View {
        row()
            .min_h(px(44.))
            .gap(px(4.))
            .py(px(4.))
            .child(text(message).flex_1().text_color(INK).text_size(px(BODY)))
            .child(link("pro.stats.cancel", move || self.removal.set(None)))
            .child(
                popup::command("pro.stats.confirm", DANGER, move || {
                    if self.stats.clear(match which {
                        Removal::All => None,
                        Removal::Book(id) => Some(id),
                    }) {
                        self.filter.set(Filter::new(self.today));
                        self.removal.set(None);
                    }
                })
                .px(px(7.))
                .h(px(28.))
                .hover(|s| s.bg(HOVER)),
            )
    }

    fn clear_all(self) -> View {
        row().justify_end().child(link("pro.stats.clear", move || {
            self.removal.set(Some(Removal::All))
        }))
    }

    fn book_row(self, id: Id, b: &Book, filter: Filter) -> View {
        let which = Removal::Book(id);
        if self.removal.get() == Some(which) {
            return self.confirm(which, t!("pro.stats.confirm_one", name = b.title.clone()));
        }
        let read = b.pages();
        let total = b.count;
        let (millis, progress) = match filter.date {
            Some(date) => {
                let d = &b.days[&date];
                (d.millis, t!("pro.stats.day_pages", n = d.pages.len()))
            }
            None => (
                b.millis(),
                t!("pro.stats.progress", read = read, total = total),
            ),
        };
        let name = b.title.clone();
        let selected = filter.book == Some(id);
        let last = *b.days.last_key_value().unwrap().0;
        let target = row()
            .flex_1()
            .min_w(px(0.))
            .gap(px(9.))
            .h(px(46.))
            .px(px(6.))
            .rounded(px(6.))
            .hover(|s| s.bg(HOVER))
            .role(AccessibilityRole::Button)
            .cursor_pointer()
            .label(format!("{name} · {progress}"))
            .focus_visible(|s| s.inset_ring(px(2.)).inset_ring_color(ACCENT))
            .on_press(move || {
                self.filter.update(|f| {
                    f.book = if selected { None } else { Some(id) };
                    if !selected && f.date.is_none() {
                        f.month = last.with_day(1).unwrap();
                    }
                    f.limit = BATCH;
                });
                self.removal.set(None);
            })
            .child(icon(Icon::Document, 17., ACCENT))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(2.))
                    .child(text(name).truncate().text_color(INK).text_size(px(BODY)))
                    .child(text(progress).text_color(SUBTLE).text_size(px(CONTROL))),
            )
            .child(text(duration(millis)).text_color(INK).text_size(px(BODY)))
            .child(home::progress(read, b.count, move || {
                t!("pro.stats.progress", read = read, total = total)
            }));
        row().gap(px(5.)).child(target).child(
            action(
                || t!("pro.stats.remove"),
                move || self.removal.set(Some(which)),
            )
            .size(px(28.))
            .child(icon(Icon::Trash, 15., SUBTLE)),
        )
    }

    fn documents(self, library: &Library, report: &Report, filter: Filter) -> View {
        if self.removal.get() == Some(Removal::All) {
            return self.confirm(Removal::All, t!("pro.stats.confirm_all"));
        }
        let mut list = view().gap(px(2.));
        let mut heading = row().h(px(30.)).justify_between();
        if let Some(date) = filter.date {
            let totals = report.days.get(&date).copied().unwrap_or_default();
            heading = heading
                .child(
                    text(day_label(date, totals))
                        .text_color(INK)
                        .text_size(px(BODY)),
                )
                .child(
                    action(
                        || t!("pro.stats.reset_day"),
                        move || {
                            self.removal.set(None);
                            self.filter.update(|f| f.pick(None));
                        },
                    )
                    .size(px(26.))
                    .child(icon(Icon::Close, 15., SUBTLE)),
                );
        } else {
            heading = heading.child(
                text(t!("pro.stats.books"))
                    .text_color(INK)
                    .text_size(px(HEADING))
                    .font_weight(FontWeight::SEMIBOLD),
            );
            if filter.book.is_none() && !library.books.is_empty() {
                heading = heading.child(self.clear_all());
            }
        }
        list = list.child(heading);
        let mut books = library
            .books
            .iter()
            .filter(|(id, book)| {
                filter.book.is_none_or(|v| v == **id)
                    && filter.date.is_none_or(|date| book.days.contains_key(&date))
            })
            .collect::<Vec<_>>();
        if books.is_empty() {
            let key = if filter.date.is_some() {
                "pro.stats.blank"
            } else if self.stats.enabled.get() {
                "pro.stats.empty"
            } else {
                "pro.stats.off"
            };
            return list.child(text(t!(key)).text_size(px(BODY)).text_color(SUBTLE));
        }
        books.sort_by_key(|(_, b)| {
            std::cmp::Reverse(b.days.last_key_value().map(|(&date, _)| date))
        });
        let more = books.len() > filter.limit;
        list = list.children(
            books
                .into_iter()
                .take(filter.limit)
                .map(|(&id, b)| self.book_row(id, b, filter)),
        );
        if more {
            list = list.child(link("pro.stats.more_books", move || {
                self.filter.update(|f| f.limit += BATCH)
            }));
        }
        list
    }

    fn render(self, library: &Library) -> View {
        let filter = self.filter.get();
        let report = Report::from(library, filter.book);
        let mut content = view().gap(px(11.));
        if let Some(b) = filter.book.and_then(|id| library.books.get(&id)) {
            content = content.child(
                row()
                    .gap(px(6.))
                    .child(
                        action(
                            || t!("pro.stats.back"),
                            move || {
                                self.filter.update(|f| f.book = None);
                                self.removal.set(None);
                            },
                        )
                        .size(px(26.))
                        .child(icon(Icon::Back, 16., ACCENT)),
                    )
                    .child(
                        text(b.title.clone())
                            .truncate()
                            .text_color(INK)
                            .text_size(px(HEADING)),
                    ),
            );
        }
        content
            .child(summary(&report))
            .child(self.calendar(&report, filter))
            .child(view().h(px(1.)).bg(popup::RULE))
            .child(self.documents(library, &report, filter))
    }
}

pub(in crate::shell) fn page(ui: Ui) -> View {
    let stats = ui.stats;
    let today = Local::now().date_naive();
    let dashboard = Dashboard {
        stats,
        today,
        filter: signal(Filter::new(today)),
        removal: signal(None),
    };
    view()
        .child(settings::switch_with(
            "pro.stats.record",
            "pro.stats.hint",
            stats.enabled,
            move |next| stats.set_enabled(next),
        ))
        .child(dynamic(move || {
            stats.revision.get();
            let mut body = view().gap(px(8.));
            if let Some(key) = stats.error.get() {
                body = body.child(text(t!(key)).text_color(DANGER).text_size(px(BODY)));
                if key == CORRUPT {
                    return body.child(if dashboard.removal.get() == Some(Removal::All) {
                        dashboard.confirm(Removal::All, t!("pro.stats.confirm_all"))
                    } else {
                        dashboard.clear_all()
                    });
                }
                body = body.child(link("pro.retry", move || stats.flush()));
            }
            stats
                .recorder
                .with(|r| body.child(dashboard.render(&r.library)))
        }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use model::Day;

    #[test]
    fn totals_deduplicate_pages_per_book_and_calendar_combines_document_days() {
        let a = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        let b = a.succ_opt().unwrap();
        let day = |p| Day {
            millis: 3000,
            pages: [p].into(),
        };
        let mut library = Library::default();
        library.books.insert(
            [1; 32],
            Book {
                title: "first".into(),
                count: 3,
                days: [(a, day(1)), (b, day(1))].into(),
            },
        );
        library.books.insert(
            [2; 32],
            Book {
                title: "second".into(),
                count: 2,
                days: [(b, day(1))].into(),
            },
        );
        let all = Report::from(&library, None);
        assert_eq!(
            (all.total.millis, all.total.pages, all.days.len()),
            (9000, 2, 2)
        );
        assert_eq!((all.days[&b].millis, all.days[&b].pages), (6000, 2));
        let single = Report::from(&library, Some([1; 32]));
        assert_eq!(
            (single.total.millis, single.total.pages, single.days.len()),
            (6000, 1, 2)
        );
        assert_eq!(single.days[&b].pages, 1);
    }
}
