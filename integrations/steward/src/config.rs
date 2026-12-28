//! The settings: a small TOML file the person may write, and need not.
//!
//! ```toml
//! # ~/.config/steward/config.toml
//! idle_timeout_seconds = 120
//! store_titles = false
//! ignore = ["org.omarchy.screensaver"]
//!
//! [prune]
//! sources = { "disk.duplicates" = false }
//!
//! [prune.thresholds]
//! screenshots_days = 45
//!
//! [prune.agent]
//! enabled = false
//! command = ["claude", "-p"]
//! ```

pub use crate::prune::config::{AgentConfig, PruneConfig, Thresholds};
use crate::time::{Millis, SECOND};
use crate::tracker::Rules;
use serde::Deserialize;
use std::io::Read as _;
use std::path::{Path, PathBuf};

/// A settings file is a few lines; this is far more than any is.
const MAX_FILE_BYTES: u64 = 64 * 1024;
/// The shortest idle timeout allowed. Shorter would count every pause to
/// think as being away.
const MIN_IDLE_SECONDS: u64 = 10;
/// The longest idle timeout allowed: an hour.
const MAX_IDLE_SECONDS: u64 = 3_600;

/// Why the settings could not be used.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read {}: {why}", .path.display())]
    Read { path: PathBuf, why: std::io::Error },
    #[error("{} is not valid: {why}", .path.display())]
    Parse {
        path: PathBuf,
        why: Box<toml::de::Error>,
    },
    #[error(
        "{} is not valid: idle_timeout_seconds must be from {MIN_IDLE_SECONDS} to {MAX_IDLE_SECONDS}, not {value}",
        .path.display()
    )]
    IdleTimeout { path: PathBuf, value: u64 },
    #[error("{} is not valid: [prune] {why}", .path.display())]
    Prune { path: PathBuf, why: String },
}

/// The settings, with a default for each one.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Seconds without input before the person counts as away.
    pub idle_timeout_seconds: u64,
    /// Whether window titles are kept with each span. They are not unless
    /// this is on, because titles hold private things.
    pub store_titles: bool,
    /// Window classes that never count as attention.
    pub ignore: Vec<String>,
    /// What `steward prune` looks for, and how.
    pub prune: PruneConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            idle_timeout_seconds: 120,
            store_titles: false,
            // Omarchy's screensaver is a full-screen window of its own; it
            // starts after the person is already away, but it is not an app.
            ignore: vec!["org.omarchy.screensaver".to_string()],
            prune: PruneConfig::default(),
        }
    }
}

impl Config {
    /// The settings in the file at `path`, or the defaults if there is none.
    ///
    /// # Errors
    ///
    /// When the file exists but cannot be read, is not valid TOML, has a
    /// setting this does not know, or has one out of range.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let mut text = String::new();
        match std::fs::File::open(path) {
            Ok(file) => {
                file.take(MAX_FILE_BYTES)
                    .read_to_string(&mut text)
                    .map_err(|why| ConfigError::Read {
                        path: path.to_path_buf(),
                        why,
                    })?;
            }
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(why) => {
                return Err(ConfigError::Read {
                    path: path.to_path_buf(),
                    why,
                });
            }
        }
        Self::parse(&text, path)
    }

    /// The settings in `text`, which came from `path` (named in errors).
    ///
    /// # Errors
    ///
    /// As [`Config::load`], except for reading.
    pub fn parse(text: &str, path: &Path) -> Result<Self, ConfigError> {
        let config: Self = toml::from_str(text).map_err(|why| ConfigError::Parse {
            path: path.to_path_buf(),
            why: Box::new(why),
        })?;
        if !(MIN_IDLE_SECONDS..=MAX_IDLE_SECONDS).contains(&config.idle_timeout_seconds) {
            return Err(ConfigError::IdleTimeout {
                path: path.to_path_buf(),
                value: config.idle_timeout_seconds,
            });
        }
        config.prune.check().map_err(|why| ConfigError::Prune {
            path: path.to_path_buf(),
            why,
        })?;
        Ok(config)
    }

    /// The idle timeout, in milliseconds.
    #[must_use]
    pub fn idle_timeout(&self) -> Millis {
        Millis::try_from(self.idle_timeout_seconds)
            .unwrap_or(Millis::MAX / SECOND)
            .saturating_mul(SECOND)
    }

    /// The rules for cutting time into spans that these settings ask for.
    #[must_use]
    pub fn rules(&self) -> Rules {
        Rules {
            idle_timeout: self.idle_timeout(),
            track_titles: self.store_titles,
            ignored: self.ignore.clone(),
            ..Rules::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Config, ConfigError> {
        Config::parse(text, Path::new("config.toml"))
    }

    #[test]
    fn an_empty_file_and_a_missing_one_are_the_defaults() {
        assert_eq!(parse("").unwrap(), Config::default());
        let dir = tempfile::tempdir().unwrap();
        let missing = Config::load(&dir.path().join("config.toml")).unwrap();
        assert_eq!(missing, Config::default());
        assert!(!missing.store_titles);
        assert_eq!(missing.idle_timeout(), 120_000);
    }

    #[test]
    fn settings_are_read_and_turn_into_rules() {
        let config =
            parse("idle_timeout_seconds = 300\nstore_titles = true\nignore = [\"x\"]\n").unwrap();
        let rules = config.rules();
        assert_eq!(rules.idle_timeout, 300_000);
        assert!(rules.track_titles);
        assert_eq!(rules.ignored, vec!["x".to_string()]);
    }

    #[test]
    fn a_setting_this_does_not_know_is_an_error_so_a_typo_is_not_silent() {
        let error = parse("idle_timeout = 5\n").unwrap_err();
        assert!(
            error.to_string().contains("config.toml is not valid"),
            "{error}"
        );
        assert!(error.to_string().contains("idle_timeout"), "{error}");
    }

    #[test]
    fn an_idle_timeout_out_of_range_is_an_error() {
        for text in [
            "idle_timeout_seconds = 1\n",
            "idle_timeout_seconds = 100000\n",
        ] {
            let error = parse(text).unwrap_err();
            assert!(matches!(error, ConfigError::IdleTimeout { .. }), "{error}");
            assert!(error.to_string().contains("from 10 to 3600"), "{error}");
        }
    }

    #[test]
    fn a_file_that_is_not_toml_says_which_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "this is not = = toml").unwrap();
        let error = Config::load(&path).unwrap_err();
        assert!(error.to_string().contains("config.toml"), "{error}");
    }
}
