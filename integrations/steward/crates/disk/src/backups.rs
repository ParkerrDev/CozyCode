//! Backups and editor leftovers: `disk.backups`.
//!
//! Two sorts. Small leftovers (`*.bak`, `*.orig`, `*~`, swap files no editor
//! has open, patch rejects, old temporary files, downloads that never
//! finished) are grouped per project folder, one candidate each. Folders and
//! archives named like a backup (`*backup*`, `before-*`, `*.bak`) are offered
//! one at a time, as high risk and low confidence: people keep some on
//! purpose, so they are never chosen for the person.

use crate::walk::{self, Skips, Step};
use reclaim::{
    Action, Candidate, Confidence, Context, Evidence, Findings, Item, Kind, Refused, Risk, Scanner,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The scanner's name, and the first part of its candidates' ids.
pub const NAME: &str = "disk.backups";
const DAY: i64 = 86_400;
/// The most processes, and open files per process, looked at in `/proc`.
const MAX_PROCESSES: usize = 100_000;
const MAX_OPEN_FILES: usize = 65_536;
/// The most folders up a leftover's project folder is looked for.
const MAX_UP: usize = 64;
/// The most leftovers or backups offered in one scan.
const MAX_FOUND: usize = 20_000;
/// Files that mark a project folder.
const PROJECT_MARKS: [&str; 7] = [
    ".git",
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
    "go.mod",
    "Makefile",
    "CMakeLists.txt",
];
/// What an archive's name ends with.
const ARCHIVES: [&str; 10] = [
    ".zip", ".tar", ".tgz", ".tar.gz", ".tar.xz", ".tar.zst", ".tar.bz2", ".7z", ".rar", ".gz",
];

/// What the integrator says about where to look.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupsConfig {
    /// Where to look. Empty means the home folder.
    pub roots: Vec<PathBuf>,
    /// More folders to leave out.
    pub skip: Vec<PathBuf>,
    /// The most entries the walk visits.
    pub max_entries: usize,
    /// Where processes are listed, to see which swap files are open: `/proc`.
    pub proc_root: PathBuf,
}

impl Default for BackupsConfig {
    fn default() -> Self {
        Self {
            roots: Vec::new(),
            skip: Vec::new(),
            max_entries: 2_000_000,
            proc_root: PathBuf::from("/proc"),
        }
    }
}

/// Finds backups and editor leftovers.
#[derive(Debug, Clone, Default)]
pub struct Backups {
    config: BackupsConfig,
}

impl Backups {
    #[must_use]
    pub fn new(config: BackupsConfig) -> Self {
        Self { config }
    }
}

/// What sort of leftover a file is, by its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sort {
    /// A copy made before a change: `.bak`, `.orig`, `~`.
    Copy,
    /// An editor's swap file: kept only while no program has it open.
    Swap,
    /// An editor's lock or autosave: `.#name`, `#name#`.
    Lock,
    /// A patch's rejected hunks.
    Reject,
    /// A temporary file, offered after a week.
    Temporary,
    /// A download that never finished, offered after a day.
    Partial,
}

impl Sort {
    fn of(name: &str) -> Option<Self> {
        let lower = name.to_ascii_lowercase();
        let ends = |suffix: &str| lower.len() > suffix.len() && lower.ends_with(suffix);
        if [".bak", ".backup", ".orig", ".old"]
            .iter()
            .any(|suffix| ends(suffix))
            || ends("~")
        {
            Some(Self::Copy)
        } else if ends(".swp") || ends(".swo") {
            Some(Self::Swap)
        } else if (lower.starts_with(".#") && lower.len() > 2)
            || (lower.len() > 2 && lower.starts_with('#') && lower.ends_with('#'))
        {
            Some(Self::Lock)
        } else if ends(".rej") {
            Some(Self::Reject)
        } else if ends(".tmp") {
            Some(Self::Temporary)
        } else if ends(".part") || ends(".crdownload") {
            Some(Self::Partial)
        } else {
            None
        }
    }

    /// How old it must be before it is offered.
    fn min_age(self) -> i64 {
        match self {
            Self::Temporary => 7 * DAY,
            Self::Partial => DAY,
            Self::Copy | Self::Swap | Self::Lock | Self::Reject => 0,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Copy => "backup copy",
            Self::Swap => "swap file no editor has open",
            Self::Lock => "editor lock or autosave",
            Self::Reject => "patch reject",
            Self::Temporary => "temporary file over a week old",
            Self::Partial => "unfinished download over a day old",
        }
    }
}

