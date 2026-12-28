//! The `leftovers` scanner: for every removed package, the files it left in
//! the home folder, as one candidate.

use crate::confidence::{self, Signal};
use crate::index::Index;
use crate::installed::Installed;
use crate::{names, xdg};
use reclaim::{
    Action, Candidate, Confidence, Context, Evidence, Findings, Item, Kind, Refused, Risk,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The scanner's name: the `source` of its candidates and their ids' prefix.
pub const NAME: &str = "leftovers";
/// pacman's log.
pub const PACMAN_LOG: &str = "/var/log/pacman.log";
/// pacman's local database.
pub const PACMAN_LOCAL: &str = "/var/lib/pacman/local";
/// The most removed packages looked at in one scan.
pub const MAX_REMOVED: usize = 5_000;
/// The most paths offered for one package.
pub const MAX_ITEMS: usize = 64;
/// Reads older than this many days are worth saying.
const UNREAD_DAYS: i64 = 30;
const DAY: i64 = 86_400;

/// Where the scanner reads what was removed, what is installed, and which
/// programs there are.
#[derive(Debug, Clone)]
pub struct Sources {
    /// pacman's log: [`PACMAN_LOG`].
    pub log: PathBuf,
    /// pacman's local database: [`PACMAN_LOCAL`].
    pub local: PathBuf,
    /// The folders a program is looked for in: `$PATH`'s.
    pub path_dirs: Vec<PathBuf>,
}

impl Sources {
    /// This machine's: pacman's log and database, and `$PATH`.
    #[must_use]
    pub fn system() -> Self {
        Self {
            log: PathBuf::from(PACMAN_LOG),
            local: PathBuf::from(PACMAN_LOCAL),
            path_dirs: names::path_dirs(),
        }
    }
}

/// Finds the files removed packages left in the home folder.
#[derive(Debug, Clone)]
pub struct Leftovers {
    sources: Sources,
}

impl Default for Leftovers {
    fn default() -> Self {
        Self::new()
    }
}

impl Leftovers {
    /// A scanner that reads this machine.
    #[must_use]
    pub fn new() -> Self {
        Self::with_sources(Sources::system())
    }

    /// A scanner that reads `sources`.
    #[must_use]
    pub fn with_sources(sources: Sources) -> Self {
        Self { sources }
    }

    /// The leftovers of `packages`, just removed by the caller. Each must not
    /// be installed now. When pacman's log has their removal, that is the time
    /// given; else now.
    #[must_use]
    pub fn after_removal(&self, context: &Context, packages: &[String]) -> Findings {
        let logged = crate::log::read(&self.sources.log)
            .map(|last| crate::log::removals(&last))
            .unwrap_or_default();
        let removed = packages
            .iter()
            .take(MAX_REMOVED)
            .filter(|name| crate::installed::plain_name(name))
            .map(|name| {
                let at = logged.get(name).copied().flatten().unwrap_or(context.now);
                (name.clone(), Some(at))
            })
            .collect();
        self.run(context, &removed)
    }

    fn run(&self, context: &Context, removed: &BTreeMap<String, Option<i64>>) -> Findings {
        let mut findings = Findings::default();
        let installed = match Installed::load(&self.sources.local, &context.home) {
            Ok(installed) => installed,
            Err(error) => {
                findings.notes.push(format!(
                    "What is installed could not be read, so nothing is offered: {error}"
                ));
                return findings;
            }
        };
        let index = Index::build(context);
        if index.truncated {
            findings.notes.push(
                "The home's folders hold more names than are read; some were not looked at."
                    .to_owned(),
            );
        }
        let mut scan = Scan {
            context,
            installed: &installed,
            index: &index,
            path_dirs: &self.sources.path_dirs,
            others: other_names(&installed),
            claimed: BTreeSet::new(),
        };
        for (package, at) in removed.iter().take(MAX_REMOVED) {
            if installed.has(package) {
                continue;
            }
            scan.package(package, *at, &mut findings);
        }
        findings
    }
}

impl reclaim::Scanner for Leftovers {
    fn name(&self) -> &'static str {
        NAME
    }

    fn scan(&self, context: &Context) -> Findings {
        match crate::log::read(&self.sources.log) {
            Ok(last) => self.run(context, &crate::log::removals(&last)),
            Err(error) => Findings {
                notes: vec![format!("pacman's log could not be read: {error}")],
                ..Findings::default()
            },
        }
    }
}

