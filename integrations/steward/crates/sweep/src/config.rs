//! The settings sweep reads, with Omarchy Cleaner's defaults. Steward keeps
//! them in its own config file and hands them over.

use serde::{Deserialize, Serialize};

/// The largest number a root verb takes: six digits, as Cleaner's helper.
pub const MAX_NUMBER: u32 = 999_999;

/// What sweep is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SweepConfig {
    /// Versions of each package the package cache keeps.
    pub pacman_keep: u32,
    /// Megabytes of journal kept.
    pub journal_max_mb: u32,
    /// Megabytes a file must be over to count as a large file.
    pub large_file_min_mb: u64,
}

impl Default for SweepConfig {
    fn default() -> Self {
        Self {
            pacman_keep: 2,
            journal_max_mb: 200,
            large_file_min_mb: 1024,
        }
    }
}

impl SweepConfig {
    /// The same settings with every number brought into range: a root verb's
    /// number has at most six digits, and a large file is at least 1 MB.
    #[must_use]
    pub fn clamped(self) -> Self {
        Self {
            pacman_keep: self.pacman_keep.min(MAX_NUMBER),
            journal_max_mb: self.journal_max_mb.min(MAX_NUMBER),
            large_file_min_mb: self.large_file_min_mb.clamp(1, u64::from(MAX_NUMBER)),
        }
    }

    /// The large-file threshold in bytes.
    #[must_use]
    pub fn large_file_min_bytes(&self) -> u64 {
        self.clamped().large_file_min_mb.saturating_mul(1024 * 1024)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_keys_take_cleaners_defaults_and_numbers_are_clamped() {
        let config: SweepConfig = serde_json::from_str(r#"{"journal_max_mb": 50}"#).unwrap();
        assert_eq!(config.pacman_keep, 2);
        assert_eq!(config.journal_max_mb, 50);
        assert_eq!(config.large_file_min_mb, 1024);
        let wild = SweepConfig {
            pacman_keep: u32::MAX,
            journal_max_mb: 7,
            large_file_min_mb: 0,
        }
        .clamped();
        assert_eq!(wild.pacman_keep, MAX_NUMBER);
        assert_eq!(wild.large_file_min_mb, 1);
        assert_eq!(SweepConfig::default().large_file_min_bytes(), 1 << 30);
    }
}
