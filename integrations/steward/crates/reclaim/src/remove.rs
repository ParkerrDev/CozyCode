//! Taking things away, through the guard: deleting a tree, emptying a folder,
//! moving to the Trash.
//!
//! A tree is walked before anything goes: bounded, without following links,
//! without leaving the filesystem it starts on. What the guard shelters inside
//! it (an ignored path, a sanctuary) is left standing with the folders that
//! lead to it, and everything else goes, the deepest first.

use crate::guard::{Guard, Refusal};
use crate::size::{MAX_DEPTH, MAX_ENTRIES};
use crate::trash::{self, Trashed};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// What a removal did.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Removed {
    /// Bytes allocated to what went.
    pub bytes: u64,
    /// Files, folders and links that went.
    pub entries: u64,
    /// What was left standing because the guard shelters it, or it sits on
    /// another filesystem.
    pub kept: Vec<PathBuf>,
    /// What could not be removed, with why.
    pub failed: Vec<(PathBuf, String)>,
    /// Where it went, when it went to the Trash.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trashed: Option<Trashed>,
}

/// Why a removal did not start.
#[derive(Debug, thiserror::Error)]
pub enum RemoveError {
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error("{0} holds something that must stay, so it cannot go to the Trash whole")]
    Sheltering(PathBuf),
    #[error("{0} is larger than one removal may walk ({MAX_ENTRIES} entries)")]
    TooLarge(PathBuf),
    #[error(transparent)]
    Trash(#[from] trash::TrashError),
}

/// Deletes `path` and everything in it, for good.
///
/// # Errors
/// When the guard refuses `path`, or it is too large to walk.
pub fn delete(path: &Path, guard: &Guard) -> Result<Removed, RemoveError> {
    guard.allows(path)?;
    let mut removed = Removed::default();
    remove_tree(path, guard, true, &mut removed)?;
    Ok(removed)
}

/// Deletes what is inside `path` and keeps `path`.
///
/// # Errors
/// When the guard refuses `path`, or it is too large to walk.
pub fn empty_dir(path: &Path, guard: &Guard) -> Result<Removed, RemoveError> {
    guard.allows_name(path).or_else(|refusal| match refusal {
        // A cache folder that is itself a pillar (~/.cache) may be emptied.
        Refusal::Pillar(_) => Ok(()),
        other => Err(other),
    })?;
    let mut removed = Removed::default();
    remove_tree(path, guard, false, &mut removed)?;
    Ok(removed)
}

/// Moves `path` to the Trash whole. A folder that shelters anything is
/// refused: a Trash item cannot leave part of itself behind.
///
/// # Errors
/// When the guard refuses `path`, it shelters something, or the move fails.
pub fn to_trash(path: &Path, guard: &Guard, trash_dir: &Path) -> Result<Removed, RemoveError> {
    guard.allows(path)?;
    if guard.shelters(path) {
        return Err(RemoveError::Sheltering(path.to_path_buf()));
    }
    let measure = crate::size::measure(path).unwrap_or_default();
    let trashed = trash::trash(path, trash_dir)?;
    Ok(Removed {
        bytes: measure.bytes,
        entries: measure.entries,
        trashed: Some(trashed),
        ..Removed::default()
    })
}

/// One entry found on the walk, in the order found: a folder before what is
/// in it. Removing the list backwards removes the deepest first.
struct Found {
    path: PathBuf,
    is_dir: bool,
    bytes: u64,
}

