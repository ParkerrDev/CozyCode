//! The person's repositories: the folders with a `.git` under `~/Dev`,
//! `~/Work` and `~/.t3/projects`, a few levels down. Their worktree lists are
//! where agents' working copies are recorded, and their roots are where Aider
//! leaves its history.

use std::path::{Path, PathBuf};

/// The folders searched, under the home folder.
pub const ROOTS: [&str; 3] = ["Dev", "Work", ".t3/projects"];
/// How deep the search goes below each.
const MAX_DEPTH: usize = 4;
/// The most folders the search visits.
const MAX_FOLDERS: usize = 20_000;
/// Folders never searched inside: built or fetched things, not projects.
const SKIP: [&str; 6] = ["node_modules", "target", "build", "dist", "vendor", "venv"];

/// The repositories under the home folder, sorted.
#[must_use]
pub fn find(home: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending: Vec<(PathBuf, usize)> = ROOTS
        .iter()
        .map(|root| (home.join(root), 0))
        .filter(|(path, _)| path.is_dir())
        .collect();
    for _ in 0..MAX_FOLDERS {
        let Some((folder, depth)) = pending.pop() else {
            break;
        };
        if folder.join(".git").exists() {
            found.push(folder);
            continue;
        }
        if depth >= MAX_DEPTH {
            continue;
        }
        for child in crate::util::folders(&folder, MAX_FOLDERS) {
            let name = crate::util::name_of(&child);
            if !name.starts_with('.') && !SKIP.contains(&name.as_str()) {
                pending.push((child, depth.saturating_add(1)));
            }
        }
    }
    found.sort();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repositories_are_found_and_not_searched_inside() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        std::fs::create_dir_all(home.join("Dev/a/.git")).unwrap();
        std::fs::create_dir_all(home.join("Dev/a/inner/.git")).unwrap();
        std::fs::create_dir_all(home.join("Work/x/y/b/.git")).unwrap();
        std::fs::create_dir_all(home.join("Dev/node_modules/c/.git")).unwrap();
        let found = find(home);
        assert_eq!(found, [home.join("Dev/a"), home.join("Work/x/y/b")]);
    }
}
