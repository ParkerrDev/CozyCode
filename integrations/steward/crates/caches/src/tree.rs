//! Looking inside a cache before offering it: a Git repository at any depth,
//! an entry a rule protects, a folder that cannot be read.
//!
//! An ignored cache can hold a dependency cloned from Git, with commits or
//! edits the enclosing repository cannot see, so a repository anywhere inside
//! refuses the whole cache. Plonge lets unchanged Swift Package Manager clones
//! through; this port refuses those too.

use crate::rules::name_matches;
use std::path::{Path, PathBuf};

/// The most entries one check visits before it refuses, unsure.
const MAX_ENTRIES: usize = 2_000_000;
/// The deepest one check goes.
const MAX_DEPTH: usize = 64;

/// What a check walk is told to look for.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Look<'a> {
    /// Names of entries directly in the folder that are left alone.
    pub keep: &'a [String],
    /// Names that refuse the folder wherever they are.
    pub refuse_names: &'a [String],
}

/// Why `dir` must not be emptied or deleted, or `None` when nothing inside
/// it says so. The walk never follows a link.
pub(crate) fn refusal(dir: &Path, look: Look<'_>) -> Option<String> {
    let mut pending: Vec<(PathBuf, usize)> = vec![(dir.to_path_buf(), 0)];
    let mut seen = 0_usize;
    for _ in 0..MAX_ENTRIES {
        let (folder, depth) = pending.pop()?;
        let entries = match std::fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) => {
                return Some(format!(
                    "cannot check {} for Git repositories: {error}",
                    relative(dir, &folder)
                ));
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => return Some(format!("cannot check for Git repositories: {error}")),
            };
            seen = seen.saturating_add(1);
            if seen > MAX_ENTRIES {
                return Some("holds too many entries to check for Git repositories".to_owned());
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if depth == 0 && look.keep.iter().any(|keep| *keep == name) {
                continue;
            }
            let path = entry.path();
            if let Some(why) = entry_refusal(dir, &path, &name, look) {
                return Some(why);
            }
            let is_dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
            if is_dir {
                if depth >= MAX_DEPTH {
                    return Some("is too deep to check for Git repositories".to_owned());
                }
                pending.push((path, depth.saturating_add(1)));
            }
        }
    }
    Some("holds too many folders to check for Git repositories".to_owned())
}

fn entry_refusal(dir: &Path, path: &Path, name: &str, look: Look<'_>) -> Option<String> {
    if look.refuse_names.iter().any(|refused| refused == name) {
        return Some(format!(
            "contains {}, which refuse_names {name:?} protects",
            relative(dir, path)
        ));
    }
    let parent = path.parent().unwrap_or(dir);
    if name == ".git" {
        return Some(repository_reason(dir, parent, "a Git repository"));
    }
    if name == "HEAD" && !path.is_dir() && is_git_dir(parent) {
        return Some(repository_reason(dir, parent, "a Git directory"));
    }
    None
}

/// A folder that holds HEAD is a Git directory when it also holds objects and
/// refs, or shares another one's through `commondir` or `gitdir`.
fn is_git_dir(folder: &Path) -> bool {
    let present = |name: &str| std::fs::symlink_metadata(folder.join(name)).is_ok();
    let is_dir =
        |name: &str| std::fs::symlink_metadata(folder.join(name)).is_ok_and(|meta| meta.is_dir());
    present("commondir") || present("gitdir") || (is_dir("objects") && is_dir("refs"))
}

fn repository_reason(dir: &Path, repo: &Path, what: &str) -> String {
    if repo == dir {
        return format!("is {what}");
    }
    format!("contains {what} at {}", relative(dir, repo))
}

fn relative(dir: &Path, path: &Path) -> String {
    match path.strip_prefix(dir) {
        Ok(rel) if rel.as_os_str().is_empty() => "it".to_owned(),
        Ok(rel) => rel.display().to_string(),
        Err(_) => path.display().to_string(),
    }
}

