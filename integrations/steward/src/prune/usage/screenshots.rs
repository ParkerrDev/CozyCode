//! `usage.screenshots`: screenshots and screen recordings never opened since
//! they were taken.
//!
//! Omarchy saves shots as `screenshot-*.png` in the pictures folder
//! (`$OMARCHY_SCREENSHOT_DIR`, or `XDG_PICTURES_DIR`), and recordings as
//! `screenrecording-*` in the videos folder; anything in
//! `~/Pictures/Screenshots` counts too. A shot older than the bar whose
//! access time is within a minute of its write was never looked at again
//! (`/home` is `relatime`, so a later look would show). Shots are grouped by
//! the month they were taken, and go to the Trash.

use super::machine::Machine;
use super::{Bar, Found, Times, human, month_label, trash_item, walk_files};
use reclaim::{Candidate, Confidence, Context, Evidence, Findings, Kind, Risk, Scanner};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The scanner's name.
pub const NAME: &str = "usage.screenshots";

/// The `usage.screenshots` suggester.
#[derive(Debug, Clone)]
pub struct Screenshots {
    pub machine: Arc<Machine>,
    pub bar: Bar,
}

/// A folder to look in, and whether everything in it is a shot or only
/// files named as Omarchy names them.
struct Place {
    dir: PathBuf,
    all: bool,
}

fn places(context: &Context) -> Vec<Place> {
    let home = &context.home;
    let config = &context.config_home;
    let mut out = Vec::new();
    let env_dir = std::env::var_os("OMARCHY_SCREENSHOT_DIR")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute() && dir.starts_with(home) && dir != home);
    let pictures = super::user_dir(home, config, "PICTURES", "Pictures");
    if let Some(dir) = env_dir.clone() {
        out.push(Place { dir, all: false });
    }
    if let Some(dir) = pictures.clone()
        && env_dir.as_ref() != Some(&dir)
    {
        out.push(Place { dir, all: false });
    }
    if let Some(dir) = pictures {
        out.push(Place {
            dir: dir.join("Screenshots"),
            all: true,
        });
    }
    if let Some(dir) = super::user_dir(home, config, "VIDEOS", "Videos") {
        out.push(Place { dir, all: false });
    }
    out
}

/// Whether a file is a shot or a recording by Omarchy's names.
fn named_as_shot(path: &Path) -> bool {
    path.file_name().is_some_and(|name| {
        let name = name.to_string_lossy();
        name.starts_with("screenshot-") || name.starts_with("screenrecording-")
    })
}

impl Screenshots {
    fn gather(&self, context: &Context, findings: &mut Findings) -> Vec<Found> {
        let mut found = Vec::new();
        for place in places(context) {
            if !place.dir.is_dir() {
                continue;
            }
            if let Some(note) = super::atime_note(&self.machine, &place.dir) {
                findings.notes.push(note);
                continue;
            }
            let depth = usize::from(place.all).saturating_mul(4);
            for file in walk_files(&place.dir, depth) {
                if (place.all || named_as_shot(&file.path))
                    && super::file_type(&file.path) != "other"
                    && context.guard.allows_name(&file.path).is_ok()
                {
                    found.push(file);
                }
            }
        }
        found.sort_by(|a, b| a.path.cmp(&b.path));
        found.dedup_by(|a, b| a.path == b.path);
        found
    }

    fn candidate(&self, month: &str, files: &[Found], now: i64) -> Candidate {
        let items: Vec<_> = files.iter().map(trash_item).collect();
        let bytes = super::total(&items);
        let oldest = files.iter().map(|f| f.times.modified).min().unwrap_or(now);
        let newest = files.iter().map(|f| f.times.modified).max().unwrap_or(now);
        let evidence = vec![
            Evidence::at(
                format!(
                    "{} shots taken in {month}, none opened after it was saved (access time within a minute of the write)",
                    files.len()
                ),
                newest,
            ),
            Evidence::at(
                format!(
                    "The newest is {} days old, the oldest {}",
                    Times::days_since(newest, now),
                    Times::days_since(oldest, now)
                ),
                oldest,
            ),
            Evidence::fact(format!("{} in all, to the Trash", human(bytes))),
            self.bar.evidence("screenshots"),
        ];
        Candidate {
            id: format!("{NAME}:{month}"),
            source: NAME.to_owned(),
            kind: Kind::Screenshot,
            title: format!("Screenshots from {month}"),
            detail: format!("{} never opened screenshots and recordings", files.len()),
            bytes,
            risk: Risk::Medium,
            confidence: Confidence::Medium,
            evidence,
            items,
        }
    }
}

impl Scanner for Screenshots {
    fn name(&self) -> &'static str {
        NAME
    }

    fn scan(&self, context: &Context) -> Findings {
        let mut findings = Findings::default();
        let cutoff = self.bar.cutoff(context.now);
        let mut months: BTreeMap<String, Vec<Found>> = BTreeMap::new();
        let mut opened = 0_usize;
        for file in self.gather(context, &mut findings) {
            if file.times.modified >= cutoff || file.times.bytes < self.bar.min_bytes {
                continue;
            }
            if !file.times.never_opened() {
                opened = opened.saturating_add(1);
                continue;
            }
            months
                .entry(month_label(file.times.modified))
                .or_default()
                .push(file);
        }
        if opened > 0 {
            findings.notes.push(format!(
                "{opened} older shots were opened after they were taken, so they are kept"
            ));
        }
        for (month, files) in &months {
            findings
                .candidates
                .push(self.candidate(month, files, context.now));
        }
        findings
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prune::usage::DAY;

    #[test]
    fn only_omarchys_names_count_in_the_pictures_folder() {
        assert!(named_as_shot(Path::new(
            "/p/screenshot-2026-10-11_09-49-06.png"
        )));
        assert!(named_as_shot(Path::new("/v/screenrecording-2026.mp4")));
        assert!(!named_as_shot(Path::new("/p/holiday.png")));
    }

    #[test]
    fn a_month_of_old_unopened_shots_is_one_candidate() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let shots = home.join("Pictures/Screenshots");
        std::fs::create_dir_all(&shots).unwrap();
        // Times after the real now, so that the change time the file system
        // keeps (the real now) is older than the writes set here.
        let old = super::super::tests::future(DAY);
        let now = old + 90 * DAY;
        for name in ["a.png", "b.png", "seen.png"] {
            let path = shots.join(name);
            std::fs::write(&path, b"png").unwrap();
            let opened = if name == "seen.png" { old + DAY } else { old };
            super::super::tests::set_times(&path, opened, old);
        }
        let context = Context::under(home, now).unwrap();
        let machine = Arc::new(Machine::new(super::super::Sources::system(
            &context.data_home,
            &home.join("none.db"),
        )));
        let scanner = Screenshots {
            machine,
            bar: Bar::new(30, 0),
        };
        let findings = scanner.scan(&context);
        assert_eq!(findings.candidates.len(), 1, "{findings:?}");
        let candidate = &findings.candidates[0];
        assert_eq!(candidate.items.len(), 2);
        assert_eq!(candidate.kind, Kind::Screenshot);
        assert!(
            findings
                .notes
                .iter()
                .any(|note| note.starts_with("1 older"))
        );
    }
}
