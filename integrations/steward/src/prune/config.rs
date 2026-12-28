//! The `[prune]` section of the settings: which sources run, the base
//! thresholds the learning starts from, where to look for caches and
//! duplicates, and the optional agent runner.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// The longest staleness any threshold may ask for: ten years.
pub const MAX_DAYS: u64 = 3_650;
/// The most scanners that run at once.
pub const MAX_WORKERS: usize = 16;

/// What `steward prune` looks for, and how.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct PruneConfig {
    /// Sources turned on or off by name: `{ "disk.duplicates" = false }`.
    /// A source not named is on.
    pub sources: BTreeMap<String, bool>,
    /// The base thresholds, before what the person's decisions teach.
    pub thresholds: Thresholds,
    /// Folders `caches.project` looks for projects in; empty means its own
    /// defaults.
    pub project_roots: Vec<PathBuf>,
    /// Folders `disk.duplicates` and `disk.backups` look in; empty means the
    /// home folder.
    pub duplicate_roots: Vec<PathBuf>,
    /// The smallest file `disk.duplicates` compares, in MiB.
    pub duplicate_min_mb: u64,
    /// How many scanners run at once.
    pub workers: usize,
    /// How long one scanner is expected to take, in seconds. One that takes
    /// longer still finishes, and its result says it ran over.
    pub budget_seconds: u64,
    /// The optional agent that ranks and annotates proposals.
    pub agent: AgentConfig,
}

impl Default for PruneConfig {
    fn default() -> Self {
        Self {
            sources: BTreeMap::new(),
            thresholds: Thresholds::default(),
            project_roots: Vec::new(),
            duplicate_roots: Vec::new(),
            duplicate_min_mb: 1,
            workers: 4,
            budget_seconds: 120,
            agent: AgentConfig::default(),
        }
    }
}

/// The base thresholds of the usage suggesters, in days and MiB.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Thresholds {
    /// An app not in front for this many days, whose program was not run
    /// for as long, is offered.
    pub apps_days: u64,
    /// A game not played for this many days is offered.
    pub games_days: u64,
    /// A package whose programs were not run for this many days is offered.
    pub packages_days: u64,
    /// ... if it was installed at least this many days ago.
    pub packages_installed_days: u64,
    /// A screenshot older than this, never opened, is offered.
    pub screenshots_days: u64,
    /// A download older than this, never opened, is offered.
    pub downloads_days: u64,
    /// A large file not read for this many days is offered.
    pub files_days: u64,
    /// What a large file is, in MiB.
    pub files_min_mb: u64,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            apps_days: 60,
            games_days: 90,
            packages_days: 90,
            packages_installed_days: 30,
            screenshots_days: 30,
            downloads_days: 30,
            files_days: 180,
            files_min_mb: 256,
        }
    }
}

/// The agent runner, off unless the person turns it on.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentConfig {
    /// Whether `steward prune agent` runs anything.
    pub enabled: bool,
    /// The program and its arguments; the prompt goes to its standard input.
    pub command: Vec<String>,
    /// How long it may take, in seconds.
    pub timeout_seconds: u64,
    /// The most it may print, in KiB.
    pub max_output_kb: u64,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            command: vec!["claude".to_owned(), "-p".to_owned()],
            timeout_seconds: 300,
            max_output_kb: 256,
        }
    }
}

impl PruneConfig {
    /// Whether the source `name` is on.
    #[must_use]
    pub fn enabled(&self, name: &str) -> bool {
        self.sources.get(name).copied().unwrap_or(true)
    }

    /// Every number in range, or what is not.
    ///
    /// # Errors
    ///
    /// The first setting out of range, in words.
    pub fn check(&self) -> Result<(), String> {
        let days = [
            ("apps_days", self.thresholds.apps_days),
            ("games_days", self.thresholds.games_days),
            ("packages_days", self.thresholds.packages_days),
            (
                "packages_installed_days",
                self.thresholds.packages_installed_days,
            ),
            ("screenshots_days", self.thresholds.screenshots_days),
            ("downloads_days", self.thresholds.downloads_days),
            ("files_days", self.thresholds.files_days),
        ];
        for (name, value) in days {
            if !(1..=MAX_DAYS).contains(&value) {
                return Err(format!("{name} must be from 1 to {MAX_DAYS}, not {value}"));
            }
        }
        let ranges = [
            ("files_min_mb", self.thresholds.files_min_mb, 1, 1_048_576),
            ("duplicate_min_mb", self.duplicate_min_mb, 1, 1_048_576),
            ("budget_seconds", self.budget_seconds, 5, 3_600),
            (
                "agent.timeout_seconds",
                self.agent.timeout_seconds,
                10,
                3_600,
            ),
            ("agent.max_output_kb", self.agent.max_output_kb, 1, 4_096),
        ];
        for (name, value, low, high) in ranges {
            if !(low..=high).contains(&value) {
                return Err(format!("{name} must be from {low} to {high}, not {value}"));
            }
        }
        if !(1..=MAX_WORKERS).contains(&self.workers) {
            return Err(format!("workers must be from 1 to {MAX_WORKERS}"));
        }
        if self.agent.command.first().is_none_or(String::is_empty) {
            return Err("agent.command must name a program".to_owned());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_are_in_range_and_every_source_is_on() {
        let config = PruneConfig::default();
        config.check().unwrap();
        assert!(config.enabled("usage.apps"));
        assert!(!config.agent.enabled);
    }

    #[test]
    fn a_section_is_read_and_checked() {
        let config: PruneConfig = toml::from_str(
            "sources = { \"disk.duplicates\" = false }\n[thresholds]\nscreenshots_days = 45\n",
        )
        .unwrap();
        assert!(!config.enabled("disk.duplicates"));
        assert_eq!(config.thresholds.screenshots_days, 45);
        let wild: PruneConfig = toml::from_str("[thresholds]\nfiles_days = 0\n").unwrap();
        assert!(wild.check().unwrap_err().contains("files_days"));
        let empty: PruneConfig = toml::from_str("[agent]\ncommand = []\n").unwrap();
        assert!(empty.check().is_err());
    }
}
