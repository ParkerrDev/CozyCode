//! The database: one writer, which is the daemon, and any number of readers,
//! which open it read-only.
//!
//! One table holds the spans:
//!
//! ```sql
//! CREATE TABLE span (
//!   id       INTEGER PRIMARY KEY,
//!   app      TEXT NOT NULL,     -- the window class
//!   title    TEXT,              -- NULL unless titles are turned on
//!   start_ms INTEGER NOT NULL,  -- Unix time in milliseconds
//!   end_ms   INTEGER NOT NULL,  -- Unix time in milliseconds, >= start_ms
//!   day      TEXT NOT NULL      -- the local date it falls on: YYYY-MM-DD
//! ) STRICT;
//! ```
//!
//! A span never crosses local midnight, so a day's total is the sum of
//! `end_ms - start_ms` over that day's rows. `day` is written when the span
//! is, so a day stays the day it was even if the time zone changes later. A
//! span that is still open has a row whose `end_ms` is moved forward every
//! few seconds, so a crash loses almost nothing and a reader sees the span.

use crate::span::Span;
use crate::time::{Day, Millis};
use rusqlite::{Connection, OpenFlags, params};
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The schema this build writes and understands.
const SCHEMA_VERSION: i64 = 1;
/// How long a statement waits for a lock before giving up.
const BUSY: Duration = Duration::from_secs(5);
/// The most apps one report lists; more would be a table, not a report.
const MAX_APPS: i64 = 500;
/// The most days one report spans.
const MAX_DAYS: i64 = 4_000;

const CREATE: &str = "
BEGIN;
CREATE TABLE span (
  id       INTEGER PRIMARY KEY,
  app      TEXT NOT NULL,
  title    TEXT,
  start_ms INTEGER NOT NULL,
  end_ms   INTEGER NOT NULL CHECK (end_ms >= start_ms),
  day      TEXT NOT NULL
) STRICT;
CREATE INDEX span_day ON span (day);
CREATE TABLE notice (
  day TEXT NOT NULL,
  app TEXT NOT NULL,
  PRIMARY KEY (day, app)
) STRICT, WITHOUT ROWID;
PRAGMA user_version = 1;
COMMIT;
";

/// Why the database could not be used.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("cannot create {}: {why}", .path.display())]
    Create { path: PathBuf, why: io::Error },
    #[error("there is no database at {} yet", .0.display())]
    Missing(PathBuf),
    #[error(
        "{} was written by a newer steward (schema {found}, this one knows {SCHEMA_VERSION})",
        .path.display()
    )]
    TooNew { path: PathBuf, found: i64 },
    #[error("the database failed: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

/// Names a row in the database.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowId(i64);

/// Time spent in one app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppTotal {
    pub app: String,
    pub millis: Millis,
}

/// Time spent on one day.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DayTotal {
    pub day: Day,
    pub millis: Millis,
}

/// Everything recorded about one app: when it was last in front, and for how
/// long in all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppUsage {
    pub app: String,
    pub first_day: Day,
    pub last_day: Day,
    pub millis: Millis,
}

/// The most apps [`Reader::usage_by_app`] reads.
pub const MAX_USAGE_APPS: i64 = 20_000;

/// What the database holds, in brief.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Summary {
    pub spans: u64,
    pub first_day: Option<Day>,
}

/// The database, opened for writing. Only the daemon has one.
#[derive(Debug)]
pub struct Store {
    conn: Connection,
}

