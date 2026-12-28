//! Asking Git, without a shell, whether a folder is ignored, tracked, or in a
//! repository at all.
//!
//! Every call drops the variables that would point Git at another repository,
//! lets Git search across filesystems, and sets `GIT_OPTIONAL_LOCKS=0` so a
//! question never rewrites the index.

use crate::run::{self, Output, Program};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long one Git command may take.
const TIMEOUT: Duration = Duration::from_secs(120);
/// How many paths go on one Git command line.
const BATCH: usize = 256;
/// The most ancestors looked at for a `.git` entry.
const MAX_ANCESTORS: usize = 256;

const DROPPED: [&str; 13] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_NAMESPACE",
    "GIT_LITERAL_PATHSPECS",
    "GIT_GLOB_PATHSPECS",
    "GIT_NOGLOB_PATHSPECS",
    "GIT_ICASE_PATHSPECS",
    "GIT_OPTIONAL_LOCKS",
    "GIT_CEILING_DIRECTORIES",
    "GIT_DISCOVERY_ACROSS_FILESYSTEM",
];

/// Why a Git question had no answer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum GitError {
    #[error("git {0}: {1}")]
    Failed(String, String),
    #[error("{0}")]
    Run(String),
    #[error("{0}")]
    Unexpected(String),
}

fn git(
    dir: &Path,
    args: &[&str],
    stdin: Option<Vec<u8>>,
    literal: bool,
) -> Result<Output, GitError> {
    let words: Vec<String> = std::iter::once("git")
        .chain(args.iter().copied())
        .map(str::to_owned)
        .collect();
    let mut env = vec![
        ("GIT_OPTIONAL_LOCKS".to_owned(), "0".to_owned()),
        ("GIT_DISCOVERY_ACROSS_FILESYSTEM".to_owned(), "1".to_owned()),
        ("LC_ALL".to_owned(), "C".to_owned()),
    ];
    if literal {
        env.push(("GIT_LITERAL_PATHSPECS".to_owned(), "1".to_owned()));
    }
    let program = Program {
        argv: &words,
        dir,
        env: &env,
        env_remove: &DROPPED,
        stdin,
        timeout: TIMEOUT,
    };
    run::run(program).map_err(|error| GitError::Run(error.to_string()))
}

fn failed(args: &[&str], output: &Output) -> GitError {
    let words: Vec<&str> = args.iter().copied().take(3).collect();
    GitError::Failed(words.join(" "), output.last_error_line())
}

/// What Git says about the repository that holds a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorkTree {
    /// The top of the work tree.
    pub top: PathBuf,
    /// The HEAD log, then HEAD: the files whose change is the last activity.
    pub head_files: Vec<PathBuf>,
}

/// The work tree that holds `dir`.
pub(crate) fn work_tree(dir: &Path) -> Result<WorkTree, GitError> {
    let args = [
        "rev-parse",
        "--show-toplevel",
        "--git-path",
        "logs/HEAD",
        "--git-path",
        "HEAD",
    ];
    let output = git(dir, &args, None, false)?;
    if !output.success() {
        return Err(failed(&args, &output));
    }
    let text = output.stdout_text();
    let mut lines = text.lines().take(3);
    let top = lines
        .next()
        .filter(|line| line.starts_with('/'))
        .ok_or_else(|| GitError::Unexpected("git rev-parse printed no work tree".to_owned()))?;
    let head_files = lines.map(|line| dir.join(line)).collect();
    Ok(WorkTree {
        top: PathBuf::from(top),
        head_files,
    })
}