/// The leftovers of `packages`, just removed by the caller, read from this
/// machine: [`Leftovers::after_removal`] on [`Leftovers::new`].
#[must_use]
pub fn after_removal(context: &Context, packages: &[String]) -> Findings {
    Leftovers::new().after_removal(context, packages)
}

/// Installed packages by the name their files would have: lower case,
/// without an AUR suffix, `_` as `-`.
fn other_names(installed: &Installed) -> BTreeMap<String, String> {
    installed
        .names
        .iter()
        .map(|name| (normal(name), name.clone()))
        .collect()
}

/// A name as the other-package check compares it.
fn normal(name: &str) -> String {
    names::strip_aur_suffix(&name.to_lowercase()).replace('_', "-")
}

/// One scan's state.
struct Scan<'a> {
    context: &'a Context,
    installed: &'a Installed,
    index: &'a Index,
    path_dirs: &'a [PathBuf],
    others: BTreeMap<String, String>,
    /// Paths already offered for another package.
    claimed: BTreeSet<PathBuf>,
}

/// A path found for a package, measured and scored.
struct Found {
    path: PathBuf,
    signals: BTreeSet<Signal>,
    measure: reclaim::size::Measure,
    confidence: Confidence,
}

impl Scan<'_> {
    /// Adds `package`'s candidate, or what was refused, to `findings`.
    fn package(&mut self, package: &str, at: Option<i64>, findings: &mut Findings) {
        let id = format!("{NAME}:{package}");
        let entry = xdg::lookup(package);
        let programs: BTreeSet<String> = names::executables(package)
            .into_iter()
            .chain(
                entry
                    .iter()
                    .flat_map(|entry| entry.executables.iter().cloned()),
            )
            .collect();
        if let Some(program) = names::found_on_path(&programs, self.path_dirs) {
            findings.refused.push(Refused {
                what: id,
                why: format!(
                    "{program} is still on PATH, so {package} is still installed some other way"
                ),
            });
            return;
        }
        let mut paths = self.matches(package, entry);
        if paths.is_empty() {
            return;
        }
        paths.retain(|path, _| !self.claimed.contains(path));
        let found = self.check(paths, &mut findings.refused);
        if found.is_empty() {
            return;
        }
        for item in &found {
            self.claimed.insert(item.path.clone());
        }
        findings
            .candidates
            .push(self.candidate(package, at, id, &found));
    }

    /// Every path that may be `package`'s, with why.
    fn matches(
        &self,
        package: &str,
        entry: Option<&xdg::Entry>,
    ) -> BTreeMap<PathBuf, BTreeSet<Signal>> {
        let mut paths: BTreeMap<PathBuf, BTreeSet<Signal>> = BTreeMap::new();
        let locations = entry.map_or(&[][..], |entry| entry.locations.as_slice());
        for location in locations.iter().take(MAX_ITEMS) {
            let Some(path) = xdg::expand(location, self.context) else {
                continue;
            };
            if path.symlink_metadata().is_ok() {
                let signals = paths.entry(path).or_default();
                signals.insert(Signal::InXdgDatabase);
                signals.insert(Signal::ExecutableGone);
            }
        }
        for name in names::variants(package) {
            let dotted = [format!(".{name}"), format!(".{name}rc")];
            let hits = std::iter::once(name.as_str())
                .chain(dotted.iter().map(String::as_str))
                .flat_map(|name| self.index.get(name).iter());
            for path in hits.take(MAX_ITEMS) {
                let signals = paths.entry(path.clone()).or_default();
                signals.insert(Signal::ExactNameMatch);
                signals.insert(Signal::ExecutableGone);
            }
        }
        paths
    }

    /// The paths that may be offered, measured and scored; the rest refused.
    fn check(
        &self,
        paths: BTreeMap<PathBuf, BTreeSet<Signal>>,
        refused: &mut Vec<Refused>,
    ) -> Vec<Found> {
        let mut found = Vec::new();
        for (path, signals) in paths.into_iter().take(MAX_ITEMS) {
            if let Some(why) = self.refusal(&path) {
                refused.push(Refused {
                    what: path.display().to_string(),
                    why,
                });
                continue;
            }
            let Ok(measure) = reclaim::size::measure(&path) else {
                continue;
            };
            let list: Vec<Signal> = signals.iter().copied().collect();
            let confidence = confidence::score(&list, &path, measure.bytes, &self.context.home);
            found.push(Found {
                path,
                signals,
                measure,
                confidence,
            });
        }
        found
    }

    /// Why `path` may not be offered, if it may not.
    fn refusal(&self, path: &Path) -> Option<String> {
        if let Err(refusal) = self.context.guard.allows(path) {
            return Some(refusal.to_string());
        }
        if self.context.guard.shelters(path) {
            return Some("it holds something that is never touched".to_owned());
        }
        if confidence::is_state_path(path) {
            return Some("it is a system state folder".to_owned());
        }
        if let Some(owned) = self.installed.owns_within(path) {
            return Some(format!(
                "{} is owned by an installed package",
                owned.display()
            ));
        }
        let leaf = path.file_name()?.to_str()?;
        let leaf = leaf.strip_prefix('.').unwrap_or(leaf);
        let other = self.others.get(&normal(leaf)).or_else(|| {
            leaf.strip_suffix("rc")
                .and_then(|bare| self.others.get(&normal(bare)))
        })?;
        Some(format!("its name matches the installed package {other}"))
    }
}

