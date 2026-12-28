//! Time: a clock to ask, and a calendar to place instants on local days.
//!
//! Everything that depends on the time of day takes it as an argument, a count
//! of milliseconds since the Unix epoch. The logic that decides what to record
//! is therefore tested by handing it times, never by waiting for them.

use jiff::civil::Date;
use jiff::tz::{Offset, TimeZone};
use jiff::{Span as Interval, Timestamp};
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

/// Milliseconds since the Unix epoch.
pub type Millis = i64;

/// One second, in [`Millis`].
pub const SECOND: Millis = 1_000;
/// One minute, in [`Millis`].
pub const MINUTE: Millis = 60 * SECOND;
/// One hour, in [`Millis`].
pub const HOUR: Millis = 60 * MINUTE;
/// One day of 24 hours, in [`Millis`]. A local day can be an hour longer or
/// shorter where the clocks change; [`Calendar`] knows when.
pub const DAY: Millis = 24 * HOUR;

/// Something that can say what time it is.
pub trait Clock: Send + Sync {
    /// Now, as milliseconds since the Unix epoch.
    fn now(&self) -> Millis;
}

/// The wall clock.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Millis {
        match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(since) => Millis::try_from(since.as_millis()).unwrap_or(Millis::MAX),
            // A clock set before 1970 has nothing sensible to say.
            Err(_) => 0,
        }
    }
}

/// A clock that moves only when it is told to, for tests and simulations.
///
/// Clones share one time, so a test can hold a copy while the code under test
/// holds another.
#[derive(Clone, Debug, Default)]
pub struct FakeClock {
    now: Arc<Mutex<Millis>>,
}

impl FakeClock {
    /// A clock standing at `start`.
    #[must_use]
    pub fn new(start: Millis) -> Self {
        Self {
            now: Arc::new(Mutex::new(start)),
        }
    }

    /// Put the clock at `to`, forward or back.
    pub fn set(&self, to: Millis) {
        *self.now.lock().unwrap_or_else(PoisonError::into_inner) = to;
    }

    /// Move the clock forward by `by`.
    pub fn advance(&self, by: Millis) {
        let mut now = self.now.lock().unwrap_or_else(PoisonError::into_inner);
        *now = now.saturating_add(by);
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Millis {
        *self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A date on the local calendar: the year, month and day a person would write.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Day(Date);

impl Day {
    /// The day written as `YYYY-MM-DD`, or none if it is not one.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        text.parse::<Date>().ok().map(Self)
    }

    /// The day `days` before this one, as far back as the calendar goes.
    #[must_use]
    pub fn minus_days(self, days: u32) -> Self {
        let back = Interval::new().days(i64::from(days));
        self.0.checked_sub(back).map_or(self, Self)
    }

    /// The day after this one.
    #[must_use]
    pub fn next(self) -> Self {
        self.0.tomorrow().map_or(self, Self)
    }

    /// The day as people write it in a list: `Sat 10 Oct`.
    #[must_use]
    pub fn label(self) -> String {
        jiff::fmt::strtime::format("%a %-d %b", self.0).unwrap_or_else(|_| self.to_string())
    }

    /// The day's weekday, abbreviated: `Sat`.
    #[must_use]
    pub fn weekday(self) -> String {
        jiff::fmt::strtime::format("%a", self.0).unwrap_or_default()
    }
}

impl fmt::Display for Day {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:04}-{:02}-{:02}",
            self.0.year(),
            self.0.month(),
            self.0.day()
        )
    }
}

/// Where instants fall on the local calendar: which day, and when the next
/// one starts.
///
/// A day is not always 24 hours long, so a day is never found by dividing.
/// The calendar asks the time zone, which knows when the clocks change.
#[derive(Clone, Debug)]
pub struct Calendar {
    zone: TimeZone,
}

impl Calendar {
    /// The time zone this machine is set to.
    #[must_use]
    pub fn system() -> Self {
        Self {
            zone: TimeZone::system(),
        }
    }

    /// A zone that is `seconds` east of UTC all year, with no clock changes.
    /// What a test uses when the date arithmetic is not what it is testing.
    #[must_use]
    pub fn fixed(seconds: i32) -> Self {
        let zone = Offset::from_seconds(seconds).map_or(TimeZone::UTC, TimeZone::fixed);
        Self { zone }
    }

