//! The `caches.project` scanner: build and dependency folders inside quiet
//! projects, one candidate per project with its caches as items.
//!
//! A folder is offered only when a rule names it, Git ignores it, it holds
//! no tracked file and no Git repository at any depth, nothing a
//! `refuse_inside` entry protects, it is a real folder (not a link) inside its
//! project, the guard allows it, no running process uses it, and its project
//! has been quiet for `quiet_hours`.

use crate::activity::{self, Agents};
use crate::discover::{self, MiseDirs};
use crate::git;
use crate::procs::{self, Snapshot};
use crate::rules::{Rules, is_pattern, name_matches};
use crate::tree;
use reclaim::{
    Action, Candidate, Confidence, Context, Evidence, Findings, Item, Kind, Refused, Risk,
};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The scanner's name, the `source` of its candidates and their id prefix.
pub const NAME: &str = "caches.project";
/// The most projects one scan looks at.
const MAX_PROJECTS: usize = 10_000;
/// The most folders one project walk looks at.
const MAX_FOLDERS: usize = 500_000;
/// The deepest one project walk goes.
const MAX_DEPTH: usize = 32;
/// The most entries read to match a project file pattern such as `*.csproj`.
const MAX_MARKER_ENTRIES: usize = 10_000;

/// Finds project caches. See the module documentation for the checks.
#[derive(Debug, Clone)]
pub struct ProjectScanner {
    /// The rules in force.
    pub rules: Rules,
    /// Folders to search for Git repositories, such as `~/Dev`. A folder
    /// that is itself in a Git work tree is one project.
    pub roots: Vec<PathBuf>,
    /// Whether the projects mise has recorded are scanned too.
    pub use_mise: bool,
    /// mise's folders; `None` takes them from the environment and context.
    pub mise: Option<MiseDirs>,
    /// Where the processes are read from: `/proc`.
    pub proc_root: PathBuf,
    /// Claude Code's projects folder; `None` is `$CLAUDE_CONFIG_DIR/projects`
    /// or `~/.claude/projects`.
    pub claude_projects: Option<PathBuf>,
    /// Codex's sessions folder; `None` is `$CODEX_HOME/sessions` or
    /// `~/.codex/sessions`.
    pub codex_sessions: Option<PathBuf>,
}

impl ProjectScanner {
    /// A scanner over `roots` and mise's projects, reading `/proc`.
    #[must_use]
    pub fn new(rules: Rules, roots: Vec<PathBuf>) -> Self {
        Self {
            rules,
            roots,
            use_mise: true,
            mise: None,
            proc_root: PathBuf::from("/proc"),
            claude_projects: None,
            codex_sessions: None,
        }
    }

    /// The search roots steward suggests when the person names none:
    /// `~/Dev`, `~/Work`, `~/Projects` and `~/code`.
    #[must_use]
    pub fn default_roots(home: &Path) -> Vec<PathBuf> {
        ["Dev", "Work", "Projects", "code"]
            .iter()
            .map(|name| home.join(name))
            .collect()
    }

    fn agents(&self, context: &Context) -> Agents {
        let env = |name: &str| {
            std::env::var_os(name)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        };
        let claude = self.claude_projects.clone().unwrap_or_else(|| {
            env("CLAUDE_CONFIG_DIR")
                .unwrap_or_else(|| context.home.join(".claude"))
                .join("projects")
        });
        let codex = self.codex_sessions.clone().unwrap_or_else(|| {
            env("CODEX_HOME")
                .unwrap_or_else(|| context.home.join(".codex"))
                .join("sessions")
        });
        Agents::read(&claude, &codex)
    }

    /// Every project to scan, each canonical, none inside another.
    fn projects(&self, context: &Context, findings: &mut Findings) -> Vec<PathBuf> {
        let mut projects = Vec::new();
        if self.use_mise {
            let dirs = self
                .mise
                .clone()
                .unwrap_or_else(|| MiseDirs::for_context(context));
            let mise = discover::mise_projects(&dirs);
            if mise.broken > 0 {
                findings.notes.push(format!(
                    "{} of mise's tracked configs point at a config that is gone",
                    mise.broken
                ));
            }
            for root in mise.roots {
                match std::fs::canonicalize(&root) {
                    Ok(real) if git::work_tree(&real).is_ok() => projects.push(real),
                    Ok(_) => refuse(findings, &root, "not in a Git work tree"),
                    Err(_) => {}
                }
            }
        }
        for root in &self.roots {
            let Ok(real) = std::fs::canonicalize(root) else {
                findings
                    .notes
                    .push(format!("{} is not there", root.display()));
                continue;
            };
            if git::work_tree(&real).is_ok() {
                projects.push(real);
                continue;
            }
            let found = discover::repositories(&real, &self.rules);
            if found.is_empty() {
                refuse(
                    findings,
                    root,
                    "not in a Git work tree, and holds no Git repository",
                );
            }
            projects.extend(found);
        }
        let mut projects = discover::drop_nested(projects);
        projects.truncate(MAX_PROJECTS);
        projects
    }
}

