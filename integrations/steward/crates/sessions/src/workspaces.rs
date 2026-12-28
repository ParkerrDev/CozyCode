//! The working copies agents made: worktrees and scratch folders.
//!
//! They are found where each agent makes them (`~/.codex/worktrees/<n>/<repo>`,
//! `~/.t3/worktrees`, `~/.t3/scratch/<task>`, `~/.grok/worktrees.db`,
//! `.claude/worktrees` in a repository) and in the worktree lists of the
//! person's repositories, where an entry points into an agent's folder. Each
//! is measured, tied to the conversations that worked in it, and checked for
//! anything removing it would lose: uncommitted or untracked files, commits on
//! no remote, stash entries, and processes still using it.

use crate::git::{self, GitState};
use crate::model::{Conversation, Options};
use crate::procs::{self, Process};
use crate::util;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The most workspaces looked at.
const MAX_WORKSPACES: usize = 5_000;
/// The most processes named in a refusal.
const MAX_NAMED: usize = 5;

/// What sort of working copy it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkspaceKind {
    /// A linked worktree of another repository: removed with
    /// `git worktree remove`.
    GitWorktree,
    /// A repository of its own.
    GitRepository,
    /// A folder git knows nothing about.
    Folder,
}

/// One agent's working copy.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Workspace {
    pub path: PathBuf,
    /// The agent that made it: `codex`, `t3-code`, `claude-code`, `grok`.
    pub agent: String,
    pub kind: WorkspaceKind,
    /// Bytes on disk.
    pub bytes: u64,
    /// Whether measuring stopped at a bound, so `bytes` is a floor.
    pub partial: bool,
    /// The newest change to anything in it, in seconds since the epoch.
    pub last_change: i64,
    /// The conversations that worked in it, as `<tool>:<id>`.
    pub conversations: Vec<String>,
    /// What git says, for a git working copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<GitState>,
    /// What removing it would lose, in words. Empty when nothing.
    pub lost: Vec<String>,
    /// Processes using it: their folder is in it or they hold a file in it.
    pub in_use: Vec<String>,
    /// Whether it changed within the idle days the options set, so it may
    /// still be worked in.
    pub recent: bool,
}

impl Workspace {
    /// Whether it may be offered: nothing would be lost, nothing uses it and
    /// it has not changed recently.
    #[must_use]
    pub fn removable(&self) -> bool {
        self.lost.is_empty() && self.in_use.is_empty() && !self.recent
    }

    /// Why it is not offered, in words; empty when it is.
    #[must_use]
    pub fn reasons(&self) -> Vec<String> {
        let mut out = self.lost.clone();
        if !self.in_use.is_empty() {
            out.push(format!("in use by {}", self.in_use.join(", ")));
        }
        if self.recent {
            out.push("it changed recently, so it may still be worked in".to_owned());
        }
        out
    }
}

/// Where each agent keeps its own things, for telling whether a worktree
/// list entry is an agent's.
fn agent_roots(home: &Path) -> Vec<(PathBuf, &'static str)> {
    vec![
        (home.join(".codex"), "codex"),
        (home.join(".t3"), "t3-code"),
        (home.join(".claude"), "claude-code"),
        (home.join(".grok"), "grok"),
        (home.join(".cursor"), "cursor"),
    ]
}

/// The agent a path belongs to, if it is in an agent's folder.
fn agent_of(home: &Path, path: &Path) -> Option<&'static str> {
    if path.to_string_lossy().contains("/.claude/worktrees/") {
        return Some("claude-code");
    }
    agent_roots(home)
        .into_iter()
        .find(|(root, _)| path.starts_with(root))
        .map(|(_, agent)| agent)
}

/// Every agent working copy on the machine, by path.
#[must_use]
pub fn discover(home: &Path, repos: &[PathBuf]) -> BTreeMap<PathBuf, &'static str> {
    let mut found: BTreeMap<PathBuf, &'static str> = BTreeMap::new();
    for group in util::folders(&home.join(".codex/worktrees"), MAX_WORKSPACES) {
        for tree in util::folders(&group, MAX_WORKSPACES) {
            found.insert(tree, "codex");
        }
    }
    for tree in util::folders(&home.join(".t3/worktrees"), MAX_WORKSPACES) {
        let inner: Vec<PathBuf> = util::folders(&tree, MAX_WORKSPACES)
            .into_iter()
            .filter(|child| child.join(".git").exists())
            .collect();
        if tree.join(".git").exists() || inner.is_empty() {
            found.insert(tree, "t3-code");
        } else {
            found.extend(inner.into_iter().map(|child| (child, "t3-code")));
        }
    }
    for scratch in util::folders(&home.join(".t3/scratch"), MAX_WORKSPACES) {
        found.insert(scratch, "t3-code");
    }
    for tree in grok_worktrees(home) {
        found.insert(tree, "grok");
    }
    for repo in repos {
        for tree in util::folders(&repo.join(".claude/worktrees"), MAX_WORKSPACES) {
            found.insert(tree, "claude-code");
        }
        for tree in git::worktrees(repo) {
            if let Some(agent) = agent_of(home, &tree).filter(|_| tree.is_dir()) {
                found.entry(tree).or_insert(agent);
            }
        }
    }
    while found.len() > MAX_WORKSPACES {
        found.pop_last();
    }
    found
}

