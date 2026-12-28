//! Which packages were removed, and when, from pacman's own log.
//!
//! `/var/log/pacman.log` is readable by everyone and records what every tool
//! that goes through libalpm did: pacman, paru, yay and the rest. Each change
//! is one line such as `[2026-11-20T13:36:43-0800] [ALPM] removed deno (2.9.8-1)`.
//! The last event for a package decides: a package installed again after it
//! was removed is not a removal.

use crate::Error;
use std::collections::BTreeMap;
use std::io::{BufRead, Read, Seek, SeekFrom};
use std::path::Path;

/// The most of the log that is read: its last 64 MiB.
pub const MAX_LOG_BYTES: u64 = 64 * 1024 * 1024;
/// The most lines that are looked at.
pub const MAX_LOG_LINES: usize = 2_000_000;

/// What happened to a package last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// Installed, upgraded, downgraded or reinstalled.
    Present,
    /// Removed.
    Removed,
}

/// A package's last event in the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Last {
    /// What it was.
    pub event: Event,
    /// When, in seconds since the epoch, if the line's time could be read.
    pub at: Option<i64>,
}

/// The last event of every package the log mentions, by name.
///
/// # Errors
/// When the log cannot be opened or read.
pub fn read(path: &Path) -> Result<BTreeMap<String, Last>, Error> {
    let io = |source| Error::Io {
        path: path.to_path_buf(),
        source,
    };
    let mut file = std::fs::File::open(path).map_err(io)?;
    let length = file.metadata().map_err(io)?.len();
    let start = length.saturating_sub(MAX_LOG_BYTES);
    file.seek(SeekFrom::Start(start)).map_err(io)?;
    let reader = std::io::BufReader::new(file.take(MAX_LOG_BYTES));
    let mut last = BTreeMap::new();
    for line in reader.split(b'\n').take(MAX_LOG_LINES) {
        let line = line.map_err(io)?;
        if let Some((name, event)) = parse_line(&String::from_utf8_lossy(&line)) {
            last.insert(name.to_owned(), event);
        }
    }
    Ok(last)
}

/// The packages whose last event is a removal, with when.
#[must_use]
pub fn removals(last: &BTreeMap<String, Last>) -> BTreeMap<String, Option<i64>> {
    last.iter()
        .filter(|(_, last)| last.event == Event::Removed)
        .map(|(name, last)| (name.clone(), last.at))
        .collect()
}

/// The package and event on one line of the log, if it records one.
#[must_use]
pub fn parse_line(line: &str) -> Option<(&str, Last)> {
    let rest = line.strip_prefix('[')?;
    let (stamp, rest) = rest.split_once("] ")?;
    let rest = rest.strip_prefix("[ALPM] ")?;
    let (verb, rest) = rest.split_once(' ')?;
    let event = match verb {
        "removed" => Event::Removed,
        "installed" | "upgraded" | "downgraded" | "reinstalled" => Event::Present,
        _ => return None,
    };
    let (name, version) = rest.split_once(' ')?;
    if name.is_empty() || !version.starts_with('(') || !crate::installed::plain_name(name) {
        return None;
    }
    Some((
        name,
        Last {
            event,
            at: parse_stamp(stamp),
        },
    ))
}

/// The time on a log line: `2026-11-20T13:36:43-0800` in logs from 2019 on.
/// Older lines (`2018-05-01 10:00`) carry no offset and read as no time.
fn parse_stamp(stamp: &str) -> Option<i64> {
    jiff::Timestamp::strptime("%Y-%m-%dT%H:%M:%S%z", stamp)
        .ok()
        .map(jiff::Timestamp::as_second)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_says_which_package_and_what_happened() {
        let (name, last) =
            parse_line("[2026-11-20T13:36:43-0800] [ALPM] removed deno (2.9.8-1)").unwrap();
        assert_eq!(name, "deno");
        assert_eq!(last.event, Event::Removed);
        assert_eq!(last.at, Some(1_795_210_603));
        let (_, last) =
            parse_line("[2026-11-20T13:36:43-0800] [ALPM] upgraded foo (1-1 -> 2-1)").unwrap();
        assert_eq!(last.event, Event::Present);
        assert!(parse_line("[2026-11-20T13:36:43-0800] [PACMAN] removed x (1)").is_none());
        assert!(parse_line("[2026-11-20T13:36:43-0800] [ALPM] transaction started").is_none());
        assert!(
            parse_line("[2018-05-01 10:00] [ALPM] removed old (1-1)")
                .unwrap()
                .1
                .at
                .is_none()
        );
    }

    #[test]
    fn the_last_event_decides() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pacman.log");
        std::fs::write(
            &path,
            "[2026-01-01T00:00:00+0000] [ALPM] removed a (1-1)\n\
             [2026-01-02T00:00:00+0000] [ALPM] installed a (1-1)\n\
             [2026-01-01T00:00:00+0000] [ALPM] installed b (1-1)\n\
             [2026-01-03T00:00:00+0000] [ALPM] removed b (1-1)\n\
             not a line\n",
        )
        .unwrap();
        let gone = removals(&read(&path).unwrap());
        assert_eq!(gone.len(), 1);
        assert_eq!(gone.get("b"), Some(&Some(1_767_398_400)));
    }
}