fn refuse(findings: &mut Findings, what: &Path, why: &str) {
    findings.refused.push(Refused {
        what: what.display().to_string(),
        why: why.to_owned(),
    });
}

impl reclaim::Scanner for ProjectScanner {
    fn name(&self) -> &'static str {
        NAME
    }

    fn scan(&self, context: &Context) -> Findings {
        let mut findings = Findings::default();
        let projects = self.projects(context, &mut findings);
        let snapshot = match Snapshot::read(&self.proc_root, std::process::id()) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                for project in &projects {
                    refuse(
                        &mut findings,
                        project,
                        &format!("cannot tell what is in use: {error}"),
                    );
                }
                return findings;
            }
        };
        let agents = self.agents(context);
        let scan = ProjectScan {
            rules: &self.rules,
            context,
            snapshot: &snapshot,
            agents: &agents,
        };
        for project in &projects {
            if let Some(candidate) = scan.project(project, &mut findings) {
                findings.candidates.push(candidate);
            }
        }
        findings
    }
}

/// What every project in one scan shares.
struct ProjectScan<'a> {
    rules: &'a Rules,
    context: &'a Context,
    snapshot: &'a Snapshot,
    agents: &'a Agents,
}

/// A folder a rule matched.
#[derive(Debug, Clone)]
struct Found {
    path: PathBuf,
    /// The matched name, the key for `refuse_inside`.
    key: String,
    /// The rule in words.
    rule: String,
    /// The repository to ask Git in: the innermost one holding it.
    repo: PathBuf,
}

impl ProjectScan<'_> {
    fn project(&self, project: &Path, findings: &mut Findings) -> Option<Candidate> {
        let tree = match git::work_tree(project) {
            Ok(tree) => tree,
            Err(error) => {
                refuse(
                    findings,
                    project,
                    &format!("not in a Git work tree: {error}"),
                );
                return None;
            }
        };
        let activity = activity::newer(
            activity::git_activity(&tree.head_files),
            self.agents.newest(project),
        );
        let quiet = self.rules.quiet_seconds();
        let Some(activity) = activity else {
            refuse(findings, project, "active: no known last activity");
            return None;
        };
        let idle = self.context.now.saturating_sub(activity.at);
        if idle < quiet {
            let why = format!(
                "active: last activity {} ago, in {}; quiet_hours is {}",
                duration(idle),
                activity.source.as_str(),
                self.rules.quiet_hours
            );
            refuse(findings, project, &why);
            return None;
        }
        let (found, truncated) = walk(project, self.rules);
        if truncated {
            findings.notes.push(format!(
                "{} is too large to walk whole; some caches may be missing",
                project.display()
            ));
        }
        let kept = Self::git_checked(found, findings);
        let items = self.items(project, kept, findings);
        if items.is_empty() {
            return None;
        }
        Some(candidate(project, items, activity))
    }

    /// The folders Git ignores and that hold no tracked file.
    fn git_checked(found: Vec<Found>, findings: &mut Findings) -> Vec<Found> {
        let mut by_repo: BTreeMap<PathBuf, Vec<Found>> = BTreeMap::new();
        for one in found {
            by_repo.entry(one.repo.clone()).or_default().push(one);
        }
        let mut kept = Vec::new();
        for (repo, group) in by_repo {
            let paths: Vec<PathBuf> = group.iter().map(|one| one.path.clone()).collect();
            match git::ignored_untracked(&repo, &paths) {
                Ok(ignored) => {
                    kept.extend(group.into_iter().filter(|one| ignored.contains(&one.path)));
                }
                Err(error) => {
                    for one in &group {
                        refuse(findings, &one.path, &format!("cannot ask Git: {error}"));
                    }
                }
            }
        }
        kept
    }

    fn items(&self, project: &Path, found: Vec<Found>, findings: &mut Findings) -> Vec<Item> {
        let mut checked = Vec::new();
        for one in found {
            match self.refusal(project, &one) {
                Some(why) => refuse(findings, &one.path, &why),
                None => checked.push(one),
            }
        }
        let paths: Vec<PathBuf> = checked.iter().map(|one| one.path.clone()).collect();
        let used = self.snapshot.find(&paths);
        let mut items = Vec::new();
        for one in checked {
            if let Some(uses) = used.get(&one.path) {
                refuse(findings, &one.path, &procs::reason(&one.path, uses));
                continue;
            }
            match reclaim::size::measure(&one.path) {
                Ok(measure) => items.push(item(project, &one, &measure)),
                Err(error) => refuse(findings, &one.path, &format!("cannot measure: {error}")),
            }
        }
        items.sort_by(|a, b| a.key.cmp(&b.key));
        items
    }

    /// Why one matched folder is not offered, or `None`.
    fn refusal(&self, project: &Path, one: &Found) -> Option<String> {
        if let Err(refusal) = self.context.guard.allows_name(&one.path) {
            return Some(refusal.to_string());
        }
        match std::fs::symlink_metadata(&one.path) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Some("is a symbolic link".to_owned());
            }
            Ok(meta) if !meta.is_dir() => return Some("is not a folder".to_owned()),
            Ok(_) => {}
            Err(error) => return Some(format!("cannot look at it: {error}")),
        }
        let parent = one
            .path
            .parent()
            .and_then(|parent| std::fs::canonicalize(parent).ok());
        if !parent.is_some_and(|parent| parent.starts_with(project)) {
            return Some("is not inside its project".to_owned());
        }
        if let Some(why) = self
            .rules
            .refuse_inside
            .get(&one.key)
            .and_then(|patterns| tree::inside_refusal(&one.path, patterns))
        {
            return Some(why);
        }
        tree::refusal(&one.path, tree::Look::default())
    }
}

