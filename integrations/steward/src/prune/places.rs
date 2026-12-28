//! Where prune keeps its files, and the scanners' [`reclaim::Context`].
//!
//! `prune.db` sits beside `steward.db` in the data folder, its own file: the
//! daemon is the one writer of `steward.db`, and prune never writes there.
//! The journal of what was taken away, and the backups of agents' databases,
//! live in the state folder.

use reclaim::{Context, Guard};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Why the places could not be worked out.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PlacesError {
    #[error("cannot tell where your files are: HOME is not set to an absolute path")]
    NoHome,
    #[error("the home folder {0} cannot be guarded: {1}")]
    Guard(PathBuf, String),
}

/// The folders prune reads and writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Places {
    /// The home folder.
    pub home: PathBuf,
    /// `$XDG_CONFIG_HOME`, or `~/.config`.
    pub config_home: PathBuf,
    /// `$XDG_DATA_HOME`, or `~/.local/share`.
    pub data_home: PathBuf,
    /// `$XDG_CACHE_HOME`, or `~/.cache`.
    pub cache_home: PathBuf,
    /// `$XDG_STATE_HOME`, or `~/.local/state`.
    pub state_home: PathBuf,
    /// Where prune's own data is: `$STEWARD_PRUNE_DATA`, or steward's
    /// data folder. The override runs a second copy beside the real one,
    /// scanning the real machine without touching the real `prune.db`.
    pub prune_data: PathBuf,
    /// Where prune's own state is: `$STEWARD_PRUNE_STATE`, or steward's
    /// state folder.
    pub prune_state: PathBuf,
}

fn absolute(value: Option<OsString>) -> Option<PathBuf> {
    let path = PathBuf::from(value?);
    path.is_absolute().then_some(path)
}

impl Places {
    /// The places for this process's environment.
    ///
    /// # Errors
    ///
    /// When `HOME` is not an absolute path.
    pub fn from_process() -> Result<Self, PlacesError> {
        let var = |name: &str| absolute(std::env::var_os(name));
        let home = var("HOME").ok_or(PlacesError::NoHome)?;
        let data_home = var("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share"));
        let state_home = var("XDG_STATE_HOME").unwrap_or_else(|| home.join(".local/state"));
        Ok(Self {
            config_home: var("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config")),
            cache_home: var("XDG_CACHE_HOME").unwrap_or_else(|| home.join(".cache")),
            prune_data: var("STEWARD_PRUNE_DATA").unwrap_or_else(|| data_home.join("steward")),
            prune_state: var("STEWARD_PRUNE_STATE").unwrap_or_else(|| state_home.join("steward")),
            data_home,
            state_home,
            home,
        })
    }

    /// Every folder at its default under `home`: for tests.
    #[must_use]
    pub fn under(home: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
            config_home: home.join(".config"),
            data_home: home.join(".local/share"),
            cache_home: home.join(".cache"),
            state_home: home.join(".local/state"),
            prune_data: home.join(".local/share/steward"),
            prune_state: home.join(".local/state/steward"),
        }
    }

    /// prune's data folder.
    #[must_use]
    pub fn data_dir(&self) -> PathBuf {
        self.prune_data.clone()
    }

    /// The proposals database.
    #[must_use]
    pub fn prune_db(&self) -> PathBuf {
        self.data_dir().join("prune.db")
    }

    /// The daemon's database, which prune only reads.
    #[must_use]
    pub fn steward_db(&self) -> PathBuf {
        self.data_home.join("steward/steward.db")
    }

    /// prune's state folder.
    #[must_use]
    pub fn state_dir(&self) -> PathBuf {
        self.prune_state.clone()
    }

    /// The journal of everything taken away.
    #[must_use]
    pub fn journal(&self) -> PathBuf {
        self.state_dir().join("journal.jsonl")
    }

    /// Where agents' databases are copied before rows are taken out.
    #[must_use]
    pub fn backups(&self) -> PathBuf {
        self.state_dir().join("backups")
    }

    /// Where merged conversations are written.
    #[must_use]
    pub fn conversations(&self) -> PathBuf {
        self.data_dir().join("conversations")
    }

    /// The cache rules for `caches.project` and `caches.global`.
    #[must_use]
    pub fn cache_rules(&self) -> PathBuf {
        self.config_home.join("steward/caches.toml")
    }

    /// The guard every scan and every removal uses: the home as its root,
    /// Omarchy Cleaner's cache rules, steward's own folders as
    /// sanctuaries, and each of the person's keep patterns ignored.
    ///
    /// # Errors
    ///
    /// When the home is not an absolute, plain path.
    pub fn guard(&self, keep: &[String]) -> Result<Guard, PlacesError> {
        let guard = Guard::new(&self.home)
            .map_err(|why| PlacesError::Guard(self.home.clone(), why.to_string()))?;
        let mut guard = sweep::protect(guard, &self.cache_home)
            .with_sanctuary(&self.data_home.join("steward"))
            .with_sanctuary(&self.state_home.join("steward"))
            .with_sanctuary(&self.prune_data)
            .with_sanctuary(&self.prune_state);
        for pattern in keep {
            guard = guard.with_ignored(pattern);
        }
        Ok(guard)
    }

    /// The context scanners are handed, at `now`.
    ///
    /// # Errors
    ///
    /// As [`Places::guard`].
    pub fn context(&self, now: i64, keep: &[String]) -> Result<Context, PlacesError> {
        Ok(Context {
            home: self.home.clone(),
            config_home: self.config_home.clone(),
            data_home: self.data_home.clone(),
            cache_home: self.cache_home.clone(),
            state_home: self.state_home.clone(),
            now,
            guard: self.guard(keep)?,
        })
    }
}

/// The context for source `name`: `caches.global` may also offer old entries
/// of the temporary folder, so its guard has that as a root.
#[must_use]
pub fn context_for(name: &str, base: &Context) -> Context {
    if name != "caches.global" {
        return base.clone();
    }
    let tmp = std::env::temp_dir();
    let mut context = base.clone();
    context.guard = context.guard.with_root(&tmp);
    if tmp != Path::new("/tmp") {
        context.guard = context.guard.with_root(Path::new("/tmp"));
    }
    context
}

/// Now, in seconds since the epoch.
#[must_use]
pub fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prune_keeps_its_own_files_beside_stewards_and_guards_them() {
        let places = Places::under(Path::new("/home/me"));
        assert_eq!(
            places.prune_db(),
            Path::new("/home/me/.local/share/steward/prune.db")
        );
        assert_eq!(
            places.journal(),
            Path::new("/home/me/.local/state/steward/journal.jsonl")
        );
        let guard = places.guard(&["/home/me/keep/*".to_owned()]).unwrap();
        assert!(guard.allows_name(Path::new("/home/me/x.png")).is_ok());
        assert!(guard.allows_name(Path::new("/home/me/keep/x.png")).is_err());
        assert!(guard.allows_name(&places.journal()).is_err());
        assert!(
            guard
                .allows_name(Path::new("/home/me/.cache/omarchy/x"))
                .is_err()
        );
    }

    #[test]
    fn only_the_global_caches_may_reach_the_temporary_folder() {
        let places = Places::under(Path::new("/home/me"));
        let base = places.context(0, &[]).unwrap();
        let tmp = Path::new("/tmp/old-thing");
        assert!(base.guard.allows_name(tmp).is_err());
        assert!(
            context_for("caches.global", &base)
                .guard
                .allows_name(tmp)
                .is_ok()
        );
        assert!(
            context_for("usage.files", &base)
                .guard
                .allows_name(tmp)
                .is_err()
        );
    }
}
