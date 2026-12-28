//! How sure a leftover is, from the signals behind it. pacrid's scoring.

use reclaim::Confidence;
use std::path::Path;

/// Anything bigger than this is always a guess the person should look at.
pub const LARGE_BYTES: u64 = 1_000_000_000;

/// One reason a path is thought to be a package's leftover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Signal {
    /// The xdg-unused-data database lists it for the package's program.
    InXdgDatabase,
    /// None of the package's programs is on `$PATH` any more.
    ExecutableGone,
    /// Its name is one of the package name's spellings.
    ExactNameMatch,
}

impl Signal {
    /// The signal in words.
    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::InXdgDatabase => "in the xdg-unused-data database",
            Self::ExecutableGone => "its program is gone",
            Self::ExactNameMatch => "named exactly after the package",
        }
    }
}

/// The confidence for `signals` on `path` of `bytes` under `context`'s home.
///
/// Two rules hold whatever the signals: over [`LARGE_BYTES`] is always Low,
/// and a state path (`/var/lib`, `/opt`, `/srv`) is always Low. Otherwise it
/// is High when the database lists it and the program is gone, or when the
/// name matches exactly, the program is gone and it is in one of the XDG
/// folders; Medium on the database or an exact name alone; Low else.
#[must_use]
pub fn score(signals: &[Signal], path: &Path, bytes: u64, home: &Path) -> Confidence {
    if bytes > LARGE_BYTES || is_state_path(path) {
        return Confidence::Low;
    }
    let has = |signal| signals.contains(&signal);
    let gone = has(Signal::ExecutableGone);
    let xdg_folder = [".config", ".cache", ".local/share", ".local/state"]
        .iter()
        .any(|folder| path.starts_with(home.join(folder)));
    if (has(Signal::InXdgDatabase) && gone) || (has(Signal::ExactNameMatch) && gone && xdg_folder) {
        Confidence::High
    } else if has(Signal::InXdgDatabase) || has(Signal::ExactNameMatch) {
        Confidence::Medium
    } else {
        Confidence::Low
    }
}

/// Whether `path` is a system state folder: live data of something running.
#[must_use]
pub fn is_state_path(path: &Path) -> bool {
    ["/var/lib", "/opt", "/srv"]
        .iter()
        .any(|root| path.starts_with(root))
}

#[cfg(test)]
mod tests {
    use super::*;
    use Signal::{ExactNameMatch, ExecutableGone, InXdgDatabase};

    const HOME: &str = "/home/u";

    fn at(signals: &[Signal], path: &str, bytes: u64) -> Confidence {
        score(signals, Path::new(path), bytes, Path::new(HOME))
    }

    #[test]
    fn pacrids_table_holds() {
        assert_eq!(
            at(&[InXdgDatabase, ExecutableGone], "/home/u/.steam", 1),
            Confidence::High
        );
        assert_eq!(
            at(&[ExactNameMatch, ExecutableGone], "/home/u/.config/x", 1),
            Confidence::High
        );
        assert_eq!(
            at(&[ExactNameMatch, ExecutableGone], "/home/u/.x", 1),
            Confidence::Medium
        );
        assert_eq!(
            at(&[ExactNameMatch], "/home/u/.config/x", 1),
            Confidence::Medium
        );
        assert_eq!(at(&[InXdgDatabase], "/home/u/.x", 1), Confidence::Medium);
        assert_eq!(
            at(&[ExecutableGone], "/home/u/.config/x", 1),
            Confidence::Low
        );
    }

    #[test]
    fn large_and_state_paths_are_always_low() {
        let every = [InXdgDatabase, ExecutableGone, ExactNameMatch];
        for path in [
            "/home/u/.config/x",
            "/home/u/.steam",
            "/var/lib/x",
            "/opt/x",
            "/srv/x",
        ] {
            assert_eq!(
                at(&every, path, LARGE_BYTES.saturating_add(1)),
                Confidence::Low
            );
        }
        for path in ["/var/lib/x", "/opt/x", "/srv/x"] {
            assert_eq!(at(&every, path, 1), Confidence::Low);
        }
        assert_eq!(
            at(&every, "/home/u/.config/x", LARGE_BYTES),
            Confidence::High
        );
    }
}