/// Why `dir` is refused because it holds an entry at one of `patterns`
/// (paths relative to it, each element a name or a pattern), or `None`.
pub(crate) fn inside_refusal(dir: &Path, patterns: &[String]) -> Option<String> {
    for pattern in patterns {
        let elements: Vec<&str> = pattern.split('/').collect();
        match match_inside(dir, &elements) {
            Ok(Some(found)) => {
                return Some(format!(
                    "contains {found}, which refuse_inside {pattern:?} protects"
                ));
            }
            Ok(None) => {}
            Err(error) => return Some(format!("cannot check for {pattern}: {error}")),
        }
    }
    None
}

/// The first entry below `dir` whose path matches `elements`, as a path
/// relative to `dir`. Breadth first, one level per element, without
/// following links into folders.
fn match_inside(dir: &Path, elements: &[&str]) -> std::io::Result<Option<String>> {
    let mut level: Vec<(PathBuf, String)> = vec![(dir.to_path_buf(), String::new())];
    let last = elements.len().saturating_sub(1);
    for (index, element) in elements.iter().enumerate() {
        let mut next = Vec::new();
        for (folder, rel) in level.iter().take(MAX_ENTRIES) {
            let mut entries: Vec<std::fs::DirEntry> = std::fs::read_dir(folder)?
                .take(MAX_ENTRIES)
                .collect::<Result<_, _>>()?;
            entries.sort_by_key(std::fs::DirEntry::file_name);
            for entry in entries {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !name_matches(element, &name) {
                    continue;
                }
                let path = if rel.is_empty() {
                    name
                } else {
                    format!("{rel}/{name}")
                };
                if index == last {
                    return Ok(Some(path));
                }
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    next.push((entry.path(), path));
                }
            }
        }
        level = next;
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repository_at_any_depth_refuses_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("node_modules");
        std::fs::create_dir_all(cache.join("a/b/dep/.git")).unwrap();
        let why = refusal(&cache, Look::default()).unwrap();
        assert_eq!(why, "contains a Git repository at a/b/dep");

        let clean = dir.path().join("target");
        std::fs::create_dir_all(clean.join("debug/deps")).unwrap();
        std::fs::write(clean.join("debug/HEAD"), "x").unwrap();
        assert_eq!(refusal(&clean, Look::default()), None);

        std::fs::create_dir_all(clean.join("bare/objects")).unwrap();
        std::fs::create_dir_all(clean.join("bare/refs")).unwrap();
        std::fs::write(clean.join("bare/HEAD"), "ref").unwrap();
        assert_eq!(
            refusal(&clean, Look::default()).unwrap(),
            "contains a Git directory at bare"
        );
    }

    #[test]
    fn kept_names_are_not_looked_in_and_refused_names_refuse() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");
        std::fs::create_dir_all(cache.join("bundler/git/x/.git")).unwrap();
        let keep = vec!["bundler".to_owned()];
        assert_eq!(
            refusal(
                &cache,
                Look {
                    keep: &keep,
                    refuse_names: &[]
                }
            ),
            None
        );
        std::fs::create_dir_all(cache.join("org/a")).unwrap();
        std::fs::write(cache.join("org/a/maven-metadata-local.xml"), "x").unwrap();
        let names = vec!["maven-metadata-local.xml".to_owned()];
        let why = refusal(
            &cache,
            Look {
                keep: &keep,
                refuse_names: &names,
            },
        )
        .unwrap();
        assert!(
            why.starts_with("contains org/a/maven-metadata-local.xml"),
            "{why}"
        );
    }

    #[test]
    fn refuse_inside_patterns_find_what_they_protect() {
        let dir = tempfile::tempdir().unwrap();
        let build = dir.path().join("_build");
        std::fs::create_dir_all(build.join("dev/lib/app/ebin")).unwrap();
        let patterns = vec!["*/rel".to_owned(), "*/lib/*/src".to_owned()];
        assert_eq!(inside_refusal(&build, &patterns), None);
        std::fs::create_dir_all(build.join("prod/rel")).unwrap();
        assert_eq!(
            inside_refusal(&build, &patterns).unwrap(),
            "contains prod/rel, which refuse_inside \"*/rel\" protects"
        );
    }
}
