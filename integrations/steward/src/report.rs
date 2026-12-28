//! Reports: the day, the week and the apps, read from the database.
//!
//! Readers only read. They work whether or not the daemon is running, and
//! show what it has written so far, which for a span still open is up to a
//! few seconds old.

use crate::lock::RunLock;
use crate::names::Names;
use crate::paths::Paths;
use crate::status::{self, Status, Today};
use crate::store::{AppTotal, DayTotal, Reader, StoreError};
use crate::time::{Calendar, Day, Millis, SECOND};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// How many days "the week" is: today and the six before it.
pub const WEEK_DAYS: u32 = 7;
/// The most days one report goes back.
pub const MAX_REPORT_DAYS: u32 = 3_650;

/// Whole seconds in `millis`, never negative.
#[must_use]
pub fn seconds(millis: Millis) -> u64 {
    u64::try_from(millis / SECOND).unwrap_or(0)
}

/// One day, by app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DayReport {
    pub day: Day,
    pub millis: Millis,
    /// Most time first.
    pub apps: Vec<AppTotal>,
}

/// The last seven days, one entry each, the earliest first and today last.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WeekReport {
    pub days: Vec<DayTotal>,
}

/// A stretch of days, by app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppsReport {
    pub from: Day,
    pub to: Day,
    pub days: u32,
    pub millis: Millis,
    /// Most time first.
    pub apps: Vec<AppTotal>,
}

/// What can go wrong asking for a report or the status.
#[derive(Debug, thiserror::Error)]
pub enum ReportError {
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// What is going on now: the daemon's own status if it is running and
/// writing it, and otherwise what the database says about today.
///
/// A daemon that holds its lock but has no fresh status (it has only just
/// started, or is stuck) is running, and nothing more is known of it.
///
/// # Errors
///
/// When the database exists but cannot be read.
pub fn current_status(
    paths: &Paths,
    calendar: &Calendar,
    now: Millis,
    names: impl FnOnce() -> Names,
) -> Result<Status, ReportError> {
    let running = RunLock::is_held(&paths.lock_file());
    let written = status::read(&paths.status_file()).ok().flatten();
    if let Some(live) = written.filter(|status| running && !status.is_stale(now)) {
        return Ok(Status {
            running: true,
            ..live
        });
    }
    let today = match Reader::open(&paths.database()) {
        Ok(reader) => {
            let report = today(&reader, calendar, now)?;
            Today {
                day: report.day,
                now,
                totals: report.apps,
            }
        }
        Err(StoreError::Missing(_)) => Today {
            day: calendar.day_of(now),
            now,
            totals: Vec::new(),
        },
        Err(why) => return Err(why.into()),
    };
    Ok(Status {
        running,
        ..Status::stopped(&today, &names())
    })
}

fn app_json(total: &AppTotal, names: &Names) -> Value {
    json!({
        "app": total.app,
        "name": names.display(&total.app),
        "seconds": seconds(total.millis),
    })
}

fn sum(apps: &[AppTotal]) -> Millis {
    apps.iter()
        .fold(0, |sum, total| sum.saturating_add(total.millis))
}

/// Today, from the start of the local day to now.
///
/// # Errors
///
/// When the database cannot be read.
pub fn today(reader: &Reader, calendar: &Calendar, now: Millis) -> Result<DayReport, StoreError> {
    let day = calendar.day_of(now);
    let apps = reader.totals_by_app(day, day)?;
    Ok(DayReport {
        day,
        millis: sum(&apps),
        apps,
    })
}

/// The last seven days, with a zero for each day that has no time.
///
/// # Errors
///
/// When the database cannot be read.
pub fn week(reader: &Reader, calendar: &Calendar, now: Millis) -> Result<WeekReport, StoreError> {
    let last = calendar.day_of(now);
    let first = last.minus_days(WEEK_DAYS.saturating_sub(1));
    let recorded: BTreeMap<Day, Millis> = reader
        .totals_by_day(first, last)?
        .into_iter()
        .map(|total| (total.day, total.millis))
        .collect();
    let mut days = Vec::new();
    for back in (0..WEEK_DAYS).rev() {
        let day = last.minus_days(back);
        let millis = recorded.get(&day).copied().unwrap_or(0);
        days.push(DayTotal { day, millis });
    }
    Ok(WeekReport { days })
}

/// The apps over the last `days` days, today included.
///
/// # Errors
///
/// When the database cannot be read.
pub fn apps(
    reader: &Reader,
    calendar: &Calendar,
    now: Millis,
    days: u32,
) -> Result<AppsReport, StoreError> {
    let days = days.clamp(1, MAX_REPORT_DAYS);
    let to = calendar.day_of(now);
    let from = to.minus_days(days.saturating_sub(1));
    let apps = reader.totals_by_app(from, to)?;
    Ok(AppsReport {
        from,
        to,
        days,
        millis: sum(&apps),
        apps,
    })
}

impl DayReport {
    /// The report as JSON: `{"date", "seconds", "apps": [{"app", "name", "seconds"}]}`.
    #[must_use]
    pub fn to_json(&self, names: &Names) -> Value {
        json!({
            "date": self.day.to_string(),
            "seconds": seconds(self.millis),
            "apps": self.apps.iter().map(|total| app_json(total, names)).collect::<Vec<_>>(),
        })
    }
}

impl WeekReport {
    /// The seven days' total.
    #[must_use]
    pub fn millis(&self) -> Millis {
        self.days
            .iter()
            .fold(0, |sum, day| sum.saturating_add(day.millis))
    }

