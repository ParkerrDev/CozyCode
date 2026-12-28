//! Finding projects: the configs mise has recorded loading, and the Git
//! repositories under the folders steward is told to search.

use crate::rules::Rules;
use std::path::{Path, PathBuf};

/// How deep a search for repositories goes below a search root.
pub const SEARCH_DEPTH: usize = 6;
/// The most folders one search looks at.
const MAX_FOLDERS: usize = 200_000;
/// The most links read from mise's tracked configs.
const MAX_TRACKED: usize = 20_000;

/// Where mise keeps its records, and which configs are global.
#[derive(Debug, Clone)]
pub struct MiseDirs {
    /// `tracked-configs` in mise's state folder.
    pub tracked_configs: PathBuf,
    /// mise's own config folder, whose files apply everywhere.
    pub config_dir: PathBuf,
    /// The home folder: a config whose project is the home applies everywhere.
    pub home: PathBuf,
}

impl MiseDirs {
    /// mise's folders for this person: `$MISE_STATE_DIR`, `$MISE_CONFIG_DIR`,
    /// or their places under the XDG folders.
    #[must_use]
    pub fn for_context(context: &reclaim::Context) -> Self {
        let env = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
        let state =
            env("MISE_STATE_DIR").map_or_else(|| context.state_home.join("mise"), PathBuf::from);
        let config =
            env("MISE_CONFIG_DIR").map_or_else(|| context.config_home.join("mise"), PathBuf::from);
        Self {
            tracked_configs: state.join("tracked-configs"),
            config_dir: config,
            home: context.home.clone(),
        }
    }
}

/// What mise's records gave.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MiseProjects {
    pub roots: Vec<PathBuf>,
    /// Links whose config is gone or is not a file.
    pub broken: usize,
}

/// The project roots of the configs mise has loaded. A missing record gives
/// none.
#[must_use]
pub fn mise_projects(dirs: &MiseDirs) -> MiseProjects {
    let mut out = MiseProjects::default();
    let Ok(entries) = std::fs::read_dir(&dirs.tracked_configs) else {
        return out;
    };
    for entry in entries.take(MAX_TRACKED).flatten() {
        let Ok(target) = std::fs::read_link(entry.path()) else {
            continue;
        };
        let target = dirs.tracked_configs.join(target);
        if !std::fs::metadata(&target).is_ok_and(|meta| meta.is_file()) {
            out.broken = out.broken.saturating_add(1);
            continue;
        }
        let global = target.starts_with(&dirs.config_dir) || target.starts_with("/etc/mise");
        let root = project_root(&target);
        if !global && root != dirs.home {
            out.roots.push(root);
        }
    }
    out.roots.sort();
    out.roots.dedup();
    out
}

/// The project a mise config belongs to: files in `.config`, `.config/mise`,
/// `.config/mise/conf.d`, `mise` or `.mise` belong to the folder above.
fn project_root(file: &Path) -> PathBuf {
    let base = |path: &Path| {
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let up = |path: &Path| {
        path.parent()
            .map_or_else(|| path.to_path_buf(), Path::to_path_buf)
    };
    let mut dir = up(file);
    let mut name = base(file);
    if base(&dir) == "conf.d" && base(&up(&dir)) == "mise" {
        dir = up(&dir);
        "config.toml".clone_into(&mut name);
    }
    match base(&dir).as_str() {
        "mise" | ".mise" if name.starts_with("config") => {
            dir = up(&dir);
            if base(&dir) == ".config" {
                dir = up(&dir);
            }
        }
        ".config" if name.starts_with("mise") => dir = up(&dir),
        _ => {}
    }
    dir
}

/// The Git repositories (folders with a `.git` entry) under `root`, down to
/// [`SEARCH_DEPTH`], without entering a repository found, a link, a folder
/// the rules skip or a cache the rules name.
#[must_use]
pub fn repositories(root: &Path, rules: &Rules) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![(root.to_path_buf(), 0_usize)];
    for _ in 0..MAX_FOLDERS {
        let Some((folder, depth)) = pending.pop() else {
            break;
        };
        if std::fs::symlink_metadata(folder.join(".git")).is_ok() {
            found.push(folder);
            continue;
        }
        if depth >= SEARCH_DEPTH {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if rules.skip.contains(&name) || rules.names.contains(&name) {
                continue;
            }
            pending.push((entry.path(), depth.saturating_add(1)));
        }
    }
    found.sort();
    found
}

/// Sorts `roots`, removes repeats, and removes each root inside another,
/// whose scan already covers it.
#[must_use]
pub fn drop_nested(mut roots: Vec<PathBuf>) -> Vec<PathBuf> {
    roots.sort();
    roots.dedup();
    let mut out: Vec<PathBuf> = Vec::new();
    for root in roots {
        if !out.iter().any(|kept| root.starts_with(kept)) {
            out.push(root);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mise_configs_map_to_their_projects() {
        assert_eq!(
            project_root(Path::new("/p/a/mise.toml")),
            PathBuf::from("/p/a")
        );
        assert_eq!(
            project_root(Path::new("/p/a/.config/mise.toml")),
            PathBuf::from("/p/a")
        );
        assert_eq!(
            project_root(Path::new("/p/a/.config/mise/config.toml")),
            PathBuf::from("/p/a")
        );
        assert_eq!(
            project_root(Path::new("/p/a/.config/mise/conf.d/x.toml")),
            PathBuf::from("/p/a")
        );
        assert_eq!(
            project_root(Path::new("/p/a/.mise/config.toml")),
            PathBuf::from("/p/a")
        );
        assert_eq!(
            project_root(Path::new("/p/mise/mise.toml")),
            PathBuf::from("/p/mise")
        );
    }

    #[test]
    fn tracked_configs_give_roots_and_leave_out_global_ones() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let tracked = home.join(".local/state/mise/tracked-configs");
        std::fs::create_dir_all(&tracked).unwrap();
        let config_dir = home.join(".config/mise");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::write(config_dir.join("config.toml"), "").unwrap();
        let app = home.join("code/app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("mise.toml"), "").unwrap();
        std::os::unix::fs::symlink(app.join("mise.toml"), tracked.join("a")).unwrap();
        std::os::unix::fs::symlink(config_dir.join("config.toml"), tracked.join("b")).unwrap();
        std::os::unix::fs::symlink(home.join("gone.toml"), tracked.join("c")).unwrap();
        let dirs = MiseDirs {
            tracked_configs: tracked,
            config_dir,
            home,
        };
        let found = mise_projects(&dirs);
        assert_eq!(found.roots, vec![app]);
        assert_eq!(found.broken, 1);
    }

    #[test]
    fn repositories_are_found_without_entering_them_or_caches() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for repo in [
            "a",
            "b/c",
            "a/inner",
            "node_modules/dep",
            "x/y/z/w/v/u/t/deep",
        ] {
            std::fs::create_dir_all(root.join(repo).join(".git")).unwrap();
        }
        let rules = Rules::defaults().unwrap();
        let found = repositories(root, &rules);
        assert_eq!(found, vec![root.join("a"), root.join("b/c")]);
        let nested = drop_nested(vec![root.join("a/inner"), root.join("a"), root.join("a")]);
        assert_eq!(nested, vec![root.join("a")]);
    }
}
