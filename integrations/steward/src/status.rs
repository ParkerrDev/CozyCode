//! The status interface: one JSON object answering "what is going on".
//!
//! This is the contract other projects rely on, so its fields are documented
//! in README.md and do not change meaning. New fields may be added; readers
//! should ignore ones they do not know. The same object is what
//! `steward status --json` prints and what the daemon keeps in
//! `$XDG_RUNTIME_DIR/steward/status.json`.

use crate::names::Names;
use crate::report::seconds;
use crate::store::AppTotal;
use crate::time::{Day, Millis, SECOND};
use serde::{Deserialize, Serialize};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

/// The version of this object's shape. It changes only when a field is
/// removed or changes meaning.
pub const SCHEMA: u32 = 1;
/// The most apps listed in `top_apps`.
pub const TOP_APPS: usize = 5;
/// A status file is a few hundred bytes; this is far more than any is.
const MAX_FILE_BYTES: u64 = 64 * 1024;
/// A status file not rewritten for this long, in seconds, was left by a
/// daemon that is gone.
pub const STALE_AFTER_SECONDS: u64 = 30;

/// Time in one app, as the status reports it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSeconds {
    /// The app: the window class, exactly as the compositor reports it.
    pub app: String,
    /// A name to show for it: the one in the app's desktop entry, or the
    /// class again if it has none.
    pub name: String,
    /// Whole seconds in it today.
    pub seconds: u64,
}

/// What is going on, as of `updated`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    /// Version of this object's shape: [`SCHEMA`].
    pub schema: u32,
    /// Whether the daemon is running.
    pub running: bool,
    /// Whether the person is at the machine: not idle, and not locked out.
    pub present: bool,
    /// The app that has focus, or `null` if none has (or the daemon is not
    /// running). Set whether or not the person is present.
    pub app: Option<String>,
    /// Whole seconds of attention today, over every app.
    pub today_seconds: u64,
    /// The apps with the most time today, the most first, at most
    /// [`TOP_APPS`] of them.
    pub top_apps: Vec<AppSeconds>,
    /// The local date that `today_seconds` is of: `YYYY-MM-DD`.
    pub date: String,
    /// When this was made, in seconds since the Unix epoch.
    pub updated: u64,
}

impl Status {
    /// The status for today's `totals`, with the person's state alongside.
    #[must_use]
    pub fn new(
        running: bool,
        present: bool,
        app: Option<&str>,
        today: &Today,
        names: &Names,
    ) -> Self {
        Self {
            schema: SCHEMA,
            running,
            present,
            app: app.map(str::to_string),
            today_seconds: seconds(
                today
                    .totals
                    .iter()
                    .fold(0, |sum: Millis, total| sum.saturating_add(total.millis)),
            ),
            top_apps: today
                .totals
                .iter()
                .take(TOP_APPS)
                .map(|total| AppSeconds {
                    app: total.app.clone(),
                    name: names.display(&total.app),
                    seconds: seconds(total.millis),
                })
                .collect(),
            date: today.day.to_string(),
            updated: seconds(today.now),
        }
    }

    /// The status of a daemon that is not running: nothing is happening, and
    /// today is whatever the database holds.
    #[must_use]
    pub fn stopped(today: &Today, names: &Names) -> Self {
        Self::new(false, false, None, today, names)
    }

    /// The object as one line of JSON.
    #[must_use]
    pub fn to_json(&self) -> String {
        // Plain data of strings and numbers: serialising it cannot fail, and
        // an empty answer is the honest result if it somehow did.
        serde_json::to_string(self).unwrap_or_default()
    }

    /// Whether this was written so long ago that its writer must be gone.
    #[must_use]
    pub fn is_stale(&self, now: Millis) -> bool {
        seconds(now).saturating_sub(self.updated) > STALE_AFTER_SECONDS
    }
}

/// Today as the status needs it: the totals for the day and when they are of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Today {
    pub day: Day,
    pub now: Millis,
    /// Most time first.
    pub totals: Vec<AppTotal>,
}

/// Why a status file could not be written or read.
#[derive(Debug, thiserror::Error)]
pub enum StatusError {
    #[error("cannot write {}: {why}", .path.display())]
    Write { path: PathBuf, why: io::Error },
    #[error("cannot read {}: {why}", .path.display())]
    Read { path: PathBuf, why: io::Error },
    #[error("{} is not a status: {why}", .path.display())]
    Parse {
        path: PathBuf,
        why: serde_json::Error,
    },
}

/// Write `status` to `path` by rename, so a reader sees the old whole file
/// or the new whole file and never half of one.
///
/// # Errors
///
/// When the directory or file cannot be written.
pub fn write(path: &Path, status: &Status) -> Result<(), StatusError> {
    let fail = |why| StatusError::Write {
        path: path.to_path_buf(),
        why,
    };
    if let Some(dir) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(fail)?;
    }
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temporary)
        .map_err(fail)?;
    let written = writeln!(file, "{}", status.to_json());
    drop(file);
    written
        .and_then(|()| std::fs::rename(&temporary, path))
        .inspect_err(|_| {
            std::fs::remove_file(&temporary).ok();
        })
        .map_err(fail)
}

