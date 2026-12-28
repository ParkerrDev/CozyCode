//! Today's running totals, kept in memory by the daemon.
//!
//! The status file is written every few seconds, and reading the database
//! for each write would be work for nothing: the daemon is the only writer,
//! so it knows what it has recorded. The tally is loaded from the database
//! when the daemon starts and when the day turns, and each span that ends is
//! added to it. The span still open is added when the totals are asked for.

use crate::span::Span;
use crate::store::AppTotal;
use crate::time::{Day, Millis};
use std::collections::BTreeMap;

/// The most apps one day's tally holds. A day has at most a few thousand
/// spans, since none is shorter than a second; this is for the reader.
const MAX_APPS: usize = 10_000;

/// Time per app on one day.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tally {
    day: Day,
    millis: BTreeMap<String, Millis>,
}

impl Tally {
    /// An empty tally for `day`.
    #[must_use]
    pub fn new(day: Day) -> Self {
        Self {
            day,
            millis: BTreeMap::new(),
        }
    }

    /// A tally for `day` that starts from what the database already holds.
    #[must_use]
    pub fn with(day: Day, recorded: Vec<AppTotal>) -> Self {
        let mut tally = Self::new(day);
        for total in recorded {
            tally.add(&total.app, total.millis);
        }
        tally
    }

    /// The day this tally is of.
    #[must_use]
    pub fn day(&self) -> Day {
        self.day
    }

    /// Add `millis` to `app`. Nothing is added to an app the tally has no
    /// room to hold.
    pub fn add(&mut self, app: &str, millis: Millis) {
        if let Some(sum) = self.millis.get_mut(app) {
            *sum = sum.saturating_add(millis);
        } else if self.millis.len() < MAX_APPS {
            self.millis.insert(app.to_string(), millis);
        }
    }

    /// Time per app, the most first, with the span that is still open (if
    /// any) counted up to its end.
    #[must_use]
    pub fn totals(&self, open: Option<&Span>) -> Vec<AppTotal> {
        let mut millis = self.millis.clone();
        if let Some(span) = open {
            let sum = millis.entry(span.app.clone()).or_insert(0);
            *sum = sum.saturating_add(span.end.saturating_sub(span.start).max(0));
        }
        let mut totals: Vec<AppTotal> = millis
            .into_iter()
            .map(|(app, millis)| AppTotal { app, millis })
            .collect();
        totals.sort_by(|a, b| b.millis.cmp(&a.millis).then_with(|| a.app.cmp(&b.app)));
        totals
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day() -> Day {
        Day::parse("2026-10-10").unwrap()
    }

    fn open(app: &str, start: Millis, end: Millis) -> Span {
        Span {
            app: app.into(),
            title: None,
            start,
            end,
        }
    }

    #[test]
    fn totals_add_up_per_app_and_sort_the_most_first() {
        let mut tally = Tally::new(day());
        tally.add("kitty", 3_000);
        tally.add("firefox", 5_000);
        tally.add("kitty", 4_000);
        let totals = tally.totals(None);
        assert_eq!(
            totals[0],
            AppTotal {
                app: "kitty".into(),
                millis: 7_000
            }
        );
        assert_eq!(totals[1].app, "firefox");
        assert_eq!(tally.day(), day());
    }

    #[test]
    fn equal_times_are_sorted_by_name_so_the_order_is_stable() {
        let mut tally = Tally::new(day());
        tally.add("b", 1_000);
        tally.add("a", 1_000);
        let apps: Vec<_> = tally.totals(None).into_iter().map(|t| t.app).collect();
        assert_eq!(apps, vec!["a", "b"]);
    }

    #[test]
    fn the_open_span_counts_up_to_its_end_without_being_added() {
        let mut tally = Tally::with(
            day(),
            vec![AppTotal {
                app: "kitty".into(),
                millis: 10_000,
            }],
        );
        let span = open("kitty", 100_000, 160_000);
        assert_eq!(tally.totals(Some(&span))[0].millis, 70_000);
        assert_eq!(tally.totals(None)[0].millis, 10_000);
        let other = open("firefox", 0, 20_000);
        assert_eq!(tally.totals(Some(&other)).len(), 2);
        tally.add("kitty", 0);
    }

    #[test]
    fn a_tally_does_not_grow_without_bound() {
        let mut tally = Tally::new(day());
        for n in 0..MAX_APPS + 50 {
            tally.add(&format!("app{n}"), 1);
        }
        assert_eq!(tally.totals(None).len(), MAX_APPS);
        // An app already held still gets its time.
        tally.add("app0", 5);
        assert_eq!(tally.totals(None)[0].app, "app0");
    }
}
