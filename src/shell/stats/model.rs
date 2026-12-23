//! A single clock follows the foreground document, including in split view.
//! Only aggregate local dates and page numbers survive a restart.
use crate::protocol::MAX_PAGES;
use chrono::{DateTime, Datelike, Local, NaiveDate, TimeDelta, Timelike};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

const DWELL_MS: u64 = 2_000;
const IDLE: Duration = Duration::from_secs(120);
const GAP: Duration = Duration::from_secs(15);
// Allow a repeated local day during travel or a DST change.
const MAX_DAY_MS: u64 = 48 * 3_600_000;

pub(super) type Id = [u8; 32];

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Target {
    pub id: Id,
    pub title: String,
    pub page: usize,
    pub count: usize,
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Library {
    #[serde(with = "pairs")]
    pub books: BTreeMap<Id, Book>,
}

// JSON object keys cannot hold a binary fingerprint. Store pairs and reject
// duplicate document records instead of silently overwriting one of them.
mod pairs {
    use super::*;

    pub(super) fn serialize<S: serde::Serializer>(
        books: &BTreeMap<Id, Book>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(books)
    }

    pub(super) fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<Id, Book>, D::Error> {
        let entries = Vec::<(Id, Book)>::deserialize(deserializer)?;
        let len = entries.len();
        let books: BTreeMap<_, _> = entries.into_iter().collect();
        if len != books.len() {
            return Err(serde::de::Error::custom("duplicate reading record"));
        }
        Ok(books)
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Book {
    pub title: String,
    pub count: usize,
    pub days: BTreeMap<NaiveDate, Day>,
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Day {
    pub millis: u64,
    pub pages: BTreeSet<usize>,
}

impl Book {
    pub fn millis(&self) -> u64 {
        self.days.values().map(|d| d.millis).sum()
    }

    pub fn pages(&self) -> usize {
        self.days
            .values()
            .flat_map(|d| &d.pages)
            .collect::<BTreeSet<_>>()
            .len()
    }
}

fn valid_book(title: &str, count: usize) -> bool {
    (1..=MAX_PAGES).contains(&count)
        && !title.trim().is_empty()
        && !title.chars().any(char::is_control)
}

impl Library {
    pub fn is_valid(&self) -> bool {
        self.books.values().all(|b| {
            valid_book(&b.title, b.count)
                && !b.days.is_empty()
                && b.days.iter().all(|(date, d)| {
                    (1970..=9999).contains(&date.year())
                        && (1..=MAX_DAY_MS).contains(&d.millis)
                        && !d.pages.is_empty()
                        && d.pages.iter().all(|p| (1..=b.count).contains(p))
                })
        })
    }

    fn add(&mut self, target: &Target, until: DateTime<Local>, millis: u64) -> bool {
        let date = until.date_naive();
        if !(1970..=9999).contains(&date.year()) {
            return false;
        }
        let book = self.books.entry(target.id).or_insert_with(|| Book {
            title: target.title.clone(),
            count: target.count,
            days: BTreeMap::new(),
        });
        if book.count != target.count {
            return false;
        }
        if book.title != target.title {
            book.title.clone_from(&target.title);
        }

        // Even with the initial dwell, a tick can cross at most one midnight.
        let today = millis.min(
            u64::from(until.num_seconds_from_midnight()) * 1000
                + u64::from(until.timestamp_subsec_millis()),
        );
        let mut credit = |date: NaiveDate, amount: u64| {
            let day = book.days.entry(date).or_default();
            day.millis = (day.millis + amount).min(MAX_DAY_MS);
            day.pages.insert(target.page);
        };
        if today > 0 {
            credit(date, today);
        }
        if today < millis {
            credit(date.pred_opt().unwrap(), millis - today);
        }
        true
    }
}

#[derive(Default)]
pub(super) struct Clock {
    target: Option<Target>,
    visit: Option<Visit>,
}

struct Visit {
    start: Instant,
    activity: Instant,
    last: Instant,
    wall: DateTime<Local>,
    credited: u64,
}

impl Clock {
    // Record the time of real input, not the next heartbeat. A user who
    // returns from idle and turns a page before that tick still gets credit.
    pub fn activity(&mut self, now: Instant, library: &mut Library) -> bool {
        if self.target.is_none() {
            return false;
        }
        if let Some(v) = self.visit.as_mut()
            && now.duration_since(v.last) < GAP
            && now <= v.activity + IDLE
        {
            v.activity = now;
            return false;
        }
        self.sample(self.target.clone(), true, now, Local::now(), library)
    }

    /// Settle the previous page before handling a focus, document or page change.
    /// A heartbeat alone cannot wake an idle or suspended reader.
    pub fn sample(
        &mut self,
        target: Option<Target>,
        activity: bool,
        now: Instant,
        wall: DateTime<Local>,
        library: &mut Library,
    ) -> bool {
        let target =
            target.filter(|t| (1..=t.count).contains(&t.page) && valid_book(&t.title, t.count));
        let changed = self.target != target;
        let mut dirty = false;
        if let (Some(previous), Some(v)) = (&self.target, &mut self.visit) {
            // Some platforms stop their monotonic clock during suspend.
            let gap = now.duration_since(v.last) >= GAP
                || (wall - v.wall).num_seconds().unsigned_abs() >= GAP.as_secs();
            if !gap {
                let end = now.min(v.activity + IDLE);
                // Round the total, not individual ticks, to keep sub-ms input
                // events from losing time. Backfill the initial dwell once.
                let elapsed = end.duration_since(v.start).as_millis() as u64;
                if elapsed >= DWELL_MS && elapsed > v.credited {
                    let lag = TimeDelta::milliseconds(now.duration_since(end).as_millis() as i64);
                    dirty = library.add(previous, wall - lag, elapsed - v.credited);
                    v.credited = elapsed;
                }
            }
            v.last = now;
            v.wall = wall;
            if changed || gap || now > v.activity + IDLE {
                self.visit = None;
            }
        }
        if target.is_some() && (changed || activity) {
            let visit = self.visit.get_or_insert(Visit {
                start: now,
                activity: now,
                last: now,
                wall,
                credited: 0,
            });
            visit.activity = now;
        }
        self.target = target;
        dirty
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn page(id: u8, page: usize) -> Option<Target> {
        Some(Target {
            id: [id; 32],
            title: format!("Book {id}.pdf"),
            page,
            count: 10,
        })
    }

    fn run(events: impl IntoIterator<Item = (u64, Option<Target>, bool)>) -> Library {
        let mut clock = Clock::default();
        let mut library = Library::default();
        let start = Instant::now();
        let date = Local.with_ymd_and_hms(2025, 1, 14, 0, 0, 0).unwrap();
        let mut total = 0;
        for (ms, target, activity) in events {
            let changed = clock.sample(
                target,
                activity,
                start + Duration::from_millis(ms),
                date + TimeDelta::milliseconds(ms as i64),
                &mut library,
            );
            let millis = library.books.values().map(Book::millis).sum::<u64>();
            assert_eq!(changed, millis > total);
            total = millis;
        }
        assert!(library.is_valid());
        library
    }

    #[test]
    fn skips_passed_pages_and_settles_only_the_previous_foreground_view() {
        let library = run([
            (0, page(1, 1), false),
            (1_999, page(1, 2), false),
            (3_999, page(2, 4), false),
            (3_999, page(2, 4), true),
            (6_999, None, false),
            (10_999, page(2, 4), false),
            (12_999, None, false),
        ]);
        let first = &library.books[&[1; 32]];
        let second = &library.books[&[2; 32]];
        assert_eq!(first.millis(), 2_000);
        assert_eq!(
            first.days.values().next().unwrap().pages,
            BTreeSet::from([2])
        );
        assert_eq!(second.millis(), 5_000);
        assert_eq!(second.pages(), 1);
    }

    #[test]
    fn clips_idle_time_between_ticks_and_waits_for_input_to_resume() {
        let ticks = (0..=11).map(|i| (i * 11_300, page(1, 1), false));
        let library = run(ticks.chain([
            (127_000, page(1, 1), false),
            (130_000, page(1, 1), true),
            (133_000, page(1, 1), false),
        ]));
        assert_eq!(library.books[&[1; 32]].millis(), 123_000);
    }

    #[test]
    fn a_sleep_gap_never_credits_the_intervening_time() {
        let library = run([
            (0, page(1, 1), true),
            (3_000, page(1, 1), false),
            (18_000, page(1, 1), false),
            (21_000, page(1, 1), true),
            (24_000, page(1, 2), false),
            (27_000, None, false),
        ]);
        let book = &library.books[&[1; 32]];
        assert_eq!(book.millis(), 9_000);
        assert_eq!(book.pages(), 2);
    }

    #[test]
    fn the_first_dwell_splits_at_local_midnight_but_counts_one_book_page() {
        let library = run([(86_399_250, page(1, 1), false), (86_402_250, None, false)]);
        let book = &library.books[&[1; 32]];
        assert_eq!(book.pages(), 1);
        assert_eq!(book.days.len(), 2);
        assert_eq!(
            book.days[&NaiveDate::from_ymd_opt(2025, 1, 14).unwrap()].millis,
            750
        );
        assert_eq!(
            book.days[&NaiveDate::from_ymd_opt(2025, 1, 15).unwrap()].millis,
            2_250
        );
    }

    #[test]
    fn content_identity_survives_renames_and_invalid_records_are_rejected() {
        let mut renamed = page(1, 2);
        renamed.as_mut().unwrap().title = "Moved.pdf".into();
        let library = run([
            (0, page(1, 1), true),
            (3_000, renamed, false),
            (5_000, None, false),
        ]);
        let mut data = serde_json::to_value(library).unwrap();
        let mut copy: Library = serde_json::from_value(data.clone()).unwrap();
        assert!(copy.is_valid());
        assert_eq!(copy.books.len(), 1);
        let book = copy.books.get_mut(&[1; 32]).unwrap();
        assert_eq!(book.title, "Moved.pdf");
        assert_eq!(book.pages(), 2);
        book.count = 1;
        assert!(!copy.is_valid());
        let books = data["books"].as_array_mut().unwrap();
        books.push(books[0].clone());
        assert!(serde_json::from_value::<Library>(data).is_err());
    }
}
