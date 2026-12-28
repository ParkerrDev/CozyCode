//! Which processes are running, where they are, and what they hold open,
//! read from `/proc`. Only the person's own processes can be seen in full,
//! which is what matters: an agent runs as them.

use std::path::{Path, PathBuf};

/// The most processes looked at.
const MAX_PROCESSES: usize = 32_768;
/// The most open files looked at per process.
const MAX_FDS: usize = 16_384;

/// One running process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    /// The program's name: the last part of its first argument, or `comm`.
    pub name: String,
    /// Its working folder, where it can be read.
    pub cwd: Option<PathBuf>,
    /// What it has open.
    pub open: Vec<PathBuf>,
}

impl Process {
    /// `name (pid)`, for a refusal.
    #[must_use]
    pub fn label(&self) -> String {
        format!("{} ({})", self.name, self.pid)
    }

    /// Whether its folder or anything it holds open is `path` or inside it.
    #[must_use]
    pub fn uses(&self, path: &Path) -> bool {
        self.cwd.as_deref().is_some_and(|cwd| cwd.starts_with(path))
            || self.open.iter().any(|open| open.starts_with(path))
    }
}

/// The processes under `proc` (`/proc`), with their open files when `files`.
#[must_use]
pub fn snapshot(proc: &Path, files: bool) -> Vec<Process> {
    let Ok(entries) = std::fs::read_dir(proc) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.take(MAX_PROCESSES).flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let dir = entry.path();
        if pid == std::process::id() {
            continue;
        }
        let open = if files { open_files(&dir) } else { Vec::new() };
        out.push(Process {
            pid,
            name: name_of(&dir),
            cwd: std::fs::read_link(dir.join("cwd")).ok(),
            open,
        });
    }
    out.sort_by_key(|process| process.pid);
    out
}

fn name_of(dir: &Path) -> String {
    let argv0 = crate::util::read_capped(&dir.join("cmdline"), 4096)
        .ok()
        .and_then(|text| text.split('\0').next().map(str::to_owned))
        .filter(|first| !first.is_empty())
        .and_then(|first| first.rsplit('/').next().map(str::to_owned));
    argv0.unwrap_or_else(|| {
        crate::util::read_capped(&dir.join("comm"), 64)
            .map(|text| text.trim().to_owned())
            .unwrap_or_default()
    })
}

fn open_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir.join("fd")) else {
        return Vec::new();
    };
    entries
        .take(MAX_FDS)
        .flatten()
        .filter_map(|entry| std::fs::read_link(entry.path()).ok())
        .filter(|target| target.is_absolute())
        .collect()
}

/// The processes whose program is one of `names`.
#[must_use]
pub fn named<'a>(processes: &'a [Process], names: &[&str]) -> Vec<&'a Process> {
    processes
        .iter()
        .filter(|process| {
            names
                .iter()
                .any(|name| process.name.eq_ignore_ascii_case(name))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_machine_s_processes_can_be_listed() {
        let all = snapshot(Path::new("/proc"), false);
        assert!(all.iter().all(|process| process.pid != std::process::id()));
        let fake = Process {
            pid: 1,
            name: "codex".into(),
            cwd: Some("/home/me/.codex/worktrees/a/b".into()),
            open: vec!["/home/me/x.db".into()],
        };
        assert!(fake.uses(Path::new("/home/me/.codex/worktrees/a")));
        assert!(fake.uses(Path::new("/home/me/x.db")));
        assert!(!fake.uses(Path::new("/home/me/.codex/worktrees/c")));
        assert_eq!(named(std::slice::from_ref(&fake), &["Codex"]).len(), 1);
    }
}
