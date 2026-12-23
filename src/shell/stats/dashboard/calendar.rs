use super::*;

const SHADES: [AdaptiveColor; 5] = [
    AdaptiveColor::rgb(0xf5f6fa, 0x20232b),
    AdaptiveColor::rgb(0xe2e9ff, 0x333c60),
    AdaptiveColor::rgb(0xbdcbff, 0x435387),
    AdaptiveColor::rgb(0x5a70bd, 0x596fbc),
    AdaptiveColor::rgb(0x4056be, 0x435abc),
];

fn shade(ms: u64) -> usize {
    match ms {
        0 => 0,
        1..600_000 => 1,
        600_000..1_800_000 => 2,
        1_800_000..3_600_000 => 3,
        _ => 4,
    }
}

fn month_label(date: NaiveDate) -> String {
    if i18n::display_locale().language() == "zh" {
        format!("{} 年 {} 月", date.year(), date.month())
    } else {
        date.format("%B %Y").to_string()
    }
}

fn weeks(first: NaiveDate) -> Vec<[Option<NaiveDate>; 7]> {
    let pad = first.weekday().num_days_from_monday();
    let days = (first.checked_add_months(Months::new(1)).unwrap() - first).num_days() as u32;
    (0..(days + pad).div_ceil(7))
        .map(|week| {
            std::array::from_fn(|i| {
                let index = week * 7 + i as u32;
                index.checked_sub(pad).and_then(|n| first.with_day(n + 1))
            })
        })
        .collect()
}

fn legend() -> View {
    row()
        .gap(px(4.))
        .tooltip(hint(|| t!("pro.stats.heat")))
        .child(
            text(t!("pro.stats.less"))
                .text_size(px(CONTROL))
                .text_color(SUBTLE),
        )
        .children(SHADES.map(|color| view().size(px(10.)).rounded(px(2.)).bg(color)))
        .child(
            text(t!("pro.stats.more"))
                .text_size(px(CONTROL))
                .text_color(SUBTLE),
        )
}

impl Dashboard {
    fn go(self, month: NaiveDate) {
        self.filter.update(|f| {
            f.month = month;
            f.pick(None);
        });
        self.removal.set(None);
    }

    fn month_bar(self, month: NaiveDate) -> View {
        let previous = month.checked_sub_months(Months::new(1)).unwrap();
        let next = month.checked_add_months(Months::new(1)).unwrap();
        let first = self.today.with_day(1).unwrap();
        row()
            .gap(px(3.))
            .h(px(30.))
            .child(
                text(month_label(month))
                    .text_size(px(HEADING))
                    .text_color(INK)
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(
                button(
                    Icon::Back,
                    || t!("pro.stats.previous"),
                    move || self.go(previous),
                )
                .size(px(26.))
                .disabled(previous.year() < 1970),
            )
            .child(
                button(
                    Icon::Forward,
                    || t!("pro.stats.next"),
                    move || self.go(next),
                )
                .size(px(26.))
                .disabled(next > first),
            )
            .child(link("pro.stats.today", move || {
                self.go(first);
                self.filter.update(|f| f.pick(Some(self.today)));
            }))
            .child(view().flex_1())
            .child(legend())
    }

    fn cell(self, date: NaiveDate, totals: Totals, selected: bool) -> View {
        let level = shade(totals.millis);
        let today = date == self.today;
        let future = date > self.today;
        let color = if level >= 3 {
            AdaptiveColor::rgb(0xffffff, 0xffffff)
        } else if today {
            ACCENT
        } else {
            INK
        };
        let mut cell = row()
            .flex_1()
            .justify_center()
            .h(px(29.))
            .rounded(px(5.))
            .bg(SHADES[level])
            .child(
                text(date.day().to_string())
                    .text_size(px(BODY))
                    .text_color(color),
            );
        if future {
            return cell.opacity(0.42);
        }
        if selected || today {
            cell = cell
                .inset_ring(px(if selected { 2. } else { 1. }))
                .inset_ring_color(if selected { INK } else { ACCENT });
        }
        let label = day_label(date, totals);
        cell.cursor_pointer()
            .role(AccessibilityRole::Button)
            .label(label.clone())
            .tooltip(hint(label))
            .accessibility_state(AccessibilityState {
                selected,
                ..Default::default()
            })
            .hover(|s| s.inset_ring(px(1.)).inset_ring_color(ACCENT))
            .focus_visible(|s| s.inset_ring(px(2.)).inset_ring_color(INK))
            .on_press(move || {
                self.removal.set(None);
                self.filter.update(|f| f.pick(Some(date)));
            })
    }

    pub(super) fn calendar(self, report: &Report, filter: Filter) -> View {
        let weekdays = t!("pro.stats.weekdays");
        view()
            .gap(px(4.))
            .child(self.month_bar(filter.month))
            .child(
                row()
                    .h(px(22.))
                    .gap(px(5.))
                    .children(weekdays.split_whitespace().map(|label| {
                        row().justify_center().flex_1().child(
                            text(label.to_owned())
                                .text_color(SUBTLE)
                                .text_size(px(CONTROL)),
                        )
                    })),
            )
            .children(weeks(filter.month).into_iter().map(|week| {
                row().gap(px(5.)).children(week.map(|day| match day {
                    None => view().flex_1(),
                    Some(date) => self.cell(
                        date,
                        report.days.get(&date).copied().unwrap_or_default(),
                        filter.date == Some(date),
                    ),
                }))
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monday_first_calendar_covers_leap_and_six_week_months() {
        let feb = NaiveDate::from_ymd_opt(2024, 2, 1).unwrap();
        let grid = weeks(feb);
        assert_eq!(grid[0][3], Some(feb));
        assert_eq!(grid[4][3], feb.with_day(29));
        assert_eq!(grid.into_iter().flatten().flatten().count(), 29);
        let march = NaiveDate::from_ymd_opt(2026, 3, 1).unwrap();
        let grid = weeks(march);
        assert_eq!(grid.len(), 6);
        assert_eq!(grid[0][6], Some(march));
        assert_eq!(grid[5][1], march.with_day(31));
        assert!(grid[5][2].is_none());
    }
}
