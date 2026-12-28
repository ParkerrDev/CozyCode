//! The guard: which paths may be taken away at all.
//!
//! A path may be acted on only when it is absolute and plain (no `.` or `..`),
//! lies inside one of the guard's roots (the home folder, and any root added
//! for a reason, such as the temporary directory), is not a root itself or one
//! of the folders a home is built on (`~/.config`, `~/Pictures`), is not inside
//! a sanctuary (`~/.ssh`, `~/.gnupg`, the keyrings), is not a symbolic link,
//! and matches nothing on the person's ignore list.
//!
//! A path that passes may still hold one that does not: [`Guard::shelters`]
//! says so, and the removals in [`crate::remove`] leave those standing.

use std::path::{Component, Path, PathBuf};

/// Why a path was refused. Each says what to look at.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("{0} is not an absolute, plain path")]
    NotPlain(PathBuf),
    #[error("{0} is outside every folder this may touch")]
    Outside(PathBuf),
    #[error("{0} is a folder a home is built on, and is never taken away itself")]
    Pillar(PathBuf),
    #[error("{0} is inside {1}, which is never touched")]
    Sanctuary(PathBuf, PathBuf),
    #[error("{0} is on the ignore list ({1})")]
    Ignored(PathBuf, String),
    #[error("{0} is a symbolic link")]
    Link(PathBuf),
    #[error("{0} is not there")]
    Missing(PathBuf),
    #[error("{0} could not be looked at: {1}")]
    Unreadable(PathBuf, String),
}

/// The folders under a home that hold others and are never targets
/// themselves: their contents may go, they stay.
const PILLARS: [&str; 18] = [
    ".config",
    ".cache",
    ".local",
    ".local/share",
    ".local/state",
    ".local/bin",
    ".local/lib",
    "Desktop",
    "Documents",
    "Downloads",
    "Music",
    "Pictures",
    "Pictures/Screenshots",
    "Public",
    "Templates",
    "Videos",
    "Dev",
    "Work",
];

/// Folders under a home that nothing here ever enters: keys, secrets, mail.
const SANCTUARIES: [&str; 9] = [
    ".ssh",
    ".gnupg",
    ".password-store",
    ".local/share/keyrings",
    ".pki",
    ".mozilla/firefox/profiles.ini",
    ".config/omarchy",
    ".local/share/omarchy",
    ".local/share/steward",
];

/// Which paths may be acted on.
#[derive(Debug, Clone)]
pub struct Guard {
    home: PathBuf,
    roots: Vec<PathBuf>,
    pillars: Vec<PathBuf>,
    sanctuaries: Vec<PathBuf>,
    ignore: Vec<String>,
}

impl Guard {
    /// A guard for this home, with the home as its only root.
    ///
    /// # Errors
    /// When the home is not an absolute, plain path.
    pub fn new(home: &Path) -> Result<Self, Refusal> {
        if !is_plain(home) || home == Path::new("/") {
            return Err(Refusal::NotPlain(home.to_path_buf()));
        }
        let under = |names: &[&str]| names.iter().map(|name| home.join(name)).collect();
        Ok(Self {
            home: home.to_path_buf(),
            roots: vec![home.to_path_buf()],
            pillars: under(&PILLARS),
            sanctuaries: under(&SANCTUARIES),
            ignore: Vec::new(),
        })
    }

    /// The home this guards.
    #[must_use]
    pub fn home(&self) -> &Path {
        &self.home
    }

    /// Lets paths inside `root` be acted on as well (never `root` itself).
    #[must_use]
    pub fn with_root(mut self, root: &Path) -> Self {
        if is_plain(root) && root != Path::new("/") && !self.roots.iter().any(|known| known == root)
        {
            self.roots.push(root.to_path_buf());
        }
        self
    }

    /// Never touches `path` or anything inside it.
    #[must_use]
    pub fn with_sanctuary(mut self, path: &Path) -> Self {
        if is_plain(path) {
            self.sanctuaries.push(path.to_path_buf());
        }
        self
    }

    /// Never touches a path that matches `pattern`: a path, which covers what
    /// is inside it too, or a glob where `*` is any run of characters and `?`
    /// any one, such as `*/myapp/*.keep`.
    #[must_use]
    pub fn with_ignored(mut self, pattern: &str) -> Self {
        let pattern = pattern.trim().trim_end_matches('/');
        if !pattern.is_empty() {
            self.ignore.push(pattern.to_owned());
        }
        self
    }