fn item(project: &Path, one: &Found, measure: &reclaim::size::Measure) -> Item {
    let key = one.path.strip_prefix(project).map_or_else(
        |_| one.path.display().to_string(),
        |rel| rel.display().to_string(),
    );
    Item {
        label: format!("{key} ({})", one.rule),
        key,
        bytes: measure.bytes,
        modified: Some(measure.newest_change),
        action: Action::Delete {
            path: one.path.clone(),
        },
    }
}

fn candidate(project: &Path, items: Vec<Item>, activity: activity::Activity) -> Candidate {
    let name = project.file_name().map_or_else(
        || project.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let bytes = items
        .iter()
        .fold(0_u64, |sum, item| sum.saturating_add(item.bytes));
    let count = items.len();
    let folders = if count == 1 { "folder" } else { "folders" };
    Candidate {
        id: format!("{NAME}:{}", project.display()),
        source: NAME.to_owned(),
        kind: Kind::ProjectCache,
        title: format!("Caches in {name}"),
        detail: format!(
            "{count} build and dependency {folders} in {}",
            project.display()
        ),
        bytes,
        risk: Risk::Low,
        confidence: Confidence::High,
        evidence: vec![
            Evidence::at(
                format!("Last activity was in {}", activity.source.as_str()),
                activity.at,
            ),
            Evidence::fact(
                "Each folder is ignored by Git and holds no tracked file and no Git repository",
            ),
            Evidence::fact("No running process uses any of them"),
            Evidence::fact("Each is made again by the next build or install"),
        ],
        items,
    }
}

/// Seconds as hours or days, for a reason.
fn duration(seconds: i64) -> String {
    let hours = seconds.max(0).checked_div(3_600).unwrap_or(0);
    if hours == 1 {
        return "1 hour".to_owned();
    }
    if hours < 48 {
        return format!("{hours} hours");
    }
    format!("{} days", hours.checked_div(24).unwrap_or(0))
}

/// The folders under `project` a rule matches, without entering a match, a
/// link or a folder the rules skip, each with the innermost repository that
/// holds it. The flag says the walk stopped at a bound.
fn walk(project: &Path, rules: &Rules) -> (Vec<Found>, bool) {
    let mut found = Vec::new();
    let mut pending: Vec<(PathBuf, String, usize, PathBuf)> = vec![(
        project.to_path_buf(),
        String::new(),
        0,
        project.to_path_buf(),
    )];
    for _ in 0..MAX_FOLDERS {
        let Some((folder, rel, depth, repo)) = pending.pop() else {
            return (found, false);
        };
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let child_rel = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            let path = entry.path();
            let has = |dir: &str, marker: &str| has_entry(&project.join(dir), marker);
            if let Some((key, rule)) = rules.matches(&child_rel, has) {
                found.push(Found {
                    path,
                    key,
                    rule,
                    repo: repo.clone(),
                });
                continue;
            }
            if rules.skip.contains(&name) || depth >= MAX_DEPTH {
                continue;
            }
            let inner = if std::fs::symlink_metadata(path.join(".git")).is_ok() {
                path.clone()
            } else {
                repo.clone()
            };
            pending.push((path, child_rel, depth.saturating_add(1), inner));
        }
    }
    (found, !pending.is_empty())
}

/// Whether `dir` holds an entry named `marker`, or matching it.
fn has_entry(dir: &Path, marker: &str) -> bool {
    if !is_pattern(marker) {
        return std::fs::symlink_metadata(dir.join(marker)).is_ok();
    }
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries
            .take(MAX_MARKER_ENTRIES)
            .flatten()
            .any(|entry| name_matches(marker, &entry.file_name().to_string_lossy()))
    })
}

#[cfg(test)]
mod tests;
