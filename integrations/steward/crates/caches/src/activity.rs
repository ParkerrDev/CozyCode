//! When a project was last worked on: the newest of its Git HEAD log and the
//! coding agents' records of sessions in it (Claude Code's transcripts and
//! Codex's sessions).
//!
//! Uncommitted edits and builds do not show here, so a quiet project is not
//! proof that nobody uses it: it is one signal, alongside the in-use check.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The most project folders read from Claude Code's projects folder.
const MAX_CLAUDE_FOLDERS: usize = 20_000;
/// The most files looked at in one Claude Code project folder.
const MAX_TRANSCRIPTS: usize = 20_000;
/// The most Codex session files read.
const MAX_CODEX_FILES: usize = 50_000;
/// The most bytes of a session's first line read for its working folder.
const MAX_FIRST_LINE: u64 = 1024 * 1024;

/// Where an activity time came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    Git,
    Claude,
    Codex,
}

impl Source {
    /// The name in words.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Git => "the Git HEAD log",
            Self::Claude => "a Claude Code transcript",
            Self::Codex => "a Codex session",
        }
    }
}

/// The newest activity seen, and where.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Activity {
    pub at: i64,
    pub source: Source,
}

/// The agents' records, read once per scan.
#[derive(Debug, Clone, Default)]
pub struct Agents {
    /// Claude Code's projects folder and the names of the folders in it.
    claude: Option<(PathBuf, Vec<String>)>,
    /// The newest Codex session in each working folder.
    codex: BTreeMap<PathBuf, i64>,
}

impl Agents {
    /// Reads the folder names under `claude_projects` and every Codex session
    /// under `codex_sessions`. Either may be missing.
    #[must_use]
    pub fn read(claude_projects: &Path, codex_sessions: &Path) -> Self {
        let claude = std::fs::read_dir(claude_projects).ok().map(|entries| {
            let names = entries
                .take(MAX_CLAUDE_FOLDERS)
                .flatten()
                .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect();
            (claude_projects.to_path_buf(), names)
        });
        Self {
            claude,
            codex: codex_sessions_by_folder(codex_sessions),
        }
    }

    /// The newest agent activity in `root` or a folder below it.
    #[must_use]
    pub fn newest(&self, root: &Path) -> Option<Activity> {
        let claude = self.claude_newest(root).map(|at| Activity {
            at,
            source: Source::Claude,
        });
        let codex = self
            .codex
            .iter()
            .filter(|(cwd, _)| cwd.starts_with(root))
            .map(|(_, at)| *at)
            .max()
            .map(|at| Activity {
                at,
                source: Source::Codex,
            });
        newer(claude, codex)
    }

    fn claude_newest(&self, root: &Path) -> Option<i64> {
        let (dir, names) = self.claude.as_ref()?;
        let key = encode_folder(&root.to_string_lossy());
        names
            .iter()
            .filter(|name| **name == key || name.starts_with(&format!("{key}-")))
            .filter_map(|name| newest_transcript(&dir.join(name)))
            .max()
    }
}

/// The later of two activities.
#[must_use]
pub fn newer(a: Option<Activity>, b: Option<Activity>) -> Option<Activity> {
    match (a, b) {
        (Some(a), Some(b)) => Some(if b.at > a.at { b } else { a }),
        (a, b) => a.or(b),
    }
}

/// The change time of the first of `head_files` that exists (the HEAD log,
/// then HEAD). The index is left out, because `git status` rewrites it.
#[must_use]
pub fn git_activity(head_files: &[PathBuf]) -> Option<Activity> {
    head_files.iter().find_map(|file| {
        let meta = std::fs::metadata(file).ok()?;
        Some(Activity {
            at: meta.mtime(),
            source: Source::Git,
        })
    })
}