impl Scan<'_> {
    /// The candidate for `package` from what was found.
    fn candidate(&self, package: &str, at: Option<i64>, id: String, found: &[Found]) -> Candidate {
        let items: Vec<Item> = found
            .iter()
            .map(|found| Item {
                key: found.path.display().to_string(),
                label: self.label(&found.path),
                bytes: found.measure.bytes,
                modified: Some(found.measure.newest_change),
                action: Action::Trash {
                    path: found.path.clone(),
                },
            })
            .collect();
        let bytes = items
            .iter()
            .fold(0_u64, |sum, item| sum.saturating_add(item.bytes));
        let confidence = found
            .iter()
            .map(|found| found.confidence)
            .min()
            .unwrap_or(Confidence::Low);
        let risk = if found
            .iter()
            .all(|found| found.path.starts_with(&self.context.cache_home))
        {
            Risk::Low
        } else {
            Risk::Medium
        };
        let count = items.len();
        let paths = if count == 1 { "path" } else { "paths" };
        Candidate {
            id,
            source: NAME.to_owned(),
            kind: Kind::Leftover,
            title: package.to_owned(),
            detail: format!(
                "{count} {paths} the removed package {package} left in the home folder"
            ),
            bytes,
            risk,
            confidence,
            evidence: self.evidence(package, at, found),
            items,
        }
    }

    /// Why `package`'s paths are thought to be leftovers.
    fn evidence(&self, package: &str, at: Option<i64>, found: &[Found]) -> Vec<Evidence> {
        let mut evidence = vec![match at {
            Some(at) => Evidence::at(format!("{package} was removed on {}", day(at)), at),
            None => Evidence::fact(format!(
                "{package} was removed (pacman's log gives no time)"
            )),
        }];
        evidence.push(Evidence::fact(format!(
            "{package} is not installed now, and none of its programs is on PATH"
        )));
        for found in found {
            let signals: Vec<&str> = found.signals.iter().map(|signal| signal.words()).collect();
            evidence.push(Evidence::fact(format!(
                "{}: {} ({} confidence)",
                self.label(&found.path),
                signals.join(", "),
                confidence_word(found.confidence)
            )));
        }
        let newest_read = found
            .iter()
            .map(|found| found.measure.newest_access)
            .max()
            .unwrap_or(0);
        let days = self.context.now.saturating_sub(newest_read) / DAY;
        if days >= UNREAD_DAYS {
            evidence.push(Evidence::at(
                format!(
                    "Nothing in them was read for {days} days (by access time, under relatime)"
                ),
                newest_read,
            ));
        }
        evidence
    }

    /// `path` as shown: under the home as `~/...`.
    fn label(&self, path: &Path) -> String {
        path.strip_prefix(&self.context.home).map_or_else(
            |_| path.display().to_string(),
            |rest| format!("~/{}", rest.display()),
        )
    }
}