    /// Whether `path` may be acted on, by its name alone: nothing on disk is
    /// looked at.
    ///
    /// # Errors
    /// The [`Refusal`] that applies first.
    pub fn allows_name(&self, path: &Path) -> Result<(), Refusal> {
        let owned = || path.to_path_buf();
        if !is_plain(path) {
            return Err(Refusal::NotPlain(owned()));
        }
        if !self
            .roots
            .iter()
            .any(|root| path.starts_with(root) && path != root)
        {
            return Err(Refusal::Outside(owned()));
        }
        if self.pillars.iter().any(|pillar| pillar == path) {
            return Err(Refusal::Pillar(owned()));
        }
        if let Some(sanctuary) = self
            .sanctuaries
            .iter()
            .find(|sanctuary| path.starts_with(sanctuary))
        {
            return Err(Refusal::Sanctuary(owned(), sanctuary.clone()));
        }
        if let Some(pattern) = self
            .ignore
            .iter()
            .find(|pattern| matches_ignore(pattern, path))
        {
            return Err(Refusal::Ignored(owned(), pattern.clone()));
        }
        Ok(())
    }

    /// Whether `path` may be acted on: by name, and on disk it is there and
    /// is not a symbolic link.
    ///
    /// # Errors
    /// The [`Refusal`] that applies first.
    pub fn allows(&self, path: &Path) -> Result<(), Refusal> {
        self.allows_name(path)?;
        match std::fs::symlink_metadata(path) {
            Ok(meta) if meta.file_type().is_symlink() => Err(Refusal::Link(path.to_path_buf())),
            Ok(_) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Err(Refusal::Missing(path.to_path_buf()))
            }
            Err(error) => Err(Refusal::Unreadable(path.to_path_buf(), error.to_string())),
        }
    }

    /// Whether something the guard refuses may lie inside `path`, so that
    /// taking `path` whole would take it too. It errs toward yes.
    #[must_use]
    pub fn shelters(&self, path: &Path) -> bool {
        let inside = |other: &Path| other.starts_with(path) && other != path;
        self.sanctuaries.iter().any(|sanctuary| inside(sanctuary))
            || self.pillars.iter().any(|pillar| inside(pillar))
            || self
                .ignore
                .iter()
                .any(|pattern| pattern_may_be_inside(pattern, path))
    }
}

/// Absolute, and made only of names: no `.`, no `..`.
fn is_plain(path: &Path) -> bool {
    path.is_absolute()
        && path
            .components()
            .all(|part| matches!(part, Component::RootDir | Component::Normal(_)))
}

/// A literal pattern covers its path and everything inside; a glob must match
/// the path, or one of the folders it is in, whole.
fn matches_ignore(pattern: &str, path: &Path) -> bool {
    if !has_wildcard(pattern) {
        return path.starts_with(pattern);
    }
    let text = path.to_string_lossy();
    if glob(pattern, &text) {
        return true;
    }
    path.ancestors()
        .skip(1)
        .take(64)
        .any(|folder| glob(pattern, &folder.to_string_lossy()))
}

/// Whether a pattern could match something strictly inside `path`.
fn pattern_may_be_inside(pattern: &str, path: &Path) -> bool {
    let fixed = pattern.split(['*', '?']).next().unwrap_or_default();
    let folder = path.to_string_lossy();
    if !has_wildcard(pattern) {
        return Path::new(pattern).starts_with(path) && Path::new(pattern) != path;
    }
    // A glob that starts with a wildcard can match anywhere.
    fixed.is_empty()
        || fixed.starts_with(&format!("{folder}/"))
        || folder.starts_with(fixed.trim_end_matches('/'))
}

fn has_wildcard(pattern: &str) -> bool {
    pattern.contains(['*', '?'])
}