fn remove_tree(
    path: &Path,
    guard: &Guard,
    whole: bool,
    removed: &mut Removed,
) -> Result<(), RemoveError> {
    let found = walk(path, guard, removed)?;
    // Folders that lead to something kept must stay too.
    let standing: Vec<PathBuf> = removed.kept.clone();
    for entry in found.iter().rev() {
        if entry.path == path && !whole {
            continue;
        }
        if entry.is_dir && standing.iter().any(|kept| kept.starts_with(&entry.path)) {
            continue;
        }
        let result = if entry.is_dir {
            std::fs::remove_dir(&entry.path)
        } else {
            std::fs::remove_file(&entry.path)
        };
        match result {
            Ok(()) => {
                removed.bytes = removed.bytes.saturating_add(entry.bytes);
                removed.entries = removed.entries.saturating_add(1);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => removed.failed.push((entry.path.clone(), error.to_string())),
        }
    }
    Ok(())
}

/// Lists `path` and what is in it, leaving out (and noting as kept) what the
/// guard shelters and what is on another filesystem.
fn walk(path: &Path, guard: &Guard, removed: &mut Removed) -> Result<Vec<Found>, RemoveError> {
    let top = std::fs::symlink_metadata(path)
        .map_err(|error| Refusal::Unreadable(path.to_path_buf(), error.to_string()))?;
    let device = top.dev();
    let mut found = vec![Found {
        path: path.to_path_buf(),
        is_dir: top.is_dir(),
        bytes: top.blocks().saturating_mul(512),
    }];
    if !top.is_dir() {
        return Ok(found);
    }
    let mut pending: Vec<(PathBuf, usize)> = vec![(path.to_path_buf(), 0)];
    for _ in 0..MAX_ENTRIES {
        let Some((folder, depth)) = pending.pop() else {
            return Ok(found);
        };
        let entries = match std::fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) => {
                removed.failed.push((folder.clone(), error.to_string()));
                removed.kept.push(folder);
                continue;
            }
        };
        for entry in entries.flatten() {
            let child = entry.path();
            let Ok(meta) = entry.metadata() else { continue };
            if guard.allows_name(&child).is_err() || meta.dev() != device || depth >= MAX_DEPTH {
                removed.kept.push(child);
                continue;
            }
            if found.len() >= MAX_ENTRIES {
                return Err(RemoveError::TooLarge(path.to_path_buf()));
            }
            let is_dir = meta.is_dir();
            if is_dir {
                pending.push((child.clone(), depth.saturating_add(1)));
            }
            found.push(Found {
                path: child,
                is_dir,
                bytes: meta.blocks().saturating_mul(512),
            });
        }
    }
    if pending.is_empty() {
        Ok(found)
    } else {
        Err(RemoveError::TooLarge(path.to_path_buf()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(root: &Path) {
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::create_dir_all(root.join("keep/deep")).unwrap();
        std::fs::write(root.join("a/b/f"), vec![0_u8; 5000]).unwrap();
        std::fs::write(root.join("top"), b"x").unwrap();
        std::fs::write(root.join("keep/deep/precious"), b"y").unwrap();
    }

    #[test]
    fn a_tree_goes_but_what_is_ignored_stays_with_the_folders_to_it() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("cache");
        tree(&root);
        let guard = Guard::new(home.path())
            .unwrap()
            .with_ignored(&root.join("keep/deep").to_string_lossy());
        let removed = delete(&root, &guard).unwrap();
        assert!(root.join("keep/deep/precious").exists());
        assert!(!root.join("a").exists() && !root.join("top").exists());
        assert!(removed.entries >= 4 && removed.bytes > 0, "{removed:?}");
        assert!(removed.failed.is_empty(), "{:?}", removed.failed);
    }

    #[test]
    fn emptying_keeps_the_folder_and_links_are_removed_not_followed() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("cache");
        tree(&root);
        let outside = home.path().join("outside");
        std::fs::write(&outside, b"mine").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        let guard = Guard::new(home.path()).unwrap();
        empty_dir(&root, &guard).unwrap();
        assert!(root.is_dir());
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
        assert_eq!(std::fs::read(&outside).unwrap(), b"mine");
    }

    #[test]
    fn the_trash_takes_a_folder_whole_unless_it_shelters_something() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("old");
        tree(&root);
        let bin = home.path().join(".local/share/Trash");
        let guard = Guard::new(home.path()).unwrap();
        let removed = to_trash(&root, &guard, &bin).unwrap();
        assert!(!root.exists());
        assert!(
            removed
                .trashed
                .is_some_and(|trashed| trashed.file.join("top").exists())
        );

        let other = home.path().join("other");
        tree(&other);
        let guard = guard.with_ignored(&other.join("keep").to_string_lossy());
        assert!(matches!(
            to_trash(&other, &guard, &bin),
            Err(RemoveError::Sheltering(_))
        ));
    }

    #[test]
    fn nothing_outside_the_guard_is_touched() {
        let home = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        tree(elsewhere.path());
        let guard = Guard::new(home.path()).unwrap();
        assert!(delete(elsewhere.path(), &guard).is_err());
        assert!(elsewhere.path().join("top").exists());
    }
}