impl Store {
    /// Open the database at `path`, making it (and its directory, readable
    /// by the owner alone) if it is not there.
    ///
    /// # Errors
    ///
    /// When the directory or file cannot be made or opened, or the database
    /// was written by a newer steward than this one.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        if let Some(dir) = path.parent() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .map_err(|why| StoreError::Create {
                    path: dir.to_path_buf(),
                    why,
                })?;
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(BUSY)?;
        let mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
        debug_assert_eq!(mode, "wal");
        conn.execute_batch("PRAGMA synchronous = NORMAL;")?;
        migrate(&conn, path)?;
        // What a person did on their computer is for them alone.
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(|why| {
            StoreError::Create {
                path: path.to_path_buf(),
                why,
            }
        })?;
        let store = Self { conn };
        store.prune()?;
        Ok(store)
    }

    /// Remove rows that record no time at all: a span that was opened and
    /// then taken back, or cut to nothing.
    fn prune(&self) -> Result<(), StoreError> {
        self.conn
            .execute("DELETE FROM span WHERE end_ms <= start_ms", [])?;
        Ok(())
    }

    /// Add a span, which fell on `day`.
    ///
    /// # Errors
    ///
    /// When the database refuses the write.
    pub fn insert(&self, span: &Span, day: Day) -> Result<RowId, StoreError> {
        self.conn.execute(
            "INSERT INTO span (app, title, start_ms, end_ms, day) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                span.app,
                span.title,
                span.start,
                span.end.max(span.start),
                day.to_string()
            ],
        )?;
        Ok(RowId(self.conn.last_insert_rowid()))
    }

    /// Move the end of a span forward (or back, if it was cut short).
    ///
    /// # Errors
    ///
    /// When the database refuses the write.
    pub fn set_end(&self, row: RowId, end: Millis) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE span SET end_ms = max(?1, start_ms) WHERE id = ?2",
            params![end, row.0],
        )?;
        Ok(())
    }

    /// Take a span back.
    ///
    /// # Errors
    ///
    /// When the database refuses the write.
    pub fn delete(&self, row: RowId) -> Result<(), StoreError> {
        self.conn
            .execute("DELETE FROM span WHERE id = ?1", params![row.0])?;
        Ok(())
    }

    /// Time per app on `day`, the most first.
    ///
    /// # Errors
    ///
    /// When the database cannot be read.
    pub fn totals_for_day(&self, day: Day) -> Result<Vec<AppTotal>, StoreError> {
        totals_by_app(&self.conn, day, day)
    }

    /// The apps whose limit has already been announced on `day`.
    ///
    /// # Errors
    ///
    /// When the database cannot be read.
    pub fn announced(&self, day: Day) -> Result<Vec<String>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT app FROM notice WHERE day = ?1 LIMIT ?2")?;
        let rows = statement.query_map(params![day.to_string(), MAX_APPS], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Remember that the limit for `app` was announced on `day`, so it is
    /// announced once a day even if the daemon restarts.
    ///
    /// # Errors
    ///
    /// When the database refuses the write.
    pub fn announce(&self, day: Day, app: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT OR IGNORE INTO notice (day, app) VALUES (?1, ?2)",
            params![day.to_string(), app],
        )?;
        Ok(())
    }
}

/// Make the schema current, or say that it is newer than this knows.
fn migrate(conn: &Connection, path: &Path) -> Result<(), StoreError> {
    let found: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    match found {
        0 => conn.execute_batch(CREATE).map_err(StoreError::from),
        SCHEMA_VERSION => Ok(()),
        found => Err(StoreError::TooNew {
            path: path.to_path_buf(),
            found,
        }),
    }
}

/// The database, opened for reading only.
#[derive(Debug)]
pub struct Reader {
    conn: Connection,
}

impl Reader {
    /// Open the database at `path` without any power to change it.
    ///
    /// # Errors
    ///
    /// [`StoreError::Missing`] if there is no database yet, or another error
    /// if it cannot be opened or was written by a newer steward.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        if !path.exists() {
            return Err(StoreError::Missing(path.to_path_buf()));
        }
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(BUSY)?;
        let found: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if found > SCHEMA_VERSION {
            return Err(StoreError::TooNew {
                path: path.to_path_buf(),
                found,
            });
        }
        Ok(Self { conn })
    }

    /// How many spans there are, and the first day any is on.
    ///
    /// # Errors
    ///
    /// When the database cannot be read.
    pub fn summary(&self) -> Result<Summary, StoreError> {
        let (spans, first): (i64, Option<String>) =
            self.conn
                .query_row("SELECT COUNT(*), MIN(day) FROM span", [], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?;
        Ok(Summary {
            spans: u64::try_from(spans).unwrap_or(0),
            first_day: first.as_deref().and_then(Day::parse),
        })
    }

    /// Time per app from `from` to `to`, both included, the most first.
    ///
    /// # Errors
    ///
    /// When the database cannot be read.
    pub fn totals_by_app(&self, from: Day, to: Day) -> Result<Vec<AppTotal>, StoreError> {
        totals_by_app(&self.conn, from, to)
    }

    /// Every app ever recorded, with its first and last day and its time in
    /// all, the most time first.
    ///
    /// # Errors
    ///
    /// When the database cannot be read.
    pub fn usage_by_app(&self) -> Result<Vec<AppUsage>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT app, MIN(day), MAX(day), SUM(end_ms - start_ms) FROM span
             GROUP BY app ORDER BY 4 DESC LIMIT ?1",
        )?;
        let rows = statement.query_map(params![MAX_USAGE_APPS], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Millis>(3)?,
            ))
        })?;
        let mut usage = Vec::new();
        for row in rows {
            let (app, first, last, millis) = row?;
            if let (Some(first_day), Some(last_day)) = (Day::parse(&first), Day::parse(&last)) {
                usage.push(AppUsage {
                    app,
                    first_day,
                    last_day,
                    millis,
                });
            }
        }
        Ok(usage)
    }

    /// Time per day from `from` to `to`, both included, the earliest first.
    /// A day with no time has no entry.
    ///
    /// # Errors
    ///
    /// When the database cannot be read.
    pub fn totals_by_day(&self, from: Day, to: Day) -> Result<Vec<DayTotal>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT day, SUM(end_ms - start_ms) FROM span
             WHERE day >= ?1 AND day <= ?2 GROUP BY day ORDER BY day LIMIT ?3",
        )?;
        let rows = statement
            .query_map(params![from.to_string(), to.to_string(), MAX_DAYS], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Millis>(1)?))
            })?;
        let mut totals = Vec::new();
        for row in rows {
            let (day, millis) = row?;
            if let Some(day) = Day::parse(&day) {
                totals.push(DayTotal { day, millis });
            }
        }
        Ok(totals)
    }
}