/// Matches `text` against `pattern`, where `*` is any run of characters
/// (slashes too) and `?` any one. Iterative, with backtracking to the last
/// star only, so it runs in time proportional to the product of the lengths
/// at worst and never recurses.
#[must_use]
pub fn glob(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut p, mut t) = (0_usize, 0_usize);
    let mut star: Option<(usize, usize)> = None;
    let limit = pattern
        .len()
        .saturating_add(1)
        .saturating_mul(text.len().saturating_add(1));
    for _ in 0..limit {
        if t >= text.len() {
            break;
        }
        match (pattern.get(p), text.get(t)) {
            (Some('*'), _) => {
                star = Some((p, t));
                p = p.saturating_add(1);
            }
            (Some(&want), Some(&got)) if want == '?' || want == got => {
                p = p.saturating_add(1);
                t = t.saturating_add(1);
            }
            _ => match star {
                Some((star_p, star_t)) => {
                    p = star_p.saturating_add(1);
                    t = star_t.saturating_add(1);
                    star = Some((star_p, t));
                }
                None => return false,
            },
        }
    }
    t >= text.len() && pattern.iter().skip(p).all(|&rest| rest == '*')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guard() -> Guard {
        Guard::new(Path::new("/home/me")).unwrap()
    }

    #[test]
    fn only_plain_paths_inside_a_root_and_never_the_root_itself() {
        let guard = guard();
        assert!(guard.allows_name(Path::new("/home/me/.cache/app")).is_ok());
        assert!(matches!(
            guard.allows_name(Path::new("/home/me")),
            Err(Refusal::Outside(_))
        ));
        assert!(matches!(
            guard.allows_name(Path::new("/etc/passwd")),
            Err(Refusal::Outside(_))
        ));
        assert!(matches!(
            guard.allows_name(Path::new("/home/me/../you")),
            Err(Refusal::NotPlain(_))
        ));
        assert!(matches!(
            guard.allows_name(Path::new("relative")),
            Err(Refusal::NotPlain(_))
        ));
        assert!(Guard::new(Path::new("/")).is_err());
    }

    #[test]
    fn pillars_stand_but_what_is_in_them_may_go() {
        let guard = guard();
        assert!(matches!(
            guard.allows_name(Path::new("/home/me/.cache")),
            Err(Refusal::Pillar(_))
        ));
        assert!(matches!(
            guard.allows_name(Path::new("/home/me/Pictures")),
            Err(Refusal::Pillar(_))
        ));
        assert!(
            guard
                .allows_name(Path::new("/home/me/Pictures/Screenshots/a.png"))
                .is_ok()
        );
        assert!(guard.shelters(Path::new("/home/me/.local")));
    }

    #[test]
    fn sanctuaries_are_never_entered() {
        let guard = guard().with_sanctuary(Path::new("/home/me/vault"));
        for path in [
            "/home/me/.ssh/id_ed25519",
            "/home/me/.gnupg",
            "/home/me/vault/x",
        ] {
            assert!(
                matches!(
                    guard.allows_name(Path::new(path)),
                    Err(Refusal::Sanctuary(..))
                ),
                "{path}"
            );
        }
        assert!(guard.shelters(Path::new("/home/me/.local/share")));
    }

    #[test]
    fn the_ignore_list_covers_what_is_inside_and_globs_match_whole_paths() {
        let guard = guard()
            .with_ignored("/home/me/.cache/keep/")
            .with_ignored("*/myapp/*.keep");
        assert!(matches!(
            guard.allows_name(Path::new("/home/me/.cache/keep/a")),
            Err(Refusal::Ignored(..))
        ));
        assert!(matches!(
            guard.allows_name(Path::new("/home/me/x/myapp/a.keep")),
            Err(Refusal::Ignored(..))
        ));
        assert!(
            guard
                .allows_name(Path::new("/home/me/x/myapp/a.kept"))
                .is_ok()
        );
        assert!(guard.shelters(Path::new("/home/me/.cache")));
    }

    #[test]
    fn another_root_is_allowed_inside_but_not_whole() {
        let guard = guard().with_root(Path::new("/tmp"));
        assert!(guard.allows_name(Path::new("/tmp/build-1")).is_ok());
        assert!(guard.allows_name(Path::new("/tmp")).is_err());
    }

    #[test]
    fn a_link_and_a_missing_path_are_refused_on_disk() {
        let home = tempfile::tempdir().unwrap();
        let guard = Guard::new(home.path()).unwrap();
        let real = home.path().join("real");
        std::fs::write(&real, b"x").unwrap();
        let link = home.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(guard.allows(&real).is_ok());
        assert!(matches!(guard.allows(&link), Err(Refusal::Link(_))));
        assert!(matches!(
            guard.allows(&home.path().join("gone")),
            Err(Refusal::Missing(_))
        ));
    }

    #[test]
    fn globs_match_stars_and_question_marks() {
        assert!(glob("*.png", "/a/b.png"));
        assert!(glob("/a/?.png", "/a/b.png"));
        assert!(!glob("/a/?.png", "/a/bb.png"));
        assert!(glob("*", ""));
        assert!(glob("a*b*c", "aXXbYYc"));
        assert!(!glob("a*b*c", "aXXbYY"));
        assert!(glob(&"*a".repeat(20), &"a".repeat(40)));
    }
}
