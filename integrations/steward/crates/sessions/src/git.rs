//! A working copy's git state: what removing it would lose.
//!
//! git is run without a shell, with `--no-optional-locks` (so `status` does
//! not rewrite the index) and no prompts, and only to read.

use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The most `status` entries counted.
const MAX_ENTRIES: usize = 1_000_000;

/// What git says about a working copy.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct GitState {
    /// The branch checked out, or none when the head is detached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Whether it is a linked worktree of another repository.
    pub linked: bool,
    /// The repository it belongs to: its own folder, or the main worktree's.
    pub main_repo: PathBuf,
    /// Tracked files changed and not committed.
    pub changed: u64,
    /// Files git does not track and does not ignore.
    pub untracked: u64,
    /// Commits reachable from here that no remote branch has (and, for a
    /// linked worktree, no other branch of the main repository).
    pub unpushed: u64,
    /// Stash entries made here.
    pub stashes: u64,
}

impl GitState {
    /// What removing it would lose, in words; empty when nothing.
    #[must_use]
    pub fn losses(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut say = |count: u64, one: &str, many: &str| {
            if count == 1 {
                out.push(format!("1 {one}"));
            } else if count > 1 {
                out.push(format!("{count} {many}"));
            }
        };
        say(self.changed, "changed file", "changed files");
        say(self.untracked, "untracked file", "untracked files");
        let where_else = if self.linked {
            "on any remote or other branch"
        } else {
            "on any remote"
        };
        say(
            self.unpushed,
            &format!("commit not {where_else}"),
            &format!("commits not {where_else}"),
        );
        say(self.stashes, "stash entry", "stash entries");
        out
    }
}

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|error| format!("git could not be run: {error}"))?;
    if !output.status.success() {
        let why = String::from_utf8_lossy(&output.stderr);
        return Err(crate::util::one_line(&why, 160));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn absolute(base: &Path, text: &str) -> PathBuf {
    let path = PathBuf::from(text.trim());
    if path.is_absolute() {
        path
    } else {
        base.join(path)
    }
}

/// The git state of the working copy at `path`.
///
/// # Errors
/// When git cannot be run there or does not answer.
pub fn state(path: &Path) -> Result<GitState, String> {
    let dirs = git(
        path,
        &["rev-parse", "--absolute-git-dir", "--git-common-dir"],
    )?;
    let mut lines = dirs.lines();
    let own = absolute(path, lines.next().unwrap_or_default());
    let common = absolute(path, lines.next().unwrap_or_default());
    let own = own.canonicalize().unwrap_or(own);
    let common = common.canonicalize().unwrap_or(common);
    let linked = own != common;
    let main_repo = if common.file_name().is_some_and(|name| name == ".git") {
        common
            .parent()
            .map_or_else(|| common.clone(), Path::to_path_buf)
    } else {
        common.clone()
    };
    let branch = git(path, &["symbolic-ref", "--quiet", "--short", "HEAD"])
        .ok()
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty());
    let (changed, untracked) = status(path)?;
    let unpushed = unpushed(path, linked, branch.as_deref())?;
    let stashes = stashes(path, linked, branch.as_deref());
    Ok(GitState {
        branch,
        linked,
        main_repo: if linked {
            main_repo
        } else {
            path.to_path_buf()
        },
        changed,
        untracked,
        unpushed,
        stashes,
    })
}

fn status(path: &Path) -> Result<(u64, u64), String> {
    let text = git(
        path,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    )?;
    let (mut changed, mut untracked) = (0_u64, 0_u64);
    let mut fields = text
        .split('\0')
        .filter(|field| !field.is_empty())
        .take(MAX_ENTRIES);
    while let Some(field) = fields.next() {
        let code = field.get(..2).unwrap_or_default();
        if code == "??" {
            untracked = untracked.saturating_add(1);
        } else {
            changed = changed.saturating_add(1);
            if code.contains('R') || code.contains('C') {
                fields.next();
            }
        }
    }
    Ok((changed, untracked))
}