/// The name of the file a leftover was made from: `a.txt` for `a.txt.bak`,
/// `.a.txt.swp`, `.#a.txt`, `#a.txt#` and `a.txt~`.
fn original_name(name: &str) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    if let Some(stem) = name.strip_prefix(".#") {
        return Some(stem.to_owned());
    }
    if name.len() > 2 && name.starts_with('#') && name.ends_with('#') {
        return name.get(1..name.len().saturating_sub(1)).map(str::to_owned);
    }
    if let Some(stem) = name.strip_suffix('~') {
        return Some(stem.to_owned());
    }
    let suffixes = [
        ".bak",
        ".backup",
        ".orig",
        ".old",
        ".rej",
        ".part",
        ".crdownload",
        ".swp",
        ".swo",
    ];
    let suffix = suffixes.iter().find(|suffix| lower.ends_with(*suffix))?;
    let stem = name.get(..name.len().saturating_sub(suffix.len()))?;
    let stem = if suffix.starts_with(".sw") {
        stem.strip_prefix('.').unwrap_or(stem)
    } else {
        stem
    };
    (!stem.is_empty()).then(|| stem.to_owned())
}

/// Whether a folder or file is named like a whole backup.
fn backup_named(name: &str, is_folder: bool) -> bool {
    let lower = name.to_ascii_lowercase();
    let named = lower.contains("backup") || lower.starts_with("before-");
    if is_folder {
        let ends = |suffix: &str| lower.ends_with(suffix);
        named || ends(".bak") || ends(".old") || lower.contains(".bak.")
    } else {
        named && ARCHIVES.iter().any(|suffix| lower.ends_with(suffix))
    }
}

/// One leftover found.
#[derive(Debug, Clone)]
struct Leftover {
    path: PathBuf,
    sort: Sort,
    bytes: u64,
    modified: i64,
    original: bool,
}

/// One backup folder or archive found.
#[derive(Debug, Clone)]
struct Whole {
    path: PathBuf,
    folder: bool,
}

#[derive(Debug, Default)]
struct Found {
    leftovers: Vec<Leftover>,
    wholes: Vec<Whole>,
    swaps: usize,
}

impl Scanner for Backups {
    fn name(&self) -> &'static str {
        NAME
    }

    fn scan(&self, context: &Context) -> Findings {
        let mut findings = Findings::default();
        let found = self.gather(context, &mut findings.notes);
        let open = if found.swaps > 0 {
            open_files(&self.config.proc_root)
        } else {
            HashSet::new()
        };
        let mut groups: BTreeMap<PathBuf, Vec<Leftover>> = BTreeMap::new();
        for leftover in found.leftovers {
            if leftover.sort == Sort::Swap && open.contains(&leftover.path) {
                findings.refused.push(Refused {
                    what: leftover.path.display().to_string(),
                    why: "an editor has it open".to_owned(),
                });
                continue;
            }
            groups
                .entry(project_of(&leftover.path, context))
                .or_default()
                .push(leftover);
        }
        for (folder, leftovers) in groups {
            if let Some(candidate) =
                leftovers_candidate(&folder, leftovers, context, &mut findings.refused)
            {
                findings.candidates.push(candidate);
            }
        }
        for whole in found.wholes {
            match whole_candidate(&whole, context) {
                Ok(candidate) => findings.candidates.push(candidate),
                Err(why) => findings.refused.push(Refused {
                    what: whole.path.display().to_string(),
                    why,
                }),
            }
        }
        findings
    }
}

impl Backups {
    fn gather(&self, context: &Context, notes: &mut Vec<String>) -> Found {
        let roots = if self.config.roots.is_empty() {
            vec![context.home.clone()]
        } else {
            self.config.roots.clone()
        };
        let skips = Skips::new(context, &self.config.skip);
        let mut found = Found::default();
        for root in &roots {
            let end = walk::walk(
                context,
                root,
                &skips,
                self.config.max_entries,
                |path, name, meta| visit(&mut found, context, path, name, meta),
            );
            if end.truncated {
                notes.push(format!(
                    "The walk of {} stopped at its bound; some files were not seen.",
                    root.display()
                ));
            }
        }
        if found.leftovers.len().saturating_add(found.wholes.len()) >= MAX_FOUND {
            notes.push(format!(
                "Only the first {MAX_FOUND} backups and leftovers are offered."
            ));
        }
        found
    }
}