fn totals_by_app(conn: &Connection, from: Day, to: Day) -> Result<Vec<AppTotal>, StoreError> {
    let mut statement = conn.prepare(
        "SELECT app, SUM(end_ms - start_ms) AS ms FROM span
         WHERE day >= ?1 AND day <= ?2 GROUP BY app ORDER BY ms DESC, app LIMIT ?3",
    )?;
    let rows = statement.query_map(params![from.to_string(), to.to_string(), MAX_APPS], |row| {
        Ok(AppTotal {
            app: row.get(0)?,
            millis: row.get(1)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::SECOND;

    fn day(text: &str) -> Day {
        Day::parse(text).unwrap()
    }

    fn span(app: &str, start: Millis, end: Millis) -> Span {
        Span {
            app: app.into(),
            title: None,
            start,
            end,
        }
    }

    fn open_in(dir: &tempfile::TempDir) -> (Store, PathBuf) {
        let path = dir.path().join("data").join("steward.db");
        (Store::open(&path).unwrap(), path)
    }

    #[test]
    fn the_database_and_its_directory_are_for_the_owner_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (_store, path) = open_in(&dir);
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);
    }

    #[test]
    fn spans_are_added_moved_and_taken_back() {
        let dir = tempfile::tempdir().unwrap();
        let (store, path) = open_in(&dir);
        let today = day("2026-10-10");
        let row = store.insert(&span("kitty", 0, 10 * SECOND), today).unwrap();
        store
            .insert(&span("firefox", 10 * SECOND, 40 * SECOND), today)
            .unwrap();
        let reader = Reader::open(&path).unwrap();
        let totals = reader.totals_by_app(today, today).unwrap();
        assert_eq!(
            totals,
            vec![
                AppTotal {
                    app: "firefox".into(),
                    millis: 30 * SECOND
                },
                AppTotal {
                    app: "kitty".into(),
                    millis: 10 * SECOND
                },
            ]
        );
        // A span still open has its end moved forward, and a reader sees it.
        store.set_end(row, 100 * SECOND).unwrap();
        assert_eq!(reader.totals_by_app(today, today).unwrap()[0].app, "kitty");
        // And one cut short moves back.
        store.set_end(row, 5 * SECOND).unwrap();
        assert_eq!(
            reader.totals_by_app(today, today).unwrap()[0].app,
            "firefox"
        );
        store.delete(row).unwrap();
        assert_eq!(reader.totals_by_app(today, today).unwrap().len(), 1);
    }

    #[test]
    fn days_are_totalled_in_order_and_a_day_with_nothing_is_absent() {
        let dir = tempfile::tempdir().unwrap();
        let (store, path) = open_in(&dir);
        store
            .insert(&span("a", 0, 60 * SECOND), day("2026-10-08"))
            .unwrap();
        store
            .insert(&span("b", 0, 30 * SECOND), day("2026-10-08"))
            .unwrap();
        store
            .insert(&span("a", 0, 10 * SECOND), day("2026-10-10"))
            .unwrap();
        let reader = Reader::open(&path).unwrap();
        let totals = reader
            .totals_by_day(day("2026-10-07"), day("2026-10-10"))
            .unwrap();
        assert_eq!(
            totals,
            vec![
                DayTotal {
                    day: day("2026-10-08"),
                    millis: 90 * SECOND
                },
                DayTotal {
                    day: day("2026-10-10"),
                    millis: 10 * SECOND
                },
            ]
        );
        let apps = reader
            .totals_by_app(day("2026-10-09"), day("2026-10-10"))
            .unwrap();
        assert_eq!(apps.len(), 1);
    }

    #[test]
    fn usage_by_app_has_each_apps_first_and_last_day() {
        let dir = tempfile::tempdir().unwrap();
        let (store, path) = open_in(&dir);
        store
            .insert(&span("a", 0, 60 * SECOND), day("2026-10-08"))
            .unwrap();
        store
            .insert(&span("a", 0, 10 * SECOND), day("2026-10-10"))
            .unwrap();
        store
            .insert(&span("b", 0, 5 * SECOND), day("2026-10-09"))
            .unwrap();
        let usage = Reader::open(&path).unwrap().usage_by_app().unwrap();
        assert_eq!(usage.len(), 2);
        assert_eq!(usage[0].app, "a");
        assert_eq!(usage[0].first_day, day("2026-10-08"));
        assert_eq!(usage[0].last_day, day("2026-10-10"));
        assert_eq!(usage[0].millis, 70 * SECOND);
    }

    #[test]
    fn the_summary_counts_spans_and_finds_the_first_day() {
        let dir = tempfile::tempdir().unwrap();
        let (store, path) = open_in(&dir);
        let reader = Reader::open(&path).unwrap();
        assert_eq!(
            reader.summary().unwrap(),
            Summary {
                spans: 0,
                first_day: None
            }
        );
        store
            .insert(&span("a", 0, SECOND), day("2026-10-08"))
            .unwrap();
        store
            .insert(&span("b", 0, SECOND), day("2026-10-03"))
            .unwrap();
        let summary = reader.summary().unwrap();
        assert_eq!(summary.spans, 2);
        assert_eq!(summary.first_day, Some(day("2026-10-03")));
    }

    #[test]
    fn a_title_is_stored_only_when_the_span_has_one() {
        let dir = tempfile::tempdir().unwrap();
        let (store, path) = open_in(&dir);
        let mut titled = span("firefox", 0, SECOND);
        titled.title = Some("a page".into());
        store.insert(&titled, day("2026-10-10")).unwrap();
        store
            .insert(&span("kitty", 0, SECOND), day("2026-10-10"))
            .unwrap();
        let conn = Connection::open(&path).unwrap();
        let stored: Vec<Option<String>> = conn
            .prepare("SELECT title FROM span ORDER BY id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(stored, vec![Some("a page".to_string()), None]);
    }

    #[test]
    fn opening_again_keeps_the_data_and_clears_spans_with_no_time() {
        let dir = tempfile::tempdir().unwrap();
        let (store, path) = open_in(&dir);
        store
            .insert(&span("kitty", 0, 10 * SECOND), day("2026-10-10"))
            .unwrap();
        store
            .insert(&span("blink", 5 * SECOND, 5 * SECOND), day("2026-10-10"))
            .unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        let totals = store.totals_for_day(day("2026-10-10")).unwrap();
        assert_eq!(totals.len(), 1);
        assert_eq!(totals[0].app, "kitty");
    }

    #[test]
    fn a_reader_cannot_write_and_a_missing_database_is_said() {
        let dir = tempfile::tempdir().unwrap();
        let missing = Reader::open(&dir.path().join("none.db")).unwrap_err();
        assert!(matches!(missing, StoreError::Missing(_)), "{missing}");
        let (_store, path) = open_in(&dir);
        let reader = Reader::open(&path).unwrap();
        let attempt = reader.conn.execute("DELETE FROM span", []);
        assert!(attempt.is_err());
    }

    #[test]
    fn a_database_from_the_future_is_refused_not_damaged() {
        let dir = tempfile::tempdir().unwrap();
        let (store, path) = open_in(&dir);
        store
            .conn
            .execute_batch("PRAGMA user_version = 99;")
            .unwrap();
        drop(store);
        let error = Store::open(&path).unwrap_err();
        assert!(
            matches!(error, StoreError::TooNew { found: 99, .. }),
            "{error}"
        );
        assert!(matches!(
            Reader::open(&path).unwrap_err(),
            StoreError::TooNew { .. }
        ));
    }

    #[test]
    fn a_limit_is_announced_once_a_day() {
        let dir = tempfile::tempdir().unwrap();
        let (store, path) = open_in(&dir);
        let today = day("2026-10-10");
        assert_eq!(store.announced(today).unwrap(), Vec::<String>::new());
        store.announce(today, "firefox").unwrap();
        store.announce(today, "firefox").unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!(store.announced(today).unwrap(), vec!["firefox".to_string()]);
        assert_eq!(
            store.announced(day("2026-10-11")).unwrap(),
            Vec::<String>::new()
        );
    }
}