fn unpushed(path: &Path, linked: bool, branch: Option<&str>) -> Result<u64, String> {
    if git(path, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_err() {
        return Ok(0);
    }
    let exclude = branch.map(|branch| format!("--exclude={branch}"));
    let mut args: Vec<&str> = vec!["rev-list", "--count", "HEAD"];
    if linked {
        args.push("--not");
        if let Some(exclude) = &exclude {
            args.push(exclude);
        }
        args.extend(["--branches", "--remotes"]);
    } else {
        args.extend(["--branches", "--not", "--remotes"]);
    }
    let text = git(path, &args)?;
    text.trim()
        .parse::<u64>()
        .map_err(|error| format!("git rev-list: {error}"))
}

fn stashes(path: &Path, linked: bool, branch: Option<&str>) -> u64 {
    let Ok(text) = git(path, &["stash", "list"]) else {
        return 0;
    };
    let mine = |line: &&str| match (linked, branch) {
        (false, _) => true,
        (true, Some(branch)) => {
            line.contains(&format!("On {branch}:")) || line.contains(&format!("WIP on {branch}:"))
        }
        (true, None) => false,
    };
    text.lines().take(MAX_ENTRIES).filter(mine).count() as u64
}

/// The working copies `git worktree list` names for the repository at
/// `repo`.
#[must_use]
pub fn worktrees(repo: &Path) -> Vec<PathBuf> {
    let Ok(text) = git(repo, &["worktree", "list", "--porcelain"]) else {
        return Vec::new();
    };
    text.lines()
        .take(MAX_ENTRIES)
        .filter_map(|line| line.strip_prefix("worktree "))
        .map(PathBuf::from)
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Runs git in a test repository, failing the test if it fails.
    pub fn run(dir: &Path, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    /// A repository with one commit, a bare remote that has it, and a linked
    /// worktree on a new branch.
    pub fn repo_with_worktree(dir: &Path) -> (PathBuf, PathBuf) {
        let remote = dir.join("remote.git");
        let main = dir.join("main");
        std::fs::create_dir_all(&main).unwrap();
        run(dir, &["init", "-q", "--bare", remote.to_str().unwrap()]);
        run(&main, &["init", "-q", "-b", "master"]);
        std::fs::write(main.join("a"), "a").unwrap();
        run(&main, &["add", "a"]);
        run(&main, &["commit", "-q", "-m", "a"]);
        run(
            &main,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        run(&main, &["push", "-q", "origin", "master"]);
        let tree = dir.join("agent/tree");
        run(
            &main,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "work",
                tree.to_str().unwrap(),
            ],
        );
        (main, tree)
    }

    #[test]
    fn a_clean_worktree_loses_nothing_and_a_busy_one_says_what() {
        let dir = tempfile::tempdir().unwrap();
        let (main, tree) = repo_with_worktree(dir.path());
        let clean = state(&tree).unwrap();
        assert!(clean.linked);
        assert_eq!(clean.main_repo, main.canonicalize().unwrap());
        assert_eq!(clean.branch.as_deref(), Some("work"));
        assert!(clean.losses().is_empty(), "{clean:?}");
        assert_eq!(worktrees(&main).len(), 2);

        std::fs::write(tree.join("a"), "changed").unwrap();
        std::fs::write(tree.join("new"), "n").unwrap();
        std::fs::write(tree.join("b"), "b").unwrap();
        run(&tree, &["add", "b"]);
        run(&tree, &["commit", "-q", "-m", "b"]);
        let busy = state(&tree).unwrap();
        assert_eq!(
            busy.losses(),
            [
                "1 changed file",
                "1 untracked file",
                "1 commit not on any remote or other branch"
            ]
        );

        let alone = state(&main).unwrap();
        assert!(!alone.linked);
        assert_eq!(alone.unpushed, 1, "the commit on work is on no remote");
    }
}
