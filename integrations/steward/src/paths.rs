//! Where things live.
//!
//! The database and the settings follow the XDG directories. The daemon's own
//! files that matter only while it runs (its lock, the status file) live in
//! the runtime directory, which is cleared at logout.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The environment that decides where things live, read once.
#[derive(Clone, Debug, Default)]
pub struct Env {
    pub home: Option<OsString>,
    pub xdg_data_home: Option<OsString>,
    pub xdg_config_home: Option<OsString>,
    pub xdg_runtime_dir: Option<OsString>,
    /// Overrides the whole runtime directory, for tests and for running a
    /// second copy beside the real one without sharing its lock or status file.
    pub steward_runtime_dir: Option<OsString>,
}

impl Env {
    /// The process's own environment.
    #[must_use]
    pub fn from_process() -> Self {
        let var = |name: &str| std::env::var_os(name);
        Self {
            home: var("HOME"),
            xdg_data_home: var("XDG_DATA_HOME"),
            xdg_config_home: var("XDG_CONFIG_HOME"),
            xdg_runtime_dir: var("XDG_RUNTIME_DIR"),
            steward_runtime_dir: var("STEWARD_RUNTIME_DIR"),
        }
    }
}

/// Why the directories could not be worked out.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PathsError {
    #[error("cannot tell where your files are: neither HOME nor {0} is set")]
    NoHome(&'static str),
    #[error("cannot tell where the runtime directory is: XDG_RUNTIME_DIR is not set")]
    NoRuntime,
}

/// The three directories steward keeps things in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    data: PathBuf,
    config: PathBuf,
    runtime: PathBuf,
}

/// A directory from the environment, if it is one the XDG rules accept: set,
/// not empty, and absolute.
fn absolute(value: Option<&OsString>) -> Option<PathBuf> {
    let path = PathBuf::from(value?);
    path.is_absolute().then_some(path)
}

impl Paths {
    /// The directories for this process's environment.
    ///
    /// # Errors
    ///
    /// When neither the XDG variable nor `HOME` says where to put the data
    /// and the settings, or no runtime directory is set.
    pub fn from_process() -> Result<Self, PathsError> {
        Self::resolve(&Env::from_process())
    }

    /// The directories for the environment `env`.
    ///
    /// # Errors
    ///
    /// As [`Paths::from_process`].
    pub fn resolve(env: &Env) -> Result<Self, PathsError> {
        let home = absolute(env.home.as_ref());
        let under_home = |dir: &str| home.as_ref().map(|home| home.join(dir));
        let data = absolute(env.xdg_data_home.as_ref())
            .or_else(|| under_home(".local/share"))
            .ok_or(PathsError::NoHome("XDG_DATA_HOME"))?;
        let config = absolute(env.xdg_config_home.as_ref())
            .or_else(|| under_home(".config"))
            .ok_or(PathsError::NoHome("XDG_CONFIG_HOME"))?;
        let runtime = absolute(env.steward_runtime_dir.as_ref())
            .or_else(|| absolute(env.xdg_runtime_dir.as_ref()).map(|dir| dir.join("steward")))
            .ok_or(PathsError::NoRuntime)?;
        Ok(Self {
            data: data.join("steward"),
            config: config.join("steward"),
            runtime,
        })
    }

    /// The directory the database lives in.
    #[must_use]
    pub fn data_dir(&self) -> &Path {
        &self.data
    }

    /// The directory the settings live in.
    #[must_use]
    pub fn config_dir(&self) -> &Path {
        &self.config
    }

    /// The directory the daemon keeps its lock and status file in.
    #[must_use]
    pub fn runtime_dir(&self) -> &Path {
        &self.runtime
    }

    /// The database.
    #[must_use]
    pub fn database(&self) -> PathBuf {
        self.data.join("steward.db")
    }

    /// The settings, which are optional.
    #[must_use]
    pub fn config_file(&self) -> PathBuf {
        self.config.join("config.toml")
    }

    /// The daily limits, which `steward limit` writes.
    #[must_use]
    pub fn limits_file(&self) -> PathBuf {
        self.config.join("limits.toml")
    }

    /// The file whose lock says a daemon is running.
    #[must_use]
    pub fn lock_file(&self) -> PathBuf {
        self.runtime.join("daemon.lock")
    }

    /// The daemon's status, as JSON, for anything that would rather watch a
    /// file than ask.
    #[must_use]
    pub fn status_file(&self) -> PathBuf {
        self.runtime.join("status.json")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Env {
        let get = |name: &str| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        };
        Env {
            home: get("HOME"),
            xdg_data_home: get("XDG_DATA_HOME"),
            xdg_config_home: get("XDG_CONFIG_HOME"),
            xdg_runtime_dir: get("XDG_RUNTIME_DIR"),
            steward_runtime_dir: get("STEWARD_RUNTIME_DIR"),
        }
    }

    #[test]
    fn without_xdg_variables_everything_is_under_home() {
        let paths = Paths::resolve(&env(&[
            ("HOME", "/home/a"),
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
        ]))
        .unwrap();
        assert_eq!(
            paths.database(),
            Path::new("/home/a/.local/share/steward/steward.db")
        );
        assert_eq!(
            paths.limits_file(),
            Path::new("/home/a/.config/steward/limits.toml")
        );
        assert_eq!(
            paths.status_file(),
            Path::new("/run/user/1000/steward/status.json")
        );
        assert_eq!(
            paths.lock_file(),
            Path::new("/run/user/1000/steward/daemon.lock")
        );
    }

    #[test]
    fn the_xdg_variables_win_when_they_are_absolute() {
        let paths = Paths::resolve(&env(&[
            ("HOME", "/home/a"),
            ("XDG_DATA_HOME", "/data"),
            ("XDG_CONFIG_HOME", "relative/is/ignored"),
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
        ]))
        .unwrap();
        assert_eq!(paths.data_dir(), Path::new("/data/steward"));
        assert_eq!(paths.config_dir(), Path::new("/home/a/.config/steward"));
    }

    #[test]
    fn the_runtime_override_replaces_the_whole_directory() {
        let paths = Paths::resolve(&env(&[
            ("HOME", "/home/a"),
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
            ("STEWARD_RUNTIME_DIR", "/scratch/run"),
        ]))
        .unwrap();
        assert_eq!(paths.runtime_dir(), Path::new("/scratch/run"));
    }

    #[test]
    fn missing_pieces_are_said_not_guessed() {
        assert_eq!(
            Paths::resolve(&env(&[("XDG_RUNTIME_DIR", "/run/user/1000")])),
            Err(PathsError::NoHome("XDG_DATA_HOME"))
        );
        assert_eq!(
            Paths::resolve(&env(&[("HOME", "/home/a")])),
            Err(PathsError::NoRuntime)
        );
    }
}