/// The status in the file at `path`, or none if there is no file.
///
/// # Errors
///
/// When the file exists but cannot be read or is not a status.
pub fn read(path: &Path) -> Result<Option<Status>, StatusError> {
    let fail = |why| StatusError::Read {
        path: path.to_path_buf(),
        why,
    };
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(why) if why.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(why) => return Err(fail(why)),
    };
    let mut text = String::new();
    file.take(MAX_FILE_BYTES)
        .read_to_string(&mut text)
        .map_err(fail)?;
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|why| StatusError::Parse {
            path: path.to_path_buf(),
            why,
        })
}

/// The span of time a status is good for before it should be written again,
/// even if nothing has changed: `today_seconds` moves on.
pub const REFRESH: Millis = 5 * SECOND;

#[cfg(test)]
mod tests {
    use super::*;

    fn today(totals: &[(&str, Millis)]) -> Today {
        Today {
            day: Day::parse("2026-10-10").unwrap(),
            now: 1_791_640_000_000,
            totals: totals
                .iter()
                .map(|(app, millis)| AppTotal {
                    app: (*app).to_string(),
                    millis: *millis,
                })
                .collect(),
        }
    }

    #[test]
    fn the_status_has_the_documented_fields_and_nothing_else() {
        let mut names = Names::none();
        names.add_entry(Some("kitty"), "[Desktop Entry]\nName=Kitty\n");
        let status = Status::new(
            true,
            true,
            Some("kitty"),
            &today(&[("kitty", 7_200_999), ("firefox", 3_000_000)]),
            &names,
        );
        let json: serde_json::Value = serde_json::from_str(&status.to_json()).unwrap();
        let mut keys: Vec<_> = json.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "app",
                "date",
                "present",
                "running",
                "schema",
                "today_seconds",
                "top_apps",
                "updated"
            ]
        );
        assert_eq!(json["schema"], 1);
        assert_eq!(json["running"], true);
        assert_eq!(json["present"], true);
        assert_eq!(json["app"], "kitty");
        assert_eq!(json["today_seconds"], 10_200);
        assert_eq!(json["date"], "2026-10-10");
        assert_eq!(json["updated"], 1_791_640_000);
        assert_eq!(
            json["top_apps"][0],
            serde_json::json!({"app": "kitty", "name": "Kitty", "seconds": 7_200})
        );
        // An app with no desktop entry is named as itself.
        assert_eq!(json["top_apps"][1]["name"], "firefox");
    }

    #[test]
    fn only_the_top_five_apps_are_listed_but_all_are_counted() {
        let totals: Vec<(String, Millis)> = (0..8).map(|n| (format!("app{n}"), 60_000)).collect();
        let refs: Vec<(&str, Millis)> = totals.iter().map(|(a, m)| (a.as_str(), *m)).collect();
        let status = Status::new(true, false, None, &today(&refs), &Names::none());
        assert_eq!(status.top_apps.len(), TOP_APPS);
        assert_eq!(status.today_seconds, 480);
        assert_eq!(status.app, None);
        assert!(!status.present);
    }

    #[test]
    fn a_stopped_daemon_is_not_running_and_nobody_is_present_to_it() {
        let status = Status::stopped(&today(&[("kitty", 61_000)]), &Names::none());
        assert!(!status.running);
        assert!(!status.present);
        assert_eq!(status.app, None);
        assert_eq!(status.today_seconds, 61);
    }

    #[test]
    fn a_status_is_written_whole_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run").join("status.json");
        assert!(read(&path).unwrap().is_none());
        let status = Status::new(
            true,
            true,
            Some("kitty"),
            &today(&[("kitty", 5_000)]),
            &Names::none(),
        );
        write(&path, &status).unwrap();
        assert_eq!(read(&path).unwrap(), Some(status.clone()));
        let leftovers: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(leftovers, vec![std::ffi::OsString::from("status.json")]);
        // A second write replaces the first.
        write(&path, &Status::stopped(&today(&[]), &Names::none())).unwrap();
        assert!(!read(&path).unwrap().unwrap().running);
    }

    #[test]
    fn a_file_that_is_not_a_status_is_an_error_naming_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("status.json");
        std::fs::write(&path, "{\"nope\": 1}").unwrap();
        let error = read(&path).unwrap_err();
        assert!(
            error.to_string().contains("status.json is not a status"),
            "{error}"
        );
    }

    #[test]
    fn a_status_is_stale_when_it_has_not_been_rewritten_for_a_while() {
        let status = Status::stopped(&today(&[]), &Names::none());
        let written = 1_791_640_000_000;
        assert!(!status.is_stale(written + 10 * SECOND));
        assert!(status.is_stale(written + 60 * SECOND));
    }
}