    /// The report as JSON: `{"seconds", "days": [{"date", "weekday", "seconds"}]}`.
    #[must_use]
    pub fn to_json(&self) -> Value {
        let days: Vec<Value> = self
            .days
            .iter()
            .map(|day| {
                json!({
                    "date": day.day.to_string(),
                    "weekday": day.day.weekday(),
                    "seconds": seconds(day.millis),
                })
            })
            .collect();
        json!({ "seconds": seconds(self.millis()), "days": days })
    }
}

impl AppsReport {
    /// The report as JSON:
    /// `{"from", "to", "days", "seconds", "apps": [{"app", "name", "seconds"}]}`.
    #[must_use]
    pub fn to_json(&self, names: &Names) -> Value {
        json!({
            "from": self.from.to_string(),
            "to": self.to.to_string(),
            "days": self.days,
            "seconds": seconds(self.millis),
            "apps": self.apps.iter().map(|total| app_json(total, names)).collect::<Vec<_>>(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::span::Span;
    use crate::store::Store;
    use crate::time::HOUR;

    /// Noon on 2026-10-10 in UTC, the day the tests call today.
    const NOON: Millis = 1_791_633_600_000;

    fn database(spans: &[(&str, &str, Millis)]) -> (tempfile::TempDir, Reader) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("steward.db");
        let store = Store::open(&path).unwrap();
        for (app, day, millis) in spans {
            let span = Span {
                app: (*app).to_string(),
                title: None,
                start: 0,
                end: *millis,
            };
            store.insert(&span, Day::parse(day).unwrap()).unwrap();
        }
        let reader = Reader::open(&path).unwrap();
        (dir, reader)
    }

    #[test]
    fn today_is_the_apps_of_the_local_day_and_their_sum() {
        let (_dir, reader) = database(&[
            ("kitty", "2026-10-10", 2 * HOUR),
            ("firefox", "2026-10-10", HOUR),
            ("kitty", "2026-10-09", 5 * HOUR),
        ]);
        let report = today(&reader, &Calendar::fixed(0), NOON).unwrap();
        assert_eq!(report.day.to_string(), "2026-10-10");
        assert_eq!(report.millis, 3 * HOUR);
        assert_eq!(report.apps[0].app, "kitty");
        let json = report.to_json(&Names::none());
        assert_eq!(json["seconds"], 10_800);
        assert_eq!(json["apps"][1]["app"], "firefox");
        assert_eq!(json["apps"][1]["name"], "firefox");
        assert_eq!(json["apps"][1]["seconds"], 3_600);
    }

    #[test]
    fn the_week_has_seven_days_with_zeros_where_nothing_was_recorded() {
        let (_dir, reader) = database(&[
            ("kitty", "2026-10-10", HOUR),
            ("kitty", "2026-10-08", 2 * HOUR),
            ("kitty", "2026-10-03", 9 * HOUR),
        ]);
        let report = week(&reader, &Calendar::fixed(0), NOON).unwrap();
        let days: Vec<_> = report
            .days
            .iter()
            .map(|d| (d.day.to_string(), d.millis / HOUR))
            .collect();
        assert_eq!(days.len(), 7);
        assert_eq!(days[0].0, "2026-10-04");
        assert_eq!(days[6], ("2026-10-10".to_string(), 1));
        assert_eq!(days[4], ("2026-10-08".to_string(), 2));
        assert_eq!(days[5], ("2026-10-09".to_string(), 0));
        // The 3rd is eight days back: out of the week.
        assert_eq!(report.millis(), 3 * HOUR);
        assert_eq!(report.to_json()["days"][6]["weekday"], "Sat");
    }

    #[test]
    fn apps_cover_the_days_asked_for_and_never_less_than_one() {
        let (_dir, reader) = database(&[
            ("kitty", "2026-10-10", HOUR),
            ("firefox", "2026-10-09", 2 * HOUR),
            ("code", "2026-10-01", 3 * HOUR),
        ]);
        let calendar = Calendar::fixed(0);
        let two = apps(&reader, &calendar, NOON, 2).unwrap();
        assert_eq!(
            (two.from.to_string(), two.to.to_string()),
            ("2026-10-09".into(), "2026-10-10".into())
        );
        assert_eq!(two.apps.len(), 2);
        assert_eq!(apps(&reader, &calendar, NOON, 0).unwrap().days, 1);
        assert_eq!(apps(&reader, &calendar, NOON, 30).unwrap().apps.len(), 3);
        assert_eq!(
            apps(&reader, &calendar, NOON, 30)
                .unwrap()
                .to_json(&Names::none())["days"],
            30
        );
    }

    fn paths_in(dir: &std::path::Path) -> Paths {
        Paths::resolve(&crate::paths::Env {
            home: Some(dir.join("home").into()),
            xdg_data_home: Some(dir.join("data").into()),
            xdg_config_home: Some(dir.join("config").into()),
            xdg_runtime_dir: Some(dir.join("run").into()),
            steward_runtime_dir: None,
        })
        .unwrap()
    }

    #[test]
    fn without_a_daemon_the_status_comes_from_the_database_and_says_it_is_not_running() {
        let dir = tempfile::tempdir().unwrap();
        let paths = paths_in(dir.path());
        let calendar = Calendar::fixed(0);
        // Nothing at all yet: an empty day.
        let none = current_status(&paths, &calendar, NOON, Names::none).unwrap();
        assert!(!none.running && !none.present);
        assert_eq!((none.today_seconds, none.date.as_str()), (0, "2026-10-10"));
        // With a database: what it holds for today.
        let store = Store::open(&paths.database()).unwrap();
        let span = Span {
            app: "kitty".into(),
            title: None,
            start: 0,
            end: 90_000,
        };
        store
            .insert(&span, Day::parse("2026-10-10").unwrap())
            .unwrap();
        let status = current_status(&paths, &calendar, NOON, Names::none).unwrap();
        assert!(!status.running);
        assert_eq!(status.today_seconds, 90);
        assert_eq!(status.top_apps[0].app, "kitty");
        // A status file left behind by a daemon that is gone is not believed.
        let stale = Status {
            app: Some("ghost".into()),
            running: true,
            present: true,
            ..status
        };
        status::write(&paths.status_file(), &stale).unwrap();
        let again = current_status(&paths, &calendar, NOON, Names::none).unwrap();
        assert!(!again.running);
        assert_eq!(again.app, None);
    }

    #[test]
    fn a_running_daemons_own_status_is_what_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let paths = paths_in(dir.path());
        let _place = RunLock::acquire(&paths.lock_file()).unwrap();
        let today = Today {
            day: Day::parse("2026-10-10").unwrap(),
            now: NOON,
            totals: vec![AppTotal {
                app: "kitty".into(),
                millis: 61_000,
            }],
        };
        let written = Status::new(true, true, Some("kitty"), &today, &Names::none());
        status::write(&paths.status_file(), &written).unwrap();
        let seen = current_status(&paths, &Calendar::fixed(0), NOON, Names::none).unwrap();
        assert_eq!(seen, written);
        // Old, with the lock held: running, and nothing more is known.
        let later = NOON + 120 * SECOND;
        let stuck = current_status(&paths, &Calendar::fixed(0), later, Names::none).unwrap();
        assert!(stuck.running && !stuck.present);
        assert_eq!(stuck.app, None);
    }

    #[test]
    fn seconds_are_whole_and_never_negative() {
        assert_eq!(seconds(1_999), 1);
        assert_eq!(seconds(-5_000), 0);
    }
}