fn visit(
    found: &mut Found,
    context: &Context,
    path: &Path,
    name: &str,
    meta: &std::fs::Metadata,
) -> Step {
    let full = found.leftovers.len().saturating_add(found.wholes.len()) >= MAX_FOUND;
    if meta.is_dir() {
        if backup_named(name, true) {
            if !full {
                found.wholes.push(Whole {
                    path: path.to_path_buf(),
                    folder: true,
                });
            }
            return Step::Pass;
        }
        return Step::Enter;
    }
    if !meta.is_file() || full {
        return Step::Pass;
    }
    if backup_named(name, false) {
        found.wholes.push(Whole {
            path: path.to_path_buf(),
            folder: false,
        });
        return Step::Pass;
    }
    let Some(sort) = Sort::of(name) else {
        return Step::Pass;
    };
    if context.now.saturating_sub(meta.mtime()) < sort.min_age() {
        return Step::Pass;
    }
    if sort == Sort::Swap {
        found.swaps = found.swaps.saturating_add(1);
    }
    let original =
        original_name(name).is_some_and(|original| path.with_file_name(original).exists());
    found.leftovers.push(Leftover {
        path: path.to_path_buf(),
        sort,
        bytes: meta.blocks().saturating_mul(512),
        modified: meta.mtime(),
        original,
    });
    Step::Pass
}

/// The nearest folder above `path` that holds a project's mark, or the
/// folder it is in.
fn project_of(path: &Path, context: &Context) -> PathBuf {
    let parent = path.parent().unwrap_or(path).to_path_buf();
    for folder in parent.ancestors().take(MAX_UP) {
        if folder == context.home || !folder.starts_with(&context.home) {
            break;
        }
        if PROJECT_MARKS.iter().any(|mark| folder.join(mark).exists()) {
            return folder.to_path_buf();
        }
    }
    parent
}

/// The leftovers of one folder that may go, and what is known of them.
#[derive(Debug, Default)]
struct Tally {
    items: Vec<Item>,
    with_original: usize,
    only_copies: usize,
    oldest: i64,
}

fn tally(leftovers: Vec<Leftover>, context: &Context, refused: &mut Vec<Refused>) -> Tally {
    let mut tally = Tally {
        oldest: i64::MAX,
        ..Tally::default()
    };
    for leftover in leftovers {
        if let Err(refusal) = context.guard.allows_name(&leftover.path) {
            refused.push(Refused {
                what: leftover.path.display().to_string(),
                why: refusal.to_string(),
            });
            continue;
        }
        if leftover.original {
            tally.with_original = tally.with_original.saturating_add(1);
        } else if leftover.sort == Sort::Copy {
            tally.only_copies = tally.only_copies.saturating_add(1);
        }
        tally.oldest = tally.oldest.min(leftover.modified);
        tally.items.push(item(&leftover, context.now));
    }
    tally.items.sort_by(|a, b| a.key.cmp(&b.key));
    tally
}