fn grok_worktrees(home: &Path) -> Vec<PathBuf> {
    let path = home.join(".grok/worktrees.db");
    if !path.is_file() {
        return Vec::new();
    }
    let Ok(db) = crate::db::open(&path) else {
        return Vec::new();
    };
    let Ok(mut statement) = db
        .conn
        .prepare("SELECT path FROM worktrees WHERE status = 'alive' LIMIT ?1")
    else {
        return Vec::new();
    };
    statement
        .query_map([5_000_i64], |row| row.get::<_, String>(0))
        .map(|rows| {
            rows.flatten()
                .map(PathBuf::from)
                .filter(|path| path.is_dir())
                .collect()
        })
        .unwrap_or_default()
}

/// What a workspace scan needs besides the paths.
pub struct Inputs<'a> {
    pub home: &'a Path,
    pub now: i64,
    pub options: &'a Options,
    pub conversations: &'a [Conversation],
    pub processes: &'a [Process],
}

/// Measures and checks every workspace.
#[must_use]
pub fn workspaces(inputs: &Inputs<'_>, repos: &[PathBuf]) -> Vec<Workspace> {
    let t3 = crate::stores::t3::worktrees(&inputs.home.join(".t3"));
    discover(inputs.home, repos)
        .into_iter()
        .map(|(path, agent)| examine(inputs, &t3, path, agent))
        .collect()
}

fn examine(inputs: &Inputs<'_>, t3: &[(String, String)], path: PathBuf, agent: &str) -> Workspace {
    let measure = reclaim::size::measure(&path).unwrap_or_default();
    let mut workspace = Workspace {
        kind: WorkspaceKind::Folder,
        agent: agent.to_owned(),
        bytes: measure.bytes,
        partial: measure.truncated,
        last_change: measure.newest_change,
        conversations: linked_conversations(inputs.conversations, t3, &path),
        git: None,
        lost: Vec::new(),
        recent: false,
        in_use: inputs
            .processes
            .iter()
            .filter(|process| process.uses(&path))
            .take(MAX_NAMED)
            .map(Process::label)
            .collect(),
        path,
    };
    if measure.unreadable {
        workspace
            .lost
            .push("some of it could not be read, so what is in it is not known".to_owned());
    }
    if workspace.path.join(".git").exists() {
        match git::state(&workspace.path) {
            Ok(state) => {
                workspace.kind = if state.linked {
                    WorkspaceKind::GitWorktree
                } else {
                    WorkspaceKind::GitRepository
                };
                workspace.lost.extend(state.losses());
                workspace.git = Some(state);
            }
            Err(why) => workspace
                .lost
                .push(format!("its git state could not be read: {why}")),
        }
    }
    let idle = inputs.now.saturating_sub(workspace.last_change) / 86_400;
    workspace.recent = idle < inputs.options.workspace_idle_days;
    workspace
}

fn linked_conversations(
    conversations: &[Conversation],
    t3: &[(String, String)],
    path: &Path,
) -> Vec<String> {
    let mut keys: Vec<String> = conversations
        .iter()
        .filter(|conversation| {
            conversation
                .project
                .as_deref()
                .is_some_and(|project| Path::new(project).starts_with(path))
        })
        .map(Conversation::key)
        .collect();
    keys.extend(
        t3.iter()
            .filter(|(folder, _)| Path::new(folder).starts_with(path))
            .map(|(_, id)| format!("{}:{id}", crate::model::Tool::T3Code.as_str())),
    );
    keys.sort();
    keys.dedup();
    keys
}

/// The processes to check workspaces against: everyone's, with open files.
#[must_use]
pub fn processes() -> Vec<Process> {
    procs::snapshot(Path::new("/proc"), true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs<'a>(home: &'a Path, options: &'a Options, processes: &'a [Process]) -> Inputs<'a> {
        Inputs {
            home,
            now: jiff::Timestamp::now()
                .as_second()
                .saturating_add(30 * 86_400),
            options,
            conversations: &[],
            processes,
        }
    }

    #[test]
    fn clean_worktrees_are_removable_and_dirty_ones_say_why() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let repo_dir = home.join("Dev");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let (main, tree) = git::tests::repo_with_worktree(&repo_dir);
        let codex_tree = home.join(".codex/worktrees/ab12/main");
        std::fs::create_dir_all(&codex_tree).unwrap();
        std::fs::write(codex_tree.join("notes"), "n").unwrap();
        let claude_tree = main.join(".claude/worktrees/feature");
        git::tests::run(
            &main,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feature",
                claude_tree.to_str().unwrap(),
            ],
        );
        std::fs::write(claude_tree.join("loose"), "x").unwrap();

        let options = Options::default();
        let found = workspaces(&inputs(home, &options, &[]), std::slice::from_ref(&main));
        let paths: Vec<&Path> = found.iter().map(|w| w.path.as_path()).collect();
        assert!(paths.contains(&codex_tree.as_path()), "{paths:?}");
        assert!(paths.contains(&claude_tree.as_path()));
        assert!(!paths.contains(&tree.as_path()), "not in an agent folder");
        let codex = found.iter().find(|w| w.path == codex_tree).unwrap();
        assert_eq!(codex.kind, WorkspaceKind::Folder);
        assert!(codex.removable(), "{:?}", codex.lost);
        let claude = found.iter().find(|w| w.path == claude_tree).unwrap();
        assert_eq!(claude.kind, WorkspaceKind::GitWorktree);
        assert_eq!(claude.lost, ["1 untracked file"]);

        let user = Process {
            pid: 9,
            name: "codex".into(),
            cwd: Some(codex_tree.clone()),
            open: vec![],
        };
        let busy = workspaces(&inputs(home, &options, std::slice::from_ref(&user)), &[]);
        let codex = busy.iter().find(|w| w.path == codex_tree).unwrap();
        assert_eq!(codex.in_use, ["codex (9)"]);
        assert!(!codex.removable());
    }
}