fn confidence_word(confidence: Confidence) -> &'static str {
    match confidence {
        Confidence::Low => "low",
        Confidence::Medium => "medium",
        Confidence::High => "high",
    }
}

/// A moment's day, `2026-11-20`, in UTC.
fn day(seconds: i64) -> String {
    jiff::Timestamp::from_second(seconds).map_or_else(
        |_| seconds.to_string(),
        |stamp| stamp.strftime("%Y-%m-%d").to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use reclaim::Scanner;

    /// A fake machine: a home, pacman's log and database, and a `$PATH`.
    struct Machine {
        _dir: tempfile::TempDir,
        home: PathBuf,
        sources: Sources,
    }

    const NOW: i64 = 1_800_000_000;

    fn machine(log: &str, installed: &[&str]) -> Machine {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let local = dir.path().join("local");
        let bin = dir.path().join("bin");
        for folder in [&home, &local, &bin] {
            std::fs::create_dir_all(folder).unwrap();
        }
        for name in installed {
            let pkg = local.join(format!("{name}-1.0-1"));
            std::fs::create_dir_all(&pkg).unwrap();
            std::fs::write(pkg.join("files"), "%FILES%\nusr/bin/x\n").unwrap();
        }
        let log_path = dir.path().join("pacman.log");
        std::fs::write(&log_path, log).unwrap();
        Machine {
            home,
            sources: Sources {
                log: log_path,
                local,
                path_dirs: vec![bin],
            },
            _dir: dir,
        }
    }

    fn make(home: &Path, paths: &[&str]) {
        for path in paths {
            let path = home.join(path);
            if path.extension().is_some() || path.to_string_lossy().ends_with("rc") {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, "x").unwrap();
            } else {
                std::fs::create_dir_all(&path).unwrap();
                std::fs::write(path.join("file"), "x").unwrap();
            }
        }
    }

    fn scan(machine: &Machine) -> Findings {
        let context = Context::under(&machine.home, NOW).unwrap();
        Leftovers::with_sources(machine.sources.clone()).scan(&context)
    }

    const STEAM_GONE: &str = "[2026-11-20T13:36:43-0800] [ALPM] installed steam (1.0-1)\n\
        [2026-11-21T13:36:43-0800] [ALPM] removed steam (1.0-1)\n";

    #[test]
    fn steams_leftovers_are_one_candidate_with_an_item_each() {
        let machine = machine(STEAM_GONE, &["glibc"]);
        make(
            &machine.home,
            &[
                ".steam",
                ".local/share/Steam",
                ".config/steam",
                ".cache/steam",
            ],
        );
        let findings = scan(&machine);
        assert_eq!(findings.candidates.len(), 1, "{findings:?}");
        let candidate = &findings.candidates[0];
        assert_eq!(candidate.id, "leftovers:steam");
        assert_eq!(candidate.kind, Kind::Leftover);
        assert_eq!(candidate.confidence, Confidence::High);
        assert_eq!(candidate.risk, Risk::Medium);
        let labels: Vec<&str> = candidate
            .items
            .iter()
            .map(|item| item.label.as_str())
            .collect();
        assert_eq!(
            labels,
            [
                "~/.cache/steam",
                "~/.config/steam",
                "~/.local/share/Steam",
                "~/.steam"
            ]
        );
        assert!(candidate.undoable());
        assert_eq!(candidate.bytes, candidate.item_bytes());
        assert_eq!(candidate.evidence[0].at, Some(1_795_297_003));
        assert!(
            candidate
                .evidence
                .iter()
                .any(|e| e.fact.contains("xdg-unused-data"))
        );
        assert_eq!(
            scan(&machine).candidates,
            findings.candidates,
            "a rescan is the same"
        );
    }

    #[test]
    fn a_package_installed_again_or_whose_program_is_there_is_not_offered() {
        let log = format!("{STEAM_GONE}[2026-11-22T00:00:00+0000] [ALPM] removed kilo (1-1)\n");
        let machine = machine(&log, &["steam"]);
        make(&machine.home, &[".config/steam", ".config/kilo"]);
        std::fs::write(machine.sources.path_dirs[0].join("kilo"), "").unwrap();
        let findings = scan(&machine);
        assert!(findings.candidates.is_empty(), "{findings:?}");
        assert_eq!(findings.refused.len(), 1);
        assert_eq!(findings.refused[0].what, "leftovers:kilo");
        assert!(findings.refused[0].why.contains("still on PATH"));
    }

    #[test]
    fn name_matches_are_found_and_another_packages_names_are_refused() {
        let log = "[2026-11-22T00:00:00+0000] [ALPM] removed fake-origin-nightly-bin (1-1)\n\
            [2026-11-22T00:00:00+0000] [ALPM] removed foo-git (1-1)\n";
        let machine = machine(log, &["foo"]);
        make(
            &machine.home,
            &[
                ".config/FakeVendor/Fake-Origin-Nightly",
                ".cache/fake-origin-nightly",
                ".fakeoriginnightlyrc",
                ".config/foo",
            ],
        );
        let findings = scan(&machine);
        assert_eq!(findings.candidates.len(), 1, "{findings:?}");
        let candidate = &findings.candidates[0];
        assert_eq!(candidate.id, "leftovers:fake-origin-nightly-bin");
        assert_eq!(candidate.items.len(), 3);
        assert_eq!(
            candidate.confidence,
            Confidence::Medium,
            "the dot file is outside the XDG folders"
        );
        assert_eq!(findings.refused.len(), 1);
        assert!(findings.refused[0].why.contains("installed package foo"));
    }

    #[test]
    fn paths_the_guard_keeps_or_installed_packages_own_are_refused() {
        let log = "[2026-11-22T00:00:00+0000] [ALPM] removed ssh (1-1)\n\
            [2026-11-22T00:00:00+0000] [ALPM] removed owned (1-1)\n";
        let machine = machine(log, &["glibc"]);
        make(&machine.home, &[".ssh", ".config/owned"]);
        let files = machine.sources.local.join("glibc-1.0-1/files");
        let owned = machine.home.join(".config/owned/file");
        let line = owned.strip_prefix("/").unwrap().display().to_string();
        std::fs::write(files, format!("%FILES%\n{line}\n")).unwrap();
        let findings = scan(&machine);
        assert!(findings.candidates.is_empty(), "{findings:?}");
        let why: Vec<&str> = findings.refused.iter().map(|r| r.why.as_str()).collect();
        assert_eq!(why.len(), 2, "{why:?}");
        assert!(
            why.iter()
                .any(|w| w.contains("owned by an installed package"))
        );
        assert!(why.iter().any(|w| w.contains("never touched")));
    }

    #[test]
    fn caches_alone_are_low_risk_and_after_removal_uses_now_without_a_log_line() {
        let machine = machine("", &["glibc"]);
        make(&machine.home, &[".cache/zed"]);
        let context = Context::under(&machine.home, NOW).unwrap();
        let scanner = Leftovers::with_sources(machine.sources.clone());
        let findings = scanner.after_removal(&context, &["zed".to_owned(), "glibc".to_owned()]);
        assert_eq!(findings.candidates.len(), 1, "{findings:?}");
        let candidate = &findings.candidates[0];
        assert_eq!(candidate.risk, Risk::Low);
        assert_eq!(candidate.evidence[0].at, Some(NOW));
        assert!(scan(&machine).candidates.is_empty(), "nothing in the log");
    }

    #[test]
    fn without_the_database_nothing_is_offered() {
        let mut machine = machine(STEAM_GONE, &[]);
        make(&machine.home, &[".config/steam"]);
        machine.sources.local = machine.home.join("no-such-db");
        let findings = scan(&machine);
        assert!(findings.candidates.is_empty(), "{findings:?}");
        assert_eq!(findings.notes.len(), 1);
    }
}
