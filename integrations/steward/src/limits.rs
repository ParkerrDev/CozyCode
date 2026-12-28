//! Optional daily limits per app.
//!
//! A limit is a number of minutes an app may have in a day. When the day's
//! time in the app reaches it, the daemon sends one desktop notification and
//! does nothing else: nothing is closed, blocked or hidden. The limits are
//! in a small TOML file that `steward limit` writes and the daemon reads
//! again whenever it changes.
//!
//! ```toml
//! [limits]
//! brave-browser = 60
//! ```

use crate::store::AppTotal;
use crate::time::{MINUTE, Millis};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};

/// A limits file is a few lines; this is far more than any is.
const MAX_FILE_BYTES: u64 = 256 * 1024;
/// The most apps that can have a limit.
pub const MAX_LIMITS: usize = 500;
/// The longest limit, a whole day.
pub const MAX_MINUTES: u32 = 24 * 60;

/// Why the limits could not be read, changed or written.
#[derive(Debug, thiserror::Error)]
pub enum LimitsError {
    #[error("cannot read {}: {why}", .path.display())]
    Read { path: PathBuf, why: io::Error },
    #[error("{} is not valid: {why}", .path.display())]
    Parse {
        path: PathBuf,
        why: Box<toml::de::Error>,
    },
    #[error("cannot write {}: {why}", .path.display())]
    Write { path: PathBuf, why: io::Error },
    #[error("a limit is from 1 to {MAX_MINUTES} minutes, not {0}")]
    Minutes(u32),
    #[error("an app needs a name")]
    NoApp,
    #[error("there are already {MAX_LIMITS} limits")]
    TooMany,
}

/// An app that has used up its day.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exceeded {
    /// The app as it is recorded.
    pub app: String,
    /// The limit's own key: the app's name in lower case.
    pub key: String,
    /// Time in the app today.
    pub used: Millis,
    /// The limit, in minutes.
    pub minutes: u32,
}

/// The limits: minutes a day, by app. App names are compared without regard
/// to case, and kept in lower case.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    limits: BTreeMap<String, u32>,
}

impl Limits {
    /// The limits in the file at `path`, or none if there is no file.
    ///
    /// # Errors
    ///
    /// When the file exists but cannot be read or is not valid.
    pub fn load(path: &Path) -> Result<Self, LimitsError> {
        let mut text = String::new();
        match std::fs::File::open(path) {
            Ok(file) => {
                file.take(MAX_FILE_BYTES)
                    .read_to_string(&mut text)
                    .map_err(|why| LimitsError::Read {
                        path: path.to_path_buf(),
                        why,
                    })?;
            }
            Err(why) if why.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(why) => {
                return Err(LimitsError::Read {
                    path: path.to_path_buf(),
                    why,
                });
            }
        }
        toml::from_str(&text).map_err(|why| LimitsError::Parse {
            path: path.to_path_buf(),
            why: Box::new(why),
        })
    }

