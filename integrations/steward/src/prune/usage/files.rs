//! `usage.files`: large files of the person's own that nobody reads.
//!
//! Files of at least the bar's size (256 MiB to begin with) in the
//! documents, videos, music and desktop folders, not read for the bar's days
//! (180 to begin with). They might be the only copy, so they are High risk
//! and never preselected; each is its own candidate, for the Trash.

use super::machine::Machine;
use super::{Bar, Found, Times, day_label, human, trash_item, walk_files};
use reclaim::{Candidate, Confidence, Context, Evidence, Findings, Kind, Risk, Scanner};
use std::path::PathBuf;
use std::sync::Arc;

/// The scanner's name.
pub const NAME: &str = "usage.files";
/// How deep the walk of each folder goes.
const DEPTH: usize = 8;

/// The `usage.files` suggester.
#[derive(Debug, Clone)]
pub struct Files {
    pub machine: Arc<Machine>,
    pub bar: Bar,
}

fn folders(context: &Context) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = [
        ("DOCUMENTS", "Documents"),
        ("VIDEOS", "Videos"),
        ("MUSIC", "Music"),
        ("DESKTOP", "Desktop"),
    ]
    .iter()
    .filter_map(|(name, fallback)| {
        super::user_dir(&context.home, &context.config_home, name, fallback)
    })
    .collect();
    out.sort();
    out.dedup();
    out
}

impl Files {
    fn candidate(&self, file: &Found, now: i64) -> Candidate {
        let read = file.times.accessed;
        let mut evidence = vec![
            Evidence::at(
                format!(
                    "Last read on {} ({} days ago, by its access time)",
                    day_label(read),
                    Times::days_since(read, now)
                ),
                read,
            ),
            Evidence::at(
                format!("Last changed on {}", day_label(file.times.modified)),
                file.times.modified,
            ),
            Evidence::fact(format!(
                "{}; it may be the only copy, so look before letting it go",
                human(file.times.bytes)
            )),
        ];
        evidence.push(self.bar.evidence("large files"));
        let title = file
            .path
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        Candidate {
            id: format!("{NAME}:{}", file.path.display()),
            source: NAME.to_owned(),
            kind: Kind::File,
            title,
            detail: file.path.display().to_string(),
            bytes: file.times.bytes,
            risk: Risk::High,
            confidence: Confidence::Medium,
            evidence,
            items: vec![trash_item(file)],
        }
    }
}

impl Scanner for Files {
    fn name(&self) -> &'static str {
        NAME
    }

    fn scan(&self, context: &Context) -> Findings {
        let mut findings = Findings::default();
        let cutoff = self.bar.cutoff(context.now);
        for dir in folders(context) {
            if !dir.is_dir() {
                continue;
            }
            if let Some(note) = super::atime_note(&self.machine, &dir) {
                findings.notes.push(note);
                continue;
            }
            for file in walk_files(&dir, DEPTH) {
                if file.times.bytes < self.bar.min_bytes
                    || file.times.accessed >= cutoff
                    || file.times.arrived >= cutoff
                    || context.guard.allows_name(&file.path).is_err()
                {
                    continue;
                }
                findings.candidates.push(self.candidate(&file, context.now));
            }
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
    fn a_large_unread_file_is_offered_as_high_risk() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let videos = home.join("Videos/old");
        std::fs::create_dir_all(&videos).unwrap();
        let old = future(DAY);
        let now = old + 200 * DAY;
        let big = videos.join("big.mkv");
        std::fs::write(&big, vec![0_u8; 2048]).unwrap();
        set_times(&big, old, old);
        let small = videos.join("small.mkv");
        std::fs::write(&small, b"x").unwrap();
        set_times(&small, old, old);
        let context = Context::under(home, now).unwrap();
        let machine = Arc::new(Machine::new(super::super::Sources::system(
            &context.data_home,
            &home.join("none.db"),
        )));
        let findings = Files {
            machine,
            bar: Bar::new(180, 1024),
        }
        .scan(&context);
        assert_eq!(findings.candidates.len(), 1, "{findings:?}");
        assert_eq!(findings.candidates[0].risk, Risk::High);
        assert!(findings.candidates[0].id.ends_with("big.mkv"));
    }
}