/// Of `paths`, all inside the repository at `repo`, those Git ignores and
/// that hold no tracked file, in order.
pub(crate) fn ignored_untracked(repo: &Path, paths: &[PathBuf]) -> Result<Vec<PathBuf>, GitError> {
    let mut relative: Vec<(String, &PathBuf)> = Vec::new();
    let mut input = Vec::new();
    for path in paths {
        let Some(rel) = path.strip_prefix(repo).ok().and_then(Path::to_str) else {
            return Err(GitError::Unexpected(format!(
                "{} is not a UTF-8 path inside {}",
                path.display(),
                repo.display()
            )));
        };
        input.extend_from_slice(rel.as_bytes());
        input.push(0);
        relative.push((rel.to_owned(), path));
    }
    let args = ["check-ignore", "--stdin", "-z"];
    let output = git(repo, &args, Some(input), false)?;
    // Exit 1 means nothing is ignored.
    if !output.success() && output.code != Some(1) {
        return Err(failed(&args, &output));
    }
    let printed: BTreeSet<String> = split_nul(&output.stdout).collect();
    let ignored: Vec<&(String, &PathBuf)> = relative
        .iter()
        .filter(|(rel, _)| printed.contains(rel))
        .collect();
    let mut tracked: BTreeSet<&str> = BTreeSet::new();
    for batch in ignored.chunks(BATCH) {
        let mut args = vec!["ls-files", "-z", "--"];
        args.extend(batch.iter().map(|(rel, _)| rel.as_str()));
        let output = git(repo, &args, None, true)?;
        if !output.success() {
            return Err(failed(&args, &output));
        }
        for file in split_nul(&output.stdout) {
            for (rel, _) in batch {
                if file == *rel || file.starts_with(&format!("{rel}/")) {
                    tracked.insert(rel.as_str());
                }
            }
        }
    }
    Ok(ignored
        .into_iter()
        .filter(|(rel, _)| !tracked.contains(rel.as_str()))
        .map(|(_, path)| (*path).clone())
        .collect())
}

fn split_nul(bytes: &[u8]) -> impl Iterator<Item = String> + '_ {
    bytes
        .split(|byte| *byte == 0)
        .filter(|part| !part.is_empty())
        .map(|part| String::from_utf8_lossy(part).into_owned())
}

/// Whether `dir` is in a Git work tree or a Git directory. A clear "no" needs
/// Git to find nothing and no `.git` entry in `dir` or above it; anything
/// unclear is an error, so a caller refuses.
pub(crate) fn in_repository(dir: &Path) -> Result<bool, GitError> {
    let args = ["rev-parse", "--is-inside-work-tree", "--is-inside-git-dir"];
    let output = git(dir, &args, None, false)?;
    if !output.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if output.code != Some(128) || !stderr.starts_with("fatal: not a git repository") {
            return Err(failed(&args, &output));
        }
        return match dir
            .ancestors()
            .take(MAX_ANCESTORS)
            .map(|folder| folder.join(".git"))
            .find(|marker| std::fs::symlink_metadata(marker).is_ok())
        {
            Some(marker) => Err(GitError::Unexpected(format!(
                "git cannot use {}",
                marker.display()
            ))),
            None => Ok(false),
        };
    }
    let text = output.stdout_text();
    let answers: Vec<&str> = text.lines().take(3).collect();
    if answers.len() != 2
        || answers
            .iter()
            .any(|line| *line != "true" && *line != "false")
    {
        return Err(GitError::Unexpected(format!(
            "git rev-parse printed {text:?}"
        )));
    }
    Ok(answers.contains(&"true"))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Runs git in `dir` for a test, failing loudly.
    pub(crate) fn sh_git(dir: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "init.defaultBranch=master",
            ])
            .args(args)
            .current_dir(dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    /// A repository with one commit, ignoring `ignored`.
    pub(crate) fn repo(dir: &Path, ignored: &str) {
        std::fs::create_dir_all(dir).unwrap();
        sh_git(dir, &["init", "-q"]);
        std::fs::write(dir.join(".gitignore"), ignored).unwrap();
        sh_git(dir, &["add", ".gitignore"]);
        sh_git(dir, &["commit", "-q", "-m", "start"]);
    }

    #[test]
    fn ignored_folders_with_no_tracked_files_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("app");
        repo(&root, "node_modules/\ndist/\n");
        for folder in ["node_modules", "dist", "src"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
            std::fs::write(root.join(folder).join("f"), "x").unwrap();
        }
        sh_git(&root, &["add", "-f", "dist/f"]);
        let paths: Vec<PathBuf> = ["node_modules", "dist", "src"]
            .iter()
            .map(|name| root.join(name))
            .collect();
        let kept = ignored_untracked(&root, &paths).unwrap();
        assert_eq!(kept, vec![root.join("node_modules")]);
        let tree = work_tree(&root.join("src")).unwrap();
        assert_eq!(tree.top, std::fs::canonicalize(&root).unwrap());
        assert!(tree.head_files.iter().any(|file| file.exists()));
    }

    #[test]
    fn a_folder_outside_any_repository_says_so() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(in_repository(dir.path()), Ok(false));
        assert!(work_tree(dir.path()).is_err());
        repo(&dir.path().join("r"), "");
        assert_eq!(in_repository(&dir.path().join("r")), Ok(true));
    }
}