    /// Write the limits to `path`, by rename.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn save(&self, path: &Path) -> Result<(), LimitsError> {
        let fail = |why: io::Error| LimitsError::Write {
            path: path.to_path_buf(),
            why,
        };
        let body = toml::to_string_pretty(self)
            .map_err(|why| fail(io::Error::new(io::ErrorKind::InvalidData, why)))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(fail)?;
        }
        let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut file = std::fs::File::create(&temporary).map_err(fail)?;
        let written = write!(
            file,
            "# Daily limits, written by `steward limit`. Minutes a day, by app.\n{body}"
        );
        drop(file);
        written
            .and_then(|()| std::fs::rename(&temporary, path))
            .inspect_err(|_| {
                std::fs::remove_file(&temporary).ok();
            })
            .map_err(fail)
    }

    /// Give `app` a limit of `minutes` a day.
    ///
    /// # Errors
    ///
    /// When the name is empty, the minutes are out of range, or there are
    /// too many limits already.
    pub fn set(&mut self, app: &str, minutes: u32) -> Result<(), LimitsError> {
        let key = app.trim().to_lowercase();
        if key.is_empty() {
            return Err(LimitsError::NoApp);
        }
        if !(1..=MAX_MINUTES).contains(&minutes) {
            return Err(LimitsError::Minutes(minutes));
        }
        if !self.limits.contains_key(&key) && self.limits.len() >= MAX_LIMITS {
            return Err(LimitsError::TooMany);
        }
        self.limits.insert(key, minutes);
        Ok(())
    }

    /// Take away the limit for `app`. Returns whether there was one.
    pub fn remove(&mut self, app: &str) -> bool {
        self.limits.remove(&app.trim().to_lowercase()).is_some()
    }

    /// The limit for `app`, in minutes.
    #[must_use]
    pub fn get(&self, app: &str) -> Option<u32> {
        self.limits.get(&app.trim().to_lowercase()).copied()
    }

    /// Every limit, by app name, in order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, u32)> {
        self.limits
            .iter()
            .map(|(app, minutes)| (app.as_str(), *minutes))
    }

    /// Whether there are no limits.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.limits.is_empty()
    }

    /// The apps in `totals` (today's time) that have reached their limit.
    #[must_use]
    pub fn exceeded(&self, totals: &[AppTotal]) -> Vec<Exceeded> {
        let mut found = Vec::new();
        for (key, minutes) in self.iter() {
            let matching = totals.iter().filter(|t| t.app.to_lowercase() == key);
            let used = matching
                .clone()
                .fold(0, |sum: Millis, t| sum.saturating_add(t.millis));
            let allowed = Millis::from(minutes).saturating_mul(MINUTE);
            if used >= allowed {
                // Named as the compositor names it, most time first.
                let app = matching
                    .max_by_key(|t| t.millis)
                    .map_or_else(|| key.to_string(), |t| t.app.clone());
                found.push(Exceeded {
                    app,
                    key: key.to_string(),
                    used,
                    minutes,
                });
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn total(app: &str, minutes: i64) -> AppTotal {
        AppTotal {
            app: app.into(),
            millis: minutes.saturating_mul(MINUTE),
        }
    }

    #[test]
    fn limits_are_set_read_and_removed_without_regard_to_case() {
        let mut limits = Limits::default();
        assert!(limits.is_empty());
        limits.set("Brave-Browser", 60).unwrap();
        limits.set(" kitty ", 30).unwrap();
        assert_eq!(limits.get("brave-browser"), Some(60));
        assert_eq!(limits.get("KITTY"), Some(30));
        assert_eq!(limits.get("firefox"), None);
        let all: Vec<_> = limits.iter().collect();
        assert_eq!(all, vec![("brave-browser", 60), ("kitty", 30)]);
        assert!(limits.remove("Kitty"));
        assert!(!limits.remove("kitty"));
        // Setting again replaces.
        limits.set("brave-browser", 90).unwrap();
        assert_eq!(limits.get("brave-browser"), Some(90));
    }

    #[test]
    fn a_limit_must_make_sense() {
        let mut limits = Limits::default();
        assert!(matches!(limits.set("x", 0), Err(LimitsError::Minutes(0))));
        assert!(matches!(
            limits.set("x", 1441),
            Err(LimitsError::Minutes(1441))
        ));
        assert!(matches!(limits.set("  ", 5), Err(LimitsError::NoApp)));
        limits.set("x", 1440).unwrap();
        for n in 0..MAX_LIMITS {
            let _ = limits.set(&format!("app{n}"), 5);
        }
        assert!(matches!(
            limits.set("one-too-many", 5),
            Err(LimitsError::TooMany)
        ));
        // An app that already has one can still change it.
        limits.set("x", 5).unwrap();
    }

    #[test]
    fn limits_are_written_and_read_back_including_names_with_dots() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config").join("limits.toml");
        assert!(Limits::load(&path).unwrap().is_empty());
        let mut limits = Limits::default();
        limits.set("org.gnome.Nautilus", 15).unwrap();
        limits.set("firefox", 120).unwrap();
        limits.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# Daily limits"), "{text}");
        assert!(text.contains("\"org.gnome.nautilus\" = 15"), "{text}");
        assert_eq!(Limits::load(&path).unwrap(), limits);
        let leftovers = std::fs::read_dir(path.parent().unwrap()).unwrap().count();
        assert_eq!(leftovers, 1);
    }

    #[test]
    fn a_file_that_is_not_limits_says_which_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("limits.toml");
        std::fs::write(&path, "[limits]\nfirefox = \"an hour\"\n").unwrap();
        let error = Limits::load(&path).unwrap_err();
        assert!(
            error.to_string().contains("limits.toml is not valid"),
            "{error}"
        );
    }

    #[test]
    fn a_limit_is_reached_at_exactly_its_minutes_and_not_before() {
        let mut limits = Limits::default();
        limits.set("firefox", 60).unwrap();
        limits.set("kitty", 600).unwrap();
        assert_eq!(
            limits.exceeded(&[total("Firefox", 59), total("kitty", 100)]),
            vec![]
        );
        let hit = limits.exceeded(&[total("Firefox", 60), total("kitty", 100)]);
        assert_eq!(
            hit,
            vec![Exceeded {
                app: "Firefox".into(),
                key: "firefox".into(),
                used: 60 * MINUTE,
                minutes: 60
            }]
        );
    }

    #[test]
    fn classes_that_differ_only_in_case_add_up_to_one_apps_time() {
        let mut limits = Limits::default();
        limits.set("brave-browser", 60).unwrap();
        let hit = limits.exceeded(&[total("Brave-browser", 20), total("brave-browser", 45)]);
        assert_eq!(hit.len(), 1);
        assert_eq!(hit[0].used, 65 * MINUTE);
        // Named as recorded, the one with the most time.
        assert_eq!(hit[0].app, "brave-browser");
    }
}
