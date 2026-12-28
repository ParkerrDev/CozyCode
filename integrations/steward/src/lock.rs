//! One daemon at a time, and a way for anything else to tell whether there is
//! one.
//!
//! The daemon holds an exclusive lock on a file in the runtime directory for
//! as long as it lives. The kernel drops the lock when the process ends, in
//! whatever way it ends, so the answer is never stale: no process id to
//! check against reuse, no file to clean up after a crash.

use std::fs::File;
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

/// Why the daemon could not take its place.
#[derive(Debug, thiserror::Error)]
pub enum LockError {
    #[error("steward is already running (it holds {})", .0.display())]
    AlreadyRunning(PathBuf),
    #[error("cannot lock {}: {why}", .path.display())]
    Io { path: PathBuf, why: io::Error },
}

/// The daemon's place. Held until dropped.
#[derive(Debug)]
pub struct RunLock {
    _file: File,
}

impl RunLock {
    /// Take the lock at `path`, or say that another daemon has it.
    ///
    /// # Errors
    ///
    /// [`LockError::AlreadyRunning`] if another daemon holds it, or another
    /// error if the file cannot be made or locked.
    pub fn acquire(path: &Path) -> Result<Self, LockError> {
        let fail = |why| LockError::Io {
            path: path.to_path_buf(),
            why,
        };
        if let Some(dir) = path.parent() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .map_err(fail)?;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(path)
            .map_err(fail)?;
        match file.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(LockError::AlreadyRunning(path.to_path_buf()));
            }
            Err(std::fs::TryLockError::Error(why)) => return Err(fail(why)),
        }
        // For a person looking: whose lock this is.
        file.set_len(0).map_err(fail)?;
        writeln!(file, "{}", std::process::id()).map_err(fail)?;
        Ok(Self { _file: file })
    }

    /// Whether a daemon holds the lock at `path` right now.
    #[must_use]
    pub fn is_held(path: &Path) -> bool {
        let Ok(file) = File::open(path) else {
            return false;
        };
        match file.try_lock_shared() {
            Ok(()) => {
                file.unlock().ok();
                false
            }
            Err(std::fs::TryLockError::WouldBlock) => true,
            Err(std::fs::TryLockError::Error(_)) => false,
        }
    }

    /// The process id the lock's holder wrote in it, if it can be read.
    #[must_use]
    pub fn holder(path: &Path) -> Option<u32> {
        std::fs::read_to_string(path).ok()?.trim().parse().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_daemon_is_turned_away_and_the_lock_is_free_again_after() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run").join("daemon.lock");
        assert!(!RunLock::is_held(&path));
        let first = RunLock::acquire(&path).unwrap();
        assert!(RunLock::is_held(&path));
        assert_eq!(RunLock::holder(&path), Some(std::process::id()));
        let second = RunLock::acquire(&path).unwrap_err();
        assert!(matches!(second, LockError::AlreadyRunning(_)), "{second}");
        assert!(second.to_string().contains("already running"), "{second}");
        drop(first);
        // A process forked just now may hold the file open for a moment longer,
        // until it executes its program.
        let mut free = false;
        for _ in 0..200 {
            free = !RunLock::is_held(&path);
            if free {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(free);
        drop(RunLock::acquire(&path).unwrap());
    }
}
