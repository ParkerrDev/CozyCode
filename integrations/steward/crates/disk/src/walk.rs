//! The one walk both scanners make of the home folder: bounded, iterative,
//! on one filesystem, never through a link, and around the folders nothing
//! here should look inside.

use reclaim::{Context, Refusal};
use std::fs::Metadata;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The deepest a walk goes below its root.
pub const MAX_DEPTH: usize = 64;

/// Folder names never entered, wherever they are: version control, build and
/// dependency folders, Python installs, caches, game libraries and trash
/// cans.
const SKIP_NAMES: [&str; 19] = [
    ".git",
    "node_modules",
    "target",
    ".cache",
    "cache",
    "Cache",
    "caches",
    "Caches",
    "__pycache__",
    "Code Cache",
    "GPUCache",
    "CacheStorage",
    "steamapps",
    "SteamLibrary",
    ".Trash",
    ".venv",
    ".direnv",
    ".snapshots",
    "site-packages",
];

/// Folders under the home folder never entered: agents' worktrees, Steam,
/// containers' layers and toolchains, which are full of identical files that
/// belong to a program and are not the person's to sort.
const SKIP_UNDER_HOME: [&str; 16] = [
    ".codex/worktrees",
    ".t3",
    ".steam",
    ".local/share/Steam",
    ".var/app/com.valvesoftware.Steam",
    ".local/share/containers",
    ".local/share/docker",
    ".local/share/flatpak",
    ".local/share/mise",
    ".local/share/pnpm",
    ".rustup",
    ".cargo",
    ".npm",
    ".nuget",
    "go/pkg",
    ".wine",
];

/// What to leave out of a walk.
#[derive(Debug, Clone)]
pub struct Skips {
    paths: Vec<PathBuf>,
}

impl Skips {
    /// The fixed list, the context's cache folder and Trash, and `extra`.
    #[must_use]
    pub fn new(context: &Context, extra: &[PathBuf]) -> Self {
        let mut paths: Vec<PathBuf> = SKIP_UNDER_HOME
            .iter()
            .map(|name| context.home.join(name))
            .collect();
        paths.push(context.cache_home.clone());
        paths.push(context.trash());
        paths.extend(extra.iter().cloned());
        Self { paths }
    }

    /// Whether the folder at `path`, called `name`, is left out.
    #[must_use]
    pub fn skips(&self, context: &Context, path: &Path, name: &str) -> bool {
        SKIP_NAMES.contains(&name)
            || name.starts_with(".Trash-")
            || self.paths.iter().any(|skip| path.starts_with(skip))
            || matches!(
                context.guard.allows_name(path),
                Err(Refusal::Sanctuary(..) | Refusal::Ignored(..))
            )
    }
}

/// What the visitor says about a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Enter,
    Pass,
}

/// How a walk ended.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct End {
    /// Entries seen.
    pub entries: usize,
    /// It stopped at a bound before it had seen everything.
    pub truncated: bool,
    /// A folder could not be read.
    pub unreadable: bool,
}

/// Visits everything under `root` that `skips` lets through, at most
/// `limit` entries. The visitor is handed each entry's path, name and
/// metadata (not followed through links); for a folder it says whether to go
/// in. Folders on another filesystem are handed over but never entered.
pub fn walk(
    context: &Context,
    root: &Path,
    skips: &Skips,
    limit: usize,
    mut visit: impl FnMut(&Path, &str, &Metadata) -> Step,
) -> End {
    let mut end = End::default();
    let Ok(top) = std::fs::symlink_metadata(root) else {
        end.unreadable = true;
        return end;
    };
    if !top.is_dir() {
        return end;
    }
    let device = top.dev();
    let mut pending: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    for _ in 0..limit {
        let Some((folder, depth)) = pending.pop() else {
            return end;
        };
        let Ok(entries) = std::fs::read_dir(&folder) else {
            end.unreadable = true;
            continue;
        };
        for entry in entries.flatten() {
            if end.entries >= limit {
                end.truncated = true;
                return end;
            }
            end.entries = end.entries.saturating_add(1);
            let Ok(meta) = entry.metadata() else { continue };
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_folder = meta.is_dir();
            let skipped = is_folder && skips.skips(context, &path, &name);
            if skipped {
                continue;
            }
            let step = visit(&path, &name, &meta);
            if is_folder && step == Step::Enter && meta.dev() == device {
                if depth >= MAX_DEPTH {
                    end.truncated = true;
                } else {
                    pending.push((path, depth.saturating_add(1)));
                }
            }
        }
    }
    end.truncated = end.truncated || !pending.is_empty();
    end
}

/// Bytes in human units, binary: `1.5 MiB`.
#[must_use]
pub fn human(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["KiB", "MiB", "GiB", "TiB", "PiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes;
    let mut unit = 0_usize;
    // Tenths of the unit, in integers: no float casts.
    let mut tenths = 0_u64;
    for _ in 0..UNITS.len() {
        if value < 1024 {
            break;
        }
        tenths = (value % 1024).saturating_mul(10) / 1024;
        value /= 1024;
        unit = unit.saturating_add(1);
    }
    let name = UNITS.get(unit.saturating_sub(1)).copied().unwrap_or("PiB");
    format!("{value}.{tenths} {name}")
}

/// A span of seconds as days, hours or minutes: `12 days`.
#[must_use]
pub fn age(seconds: i64) -> String {
    let seconds = seconds.max(0);
    let (count, unit) = if seconds >= 86_400 {
        (seconds / 86_400, "day")
    } else if seconds >= 3_600 {
        (seconds / 3_600, "hour")
    } else {
        (seconds / 60, "minute")
    };
    if count == 1 {
        format!("1 {unit}")
    } else {
        format!("{count} {unit}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_walk_leaves_out_skipped_folders_and_stops_at_its_bound() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        for folder in ["a/.git", "a/b", ".cache/x", ".t3/y", ".ssh"] {
            std::fs::create_dir_all(home.join(folder)).unwrap();
        }
        for file in [
            "a/.git/HEAD",
            "a/b/f",
            ".cache/x/f",
            ".t3/y/f",
            ".ssh/id",
            "top",
        ] {
            std::fs::write(home.join(file), b"x").unwrap();
        }
        let context = Context::under(&home, 0).unwrap();
        let skips = Skips::new(&context, &[]);
        let mut seen = Vec::new();
        let end = walk(&context, &home, &skips, 1_000, |path, _, _| {
            seen.push(path.strip_prefix(&home).unwrap().to_path_buf());
            Step::Enter
        });
        seen.sort();
        let seen: Vec<_> = seen
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        assert_eq!(seen, ["a", "a/b", "a/b/f", "top"]);
        assert!(!end.truncated);
        let end = walk(&context, &home, &skips, 2, |_, _, _| Step::Enter);
        assert!(end.truncated);
    }

    #[test]
    fn sizes_and_ages_read_as_words() {
        assert_eq!(human(512), "512 B");
        assert_eq!(human(1536), "1.5 KiB");
        assert_eq!(human(3 * 1024 * 1024), "3.0 MiB");
        assert_eq!(age(90 * 60), "1 hour");
        assert_eq!(age(10 * 86_400), "10 days");
        assert_eq!(age(-5), "0 minutes");
        assert_eq!(age(3 * 3_600), "3 hours");
    }
}