    /// A zone from the IANA database, such as `America/Los_Angeles`, or none
    /// if the database has no such name.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        TimeZone::get(name).ok().map(|zone| Self { zone })
    }

    /// The local day that `at` falls on.
    #[must_use]
    pub fn day_of(&self, at: Millis) -> Day {
        Day(self.zone.to_datetime(timestamp(at)).date())
    }

    /// The instant a local day starts. Usually midnight, but not where
    /// midnight does not exist that day.
    #[must_use]
    pub fn start_of(&self, day: Day) -> Millis {
        day.0
            .at(12, 0, 0, 0)
            .to_zoned(self.zone.clone())
            .and_then(|noon| noon.start_of_day())
            .map_or(0, |start| start.timestamp().as_millisecond())
    }

    /// The first local midnight after `at`, always later than `at`.
    #[must_use]
    pub fn next_midnight(&self, at: Millis) -> Millis {
        let next = self.start_of(self.day_of(at).next());
        if next > at {
            next
        } else {
            at.saturating_add(DAY)
        }
    }
}

/// An instant as jiff holds it; one out of its range is held at the edge.
fn timestamp(at: Millis) -> Timestamp {
    Timestamp::from_millisecond(at).unwrap_or(if at < 0 {
        Timestamp::MIN
    } else {
        Timestamp::MAX
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A day with a clock change in it has an hour more or less.
    const LONG_DAY: Millis = DAY + HOUR;
    const SHORT_DAY: Millis = DAY - HOUR;

    /// An instant written as people write one, in UTC.
    pub(crate) fn utc(text: &str) -> Millis {
        text.parse::<Timestamp>().unwrap().as_millisecond()
    }

    #[test]
    fn a_fake_clock_moves_only_when_told_and_its_clones_agree() {
        let clock = FakeClock::new(5 * SECOND);
        let other = clock.clone();
        assert_eq!(other.now(), 5_000);
        clock.advance(2 * SECOND);
        assert_eq!(other.now(), 7_000);
        other.set(1);
        assert_eq!(clock.now(), 1);
    }

    #[test]
    fn the_system_clock_is_after_the_year_2020() {
        assert!(SystemClock.now() > utc("2020-01-01T00:00:00Z"));
    }

    #[test]
    fn a_day_is_written_and_read_the_same_way() {
        let day = Day::parse("2026-10-09").unwrap();
        assert_eq!(day.to_string(), "2026-10-09");
        assert_eq!(day.next().to_string(), "2026-10-10");
        assert_eq!(day.minus_days(9).to_string(), "2026-09-30");
        assert_eq!(day.label(), "Fri 9 Oct");
        assert_eq!(day.weekday(), "Fri");
        assert!(Day::parse("tomorrow").is_none());
        assert!(Day::parse("2026-13-01").is_none());
    }

    #[test]
    fn a_fixed_zone_puts_midnight_at_its_offset() {
        // Eight hours behind UTC: local midnight is 08:00 UTC.
        let calendar = Calendar::fixed(-8 * 3600);
        let at = utc("2026-10-10T07:59:59Z");
        assert_eq!(calendar.day_of(at).to_string(), "2026-10-09");
        assert_eq!(calendar.next_midnight(at), utc("2026-10-10T08:00:00Z"));
        let after = utc("2026-10-10T08:00:00Z");
        assert_eq!(calendar.day_of(after).to_string(), "2026-10-10");
        assert_eq!(calendar.next_midnight(after), utc("2026-10-11T08:00:00Z"));
    }

    #[test]
    fn a_day_with_a_clock_change_is_not_24_hours_long() {
        let Some(calendar) = Calendar::named("America/Los_Angeles") else {
            // No zone database on this machine: nothing to check against.
            return;
        };
        // Clocks go back on 1 Nov 2026: that day has 25 hours.
        let start = calendar.start_of(Day::parse("2026-11-01").unwrap());
        assert_eq!(start, utc("2026-11-01T07:00:00Z"));
        assert_eq!(
            calendar.next_midnight(start),
            start.saturating_add(LONG_DAY)
        );
        // Clocks go forward on 8 Mar 2026: that day has 23 hours.
        let start = calendar.start_of(Day::parse("2026-03-08").unwrap());
        assert_eq!(
            calendar.next_midnight(start),
            start.saturating_add(SHORT_DAY)
        );
    }

    #[test]
    fn an_instant_outside_the_calendar_does_not_panic() {
        let calendar = Calendar::fixed(0);
        let _ = calendar.day_of(Millis::MAX);
        let _ = calendar.day_of(Millis::MIN);
        assert!(calendar.next_midnight(Millis::MAX) >= Millis::MAX - 1);
    }
}