/// The folder name Claude Code uses for a folder: every character but an
/// ASCII letter or digit becomes a hyphen. It cannot be reversed, so a
/// sibling such as `app-two` also matches `app`, which only makes `app` look
/// more active.
fn encode_folder(path: &str) -> String {
    path.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// The newest change of a `.jsonl` file directly in `dir` or one level down.
fn newest_transcript(dir: &Path) -> Option<i64> {
    let mut newest = None;
    let mut pending = vec![(dir.to_path_buf(), 0_u8)];
    let mut seen = 0_usize;
    while let Some((folder, depth)) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            seen = seen.saturating_add(1);
            if seen > MAX_TRANSCRIPTS {
                return newest;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let path = entry.path();
            if meta.is_dir() && depth < 2 {
                pending.push((path, depth.saturating_add(1)));
            } else if meta.is_file() && path.extension().is_some_and(|ext| ext == "jsonl") {
                newest = newest.max(Some(meta.mtime()));
            }
        }
    }
    newest
}

/// The newest session in each working folder, from the `cwd` in the first
/// line (`session_meta`) of each Codex session under `sessions`
/// (`YYYY/MM/DD/rollout-*.jsonl`).
fn codex_sessions_by_folder(sessions: &Path) -> BTreeMap<PathBuf, i64> {
    let mut out: BTreeMap<PathBuf, i64> = BTreeMap::new();
    let mut pending = vec![(sessions.to_path_buf(), 0_u8)];
    let mut seen = 0_usize;
    while let Some((folder, depth)) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            seen = seen.saturating_add(1);
            if seen > MAX_CODEX_FILES {
                return out;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let path = entry.path();
            if meta.is_dir() && depth < 4 {
                pending.push((path, depth.saturating_add(1)));
            } else if meta.is_file()
                && path.extension().is_some_and(|ext| ext == "jsonl")
                && let Some(cwd) = session_cwd(&path)
            {
                let at = out.entry(cwd).or_insert(i64::MIN);
                *at = (*at).max(meta.mtime());
            }
        }
    }
    out
}

fn session_cwd(path: &Path) -> Option<PathBuf> {
    let file = std::fs::File::open(path).ok()?;
    let mut line = String::new();
    BufReader::new(file.take(MAX_FIRST_LINE))
        .read_line(&mut line)
        .ok()?;
    let value: serde_json::Value = serde_json::from_str(&line).ok()?;
    let cwd = value.get("payload")?.get("cwd")?.as_str()?;
    cwd.starts_with('/').then(|| PathBuf::from(cwd))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_transcripts_and_codex_sessions_count_for_their_project() {
        let dir = tempfile::tempdir().unwrap();
        let root = Path::new("/home/me/Dev/app");
        let claude = dir.path().join("claude");
        let folder = claude.join(encode_folder("/home/me/Dev/app-two"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("a.jsonl"), "{}").unwrap();
        std::fs::create_dir_all(claude.join("-home-me-Dev-other")).unwrap();

        let codex = dir.path().join("codex/2026/11/01");
        std::fs::create_dir_all(&codex).unwrap();
        std::fs::write(
            codex.join("rollout-1.jsonl"),
            "{\"type\":\"session_meta\",\"payload\":{\"cwd\":\"/home/me/Dev/app/sub\"}}\n{}\n",
        )
        .unwrap();
        std::fs::write(codex.join("rollout-2.jsonl"), "not json\n").unwrap();

        let agents = Agents::read(&claude, &dir.path().join("codex"));
        let found = agents.newest(root).unwrap();
        assert!(found.at > 0);
        assert_eq!(agents.codex.len(), 1);
        assert!(agents.claude_newest(root).is_some());
        assert_eq!(agents.newest(Path::new("/home/me/Dev/zzz")), None);
    }

    #[test]
    fn the_newer_activity_wins() {
        let git = Activity {
            at: 5,
            source: Source::Git,
        };
        let codex = Activity {
            at: 9,
            source: Source::Codex,
        };
        assert_eq!(newer(Some(git), Some(codex)), Some(codex));
        assert_eq!(newer(None, Some(git)), Some(git));
        assert_eq!(newer(None, None), None);
    }
}
