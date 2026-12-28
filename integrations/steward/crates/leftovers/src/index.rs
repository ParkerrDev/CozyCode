//! What is in the home folder's top folders, by name, read once a scan.
//!
//! pacrid's name heuristic looks for a package's spellings in each XDG folder
//! (`~/.config/<name>`), one level deeper for a vendor's folder
//! (`~/.config/BraveSoftware/<name>`), and as a dot file in the home
//! (`~/.<name>`, `~/.<name>rc`). Reading those folders once and looking names
//! up costs a few hundred reads, where probing every spelling of every
//! removed package would cost millions.

use reclaim::Context;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The most entries read from one folder.
pub const MAX_CHILDREN: usize = 4_096;
/// The most entries the index holds.
pub const MAX_INDEXED: usize = 200_000;

/// Paths in the home's top folders, by file name.
#[derive(Debug, Default)]
pub struct Index {
    by_name: BTreeMap<String, Vec<PathBuf>>,
    entries: usize,
    /// Whether a bound was reached, so some names were not read.
    pub truncated: bool,
}

impl Index {
    /// Reads the XDG folders, the folders inside them, and the home's dot
    /// files.
    #[must_use]
    pub fn build(context: &Context) -> Self {
        let mut index = Self::default();
        let roots = [
            &context.config_home,
            &context.cache_home,
            &context.data_home,
            &context.state_home,
        ];
        for root in roots {
            for child in index.add_children(root) {
                index.add_children(&child);
            }
        }
        index.add_dot_files(&context.home);
        index
    }

    /// The paths named `name` exactly.
    #[must_use]
    pub fn get(&self, name: &str) -> &[PathBuf] {
        self.by_name.get(name).map_or(&[], Vec::as_slice)
    }

    /// Adds what is in `folder`, and returns the folders among it (never
    /// links).
    fn add_children(&mut self, folder: &Path) -> Vec<PathBuf> {
        let mut folders = Vec::new();
        let Ok(entries) = std::fs::read_dir(folder) else {
            return folders;
        };
        for entry in entries.take(MAX_CHILDREN).flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let path = entry.path();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                folders.push(path.clone());
            }
            self.insert(name, path);
        }
        folders
    }

    /// Adds the home's dot files and folders, by their name without the dot.
    fn add_dot_files(&mut self, home: &Path) {
        let Ok(entries) = std::fs::read_dir(home) else {
            return;
        };
        for entry in entries.take(MAX_CHILDREN).flatten() {
            let file_name = entry.file_name();
            let Some(name) = file_name.to_str().and_then(|name| name.strip_prefix('.')) else {
                continue;
            };
            if !name.is_empty() {
                self.insert(format!(".{name}"), entry.path());
            }
        }
    }

    fn insert(&mut self, name: String, path: PathBuf) {
        if self.entries >= MAX_INDEXED {
            self.truncated = true;
            return;
        }
        self.entries = self.entries.saturating_add(1);
        self.by_name.entry(name).or_default().push(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_in_the_xdg_folders_one_level_down_and_dot_files_are_found() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        std::fs::create_dir_all(home.join(".config/Vendor/App")).unwrap();
        std::fs::create_dir_all(home.join(".cache/app")).unwrap();
        std::fs::create_dir_all(home.join(".config/Vendor/App/deep/app")).unwrap();
        std::fs::write(home.join(".apprc"), "").unwrap();
        let context = Context::under(home, 0).unwrap();
        let index = Index::build(&context);
        assert_eq!(index.get("App"), [home.join(".config/Vendor/App")]);
        assert_eq!(index.get("app"), [home.join(".cache/app")]);
        assert_eq!(index.get(".apprc"), [home.join(".apprc")]);
        assert_eq!(index.get("nothing"), [] as [PathBuf; 0]);
    }
}