fn leftovers_candidate(
    folder: &Path,
    leftovers: Vec<Leftover>,
    context: &Context,
    refused: &mut Vec<Refused>,
) -> Option<Candidate> {
    let Tally {
        items,
        with_original,
        only_copies,
        oldest,
    } = tally(leftovers, context, refused);
    if items.is_empty() {
        return None;
    }
    let bytes = items
        .iter()
        .fold(0_u64, |sum, item| sum.saturating_add(item.bytes));
    let count = items.len();
    let mut evidence = vec![
        Evidence::fact(format!("{count} leftovers, {} in all", walk::human(bytes))),
        Evidence::at(
            format!(
                "The oldest is {} old",
                walk::age(context.now.saturating_sub(oldest))
            ),
            oldest,
        ),
        Evidence::fact(format!(
            "The original is beside {with_original} of the {count}"
        )),
    ];
    if only_copies > 0 {
        evidence.push(Evidence::fact(format!(
            "{only_copies} backup copies have no original beside them and may be the only copy"
        )));
    }
    let name = folder.file_name().map_or_else(
        || folder.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    Some(Candidate {
        id: format!("{NAME}:{}", folder.display()),
        source: NAME.to_owned(),
        kind: Kind::Backup,
        title: format!("{count} editor and tool leftovers in {name}"),
        detail: format!(
            "Backup copies, swap files and unfinished downloads in {}.",
            folder.display()
        ),
        bytes,
        risk: if only_copies > 0 {
            Risk::High
        } else {
            Risk::Medium
        },
        confidence: if only_copies > 0 {
            Confidence::Medium
        } else {
            Confidence::High
        },
        evidence,
        items,
    })
}

fn item(leftover: &Leftover, now: i64) -> Item {
    let name = leftover
        .path
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    let beside = if leftover.original {
        ", original beside it"
    } else {
        ""
    };
    Item {
        key: leftover.path.display().to_string(),
        label: format!(
            "{name}: {}, {} old{beside}",
            leftover.sort.label(),
            walk::age(now.saturating_sub(leftover.modified))
        ),
        bytes: leftover.bytes,
        modified: Some(leftover.modified),
        action: Action::Trash {
            path: leftover.path.clone(),
        },
    }
}

/// A backup folder or archive, alone, or why it is not offered.
fn whole_candidate(whole: &Whole, context: &Context) -> Result<Candidate, String> {
    context
        .guard
        .allows_name(&whole.path)
        .map_err(|refusal| refusal.to_string())?;
    if whole.folder && context.guard.shelters(&whole.path) {
        return Err("it holds something that is never taken away".to_owned());
    }
    let measure = reclaim::size::measure(&whole.path).map_err(|error| error.to_string())?;
    let name = whole
        .path
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    let what = if whole.folder { "folder" } else { "archive" };
    let evidence = whole_evidence(&whole.path, &measure, what, context.now);
    Ok(Candidate {
        id: format!("{NAME}:{}", whole.path.display()),
        source: NAME.to_owned(),
        kind: Kind::Backup,
        title: format!("Backup {what} {name}"),
        detail: format!(
            "{} looks like a backup. It is only offered, never chosen for you.",
            whole.path.display()
        ),
        bytes: measure.bytes,
        risk: Risk::High,
        confidence: Confidence::Low,
        evidence,
        items: vec![Item {
            key: whole.path.display().to_string(),
            label: name,
            bytes: measure.bytes,
            modified: Some(measure.newest_change),
            action: Action::Trash {
                path: whole.path.clone(),
            },
        }],
    })
}

fn whole_evidence(
    path: &Path,
    measure: &reclaim::size::Measure,
    what: &str,
    now: i64,
) -> Vec<Evidence> {
    let mut evidence = vec![
        Evidence::fact(format!(
            "{} in {} entries",
            walk::human(measure.bytes),
            measure.entries
        )),
        Evidence::at(
            format!(
                "Last changed {} ago",
                walk::age(now.saturating_sub(measure.newest_change))
            ),
            measure.newest_change,
        ),
        Evidence::fact(format!(
            "Named like a backup {what}; some are kept on purpose"
        )),
    ];
    if let Some(original) = whole_original(path) {
        evidence.push(Evidence::fact(format!(
            "{} is beside it",
            original.display()
        )));
    }
    if measure.truncated {
        evidence.push(Evidence::fact(
            "Too large to measure whole: the size is a floor",
        ));
    }
    evidence
}

/// What a backup folder seems to be a backup of, when that is beside it:
/// `nvim` for `nvim.bak` or `nvim.bak.1700000000`, `notes` for
/// `notes-backup`.
fn whole_original(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_string_lossy().into_owned();
    let lower = name.to_ascii_lowercase();
    let cut = [".bak", ".old", ".backup", "-backup", "_backup", " backup"]
        .iter()
        .filter_map(|mark| lower.find(mark))
        .min()?;
    let stem = name.get(..cut)?;
    let original = path.with_file_name(stem);
    (!stem.is_empty() && original.exists()).then_some(original)
}

/// Every path some process has open that names a swap file, as far as
/// `/proc` lets this user see.
fn open_files(proc_root: &Path) -> HashSet<PathBuf> {
    let mut open = HashSet::new();
    let Ok(processes) = std::fs::read_dir(proc_root) else {
        return open;
    };
    for process in processes.flatten().take(MAX_PROCESSES) {
        let is_pid = process
            .file_name()
            .to_string_lossy()
            .bytes()
            .all(|byte| byte.is_ascii_digit());
        if !is_pid {
            continue;
        }
        let Ok(fds) = std::fs::read_dir(process.path().join("fd")) else {
            continue;
        };
        for fd in fds.flatten().take(MAX_OPEN_FILES) {
            let Ok(target) = std::fs::read_link(fd.path()) else {
                continue;
            };
            let swap = target
                .extension()
                .is_some_and(|extension| extension == "swp" || extension == "swo");
            if swap {
                open.insert(target);
            }
        }
    }
    open
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 2_000_000_000;

    fn setup() -> (tempfile::TempDir, Context, BackupsConfig) {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let context = Context::under(&home, NOW).unwrap();
        let proc_root = dir.path().join("proc");
        std::fs::create_dir_all(&proc_root).unwrap();
        let config = BackupsConfig {
            proc_root,
            ..BackupsConfig::default()
        };
        (dir, context, config)
    }

    fn write(context: &Context, name: &str) -> PathBuf {
        let path = context.home.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"leftover").unwrap();
        path
    }

    #[test]
    fn names_say_what_a_leftover_is_and_what_it_was_made_from() {
        assert_eq!(Sort::of("a.txt.bak"), Some(Sort::Copy));
        assert_eq!(Sort::of("a.txt~"), Some(Sort::Copy));
        assert_eq!(Sort::of(".a.txt.swp"), Some(Sort::Swap));
        assert_eq!(Sort::of(".#a.txt"), Some(Sort::Lock));
        assert_eq!(Sort::of("x.iso.crdownload"), Some(Sort::Partial));
        assert_eq!(Sort::of("notes.txt"), None);
        assert_eq!(Sort::of(".bak"), None);
        assert_eq!(original_name("a.txt.bak").as_deref(), Some("a.txt"));
        assert_eq!(original_name(".a.txt.swp").as_deref(), Some("a.txt"));
        assert_eq!(original_name("#a.txt#").as_deref(), Some("a.txt"));
        assert_eq!(original_name("a.txt~").as_deref(), Some("a.txt"));
        assert!(backup_named("before-agent-sync-2026", true));
        assert!(backup_named("nvim.bak.1700000000", true));
        assert!(backup_named("photos-backup.tar.gz", false));
        assert!(!backup_named("backup-notes.txt", false));
    }

    #[test]
    fn leftovers_are_grouped_per_project_and_say_whether_the_original_is_there() {
        let (_dir, context, config) = setup();
        write(&context, "code/app/Cargo.toml");
        write(&context, "code/app/src/main.rs");
        write(&context, "code/app/src/main.rs.orig");
        write(&context, "code/app/src/lib.rs.rej");
        write(&context, "Documents/letter.txt.bak");
        write(&context, "Documents/plain.txt");
        let findings = Backups::new(config).scan(&context);
        assert_eq!(findings.candidates.len(), 2, "{findings:?}");
        let app = findings
            .candidates
            .iter()
            .find(|candidate| {
                candidate.id == format!("{NAME}:{}", context.home.join("code/app").display())
            })
            .unwrap();
        assert_eq!(app.items.len(), 2);
        assert_eq!(app.kind, Kind::Backup);
        assert!(
            app.items
                .iter()
                .any(|item| item.label.contains("original beside it"))
        );
        let letter = findings
            .candidates
            .iter()
            .find(|candidate| candidate.id.ends_with("Documents"))
            .unwrap();
        assert_eq!(letter.risk, Risk::High);
        assert!(
            letter
                .evidence
                .iter()
                .any(|fact| fact.fact.contains("only copy"))
        );
    }

    #[test]
    fn backup_folders_are_offered_alone_and_never_entered() {
        let (_dir, context, config) = setup();
        write(&context, "Documents/Archive/before-agent-sync-1/a.txt.bak");
        write(&context, ".config/nvim/init.lua");
        write(&context, ".config/nvim.bak.1700000000/init.lua");
        let findings = Backups::new(config).scan(&context);
        assert_eq!(findings.candidates.len(), 2, "{findings:?}");
        for candidate in &findings.candidates {
            assert_eq!(
                (candidate.risk, candidate.confidence),
                (Risk::High, Confidence::Low)
            );
            assert_eq!(candidate.items.len(), 1);
        }
        let nvim = findings
            .candidates
            .iter()
            .find(|candidate| candidate.id.contains("nvim.bak"))
            .unwrap();
        assert!(
            nvim.evidence
                .iter()
                .any(|fact| fact.fact.ends_with("is beside it"))
        );
    }

    #[test]
    fn young_temporary_files_and_open_swap_files_are_left_alone() {
        let (_dir, context, config) = setup();
        write(&context, "work/fresh.tmp");
        write(&context, "work/download.part");
        let swap = write(&context, "work/.notes.txt.swp");
        let fd = config.proc_root.join("4242/fd");
        std::fs::create_dir_all(&fd).unwrap();
        std::os::unix::fs::symlink(&swap, fd.join("3")).unwrap();
        // The files were written just now; the context's now is far ahead,
        // so make a second context at the files' own time.
        let mtime = std::fs::metadata(&swap).unwrap().mtime();
        let young = Context::under(&context.home, mtime).unwrap();
        let findings = Backups::new(config.clone()).scan(&young);
        assert!(findings.candidates.is_empty(), "{findings:?}");
        assert_eq!(findings.refused.len(), 1);
        std::fs::remove_file(fd.join("3")).unwrap();
        let findings = Backups::new(config).scan(&young);
        assert_eq!(findings.candidates.len(), 1);
    }
}
