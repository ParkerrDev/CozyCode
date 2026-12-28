//! `usage.downloads`: what sits in the downloads folder unopened.
//!
//! Each entry at the top of `XDG_DOWNLOAD_DIR` (`~/Downloads`) that arrived
//! before the bar and was not read since is offered, grouped by what it is:
//! installers, archives, images, documents, videos and the rest. A folder
//! counts as opened when anything in it was read after the folder's newest
//! change. Everything goes to the Trash.

use super::machine::Machine;
use super::{Bar, Found, Times, human, trash_item};
use reclaim::{Candidate, Confidence, Context, Evidence, Findings, Kind, Risk, Scanner};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

/// The scanner's name.
pub const NAME: &str = "usage.downloads";
/// The most entries looked at in the folder.
const MAX_ENTRIES: usize = 20_000;

/// The `usage.downloads` suggester.
#[derive(Debug, Clone)]
pub struct Downloads {
    pub machine: Arc<Machine>,
    pub bar: Bar,
}

/// One entry of the folder with the times that judge it: for a folder, its
/// newest change and newest access inside, and its size in all.
fn entry_times(path: &Path) -> Option<Times> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.is_file() {
        return Some(Times::of(&meta));
    }
    if !meta.is_dir() {
        return None;
    }
    let measure = reclaim::size::measure(path).ok()?;
    if measure.truncated || measure.unreadable {
        return None;
    }
    Some(Times {
        accessed: measure.newest_access,
        modified: measure.newest_change,
        arrived: measure.newest_change,
        bytes: measure.bytes,
    })
}

fn gather(dir: &Path, context: &Context) -> Vec<Found> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    read.flatten()
        .take(MAX_ENTRIES)
        .map(|entry| entry.path())
        .filter(|path| {
            !path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with('.'))
        })
        .filter(|path| context.guard.allows_name(path).is_ok())
        .filter_map(|path| {
            let times = entry_times(&path)?;
            Some(Found { path, times })
        })
        .collect()
}

impl Downloads {
    fn candidate(&self, group: &str, entries: &[Found], now: i64) -> Candidate {
        let items: Vec<_> = entries.iter().map(trash_item).collect();
        let bytes = super::total(&items);
        let newest = entries.iter().map(|f| f.times.arrived).max().unwrap_or(now);
        let oldest = entries.iter().map(|f| f.times.arrived).min().unwrap_or(now);
        let evidence = vec![
            Evidence::at(
                format!(
                    "{} {group} in Downloads, none opened since it arrived (access time within a minute of arriving)",
                    entries.len()
                ),
                newest,
            ),
            Evidence::at(
                format!(
                    "They arrived {} to {} days ago",
                    Times::days_since(newest, now),
                    Times::days_since(oldest, now)
                ),
                oldest,
            ),
            Evidence::fact(format!("{} in all, to the Trash", human(bytes))),
            self.bar.evidence("downloads"),
        ];
        let (risk, confidence) = match group {
            "installers" | "archives" => (Risk::Low, Confidence::High),
            "other" => (Risk::Medium, Confidence::Low),
            _ => (Risk::Medium, Confidence::Medium),
        };
        Candidate {
            id: format!("{NAME}:{group}"),
            source: NAME.to_owned(),
            kind: Kind::Download,
            title: format!("Unopened downloads: {group}"),
            detail: format!("{} entries in Downloads", entries.len()),
            bytes,
            risk,
            confidence,
            evidence,
            items,
        }
    }
}

impl Scanner for Downloads {
    fn name(&self) -> &'static str {
        NAME
    }

    fn scan(&self, context: &Context) -> Findings {
        let mut findings = Findings::default();
        let Some(dir) =
            super::user_dir(&context.home, &context.config_home, "DOWNLOAD", "Downloads")
        else {
            findings
                .notes
                .push("The downloads folder is the home folder itself: not looked at".to_owned());
            return findings;
        };
        if let Some(note) = super::atime_note(&self.machine, &dir) {
            findings.notes.push(note);
            return findings;
        }
        let cutoff = self.bar.cutoff(context.now);
        let mut groups: BTreeMap<&'static str, Vec<Found>> = BTreeMap::new();
        for entry in gather(&dir, context) {
            if entry.times.arrived >= cutoff
                || !entry.times.never_opened()
                || entry.times.bytes < self.bar.min_bytes
            {
                continue;
            }
            groups
                .entry(super::file_type(&entry.path))
                .or_default()
                .push(entry);
        }
        for (group, entries) in &groups {
            findings
                .candidates
                .push(self.candidate(group, entries, context.now));
        }
        findings
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prune::usage::DAY;
    use crate::prune::usage::tests::{future, set_times};

    #[test]
    fn old_unopened_downloads_are_grouped_by_what_they_are() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let downloads = home.join("Downloads");
        std::fs::create_dir_all(&downloads).unwrap();
        let old = future(DAY);
        let now = old + 60 * DAY;
        for (name, opened) in [
            ("a.zip", old),
            ("b.tar.gz", old),
            ("c.pdf", old),
            ("read.pdf", old + DAY),
        ] {
            let path = downloads.join(name);
            std::fs::write(&path, b"data").unwrap();
            set_times(&path, opened, old);
        }
        let new = downloads.join("new.iso");
        std::fs::write(&new, b"x").unwrap();
        set_times(&new, now, now);
        let context = Context::under(home, now).unwrap();
        let machine = Arc::new(Machine::new(super::super::Sources::system(
            &context.data_home,
            &home.join("none.db"),
        )));
        let findings = Downloads {
            machine,
            bar: Bar::new(30, 0),
        }
        .scan(&context);
        let ids: Vec<&str> = findings.candidates.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(
            ids,
            ["usage.downloads:archives", "usage.downloads:documents"]
        );
        assert_eq!(findings.candidates[0].items.len(), 2);
        assert_eq!(findings.candidates[1].items.len(), 1);
    }
}
