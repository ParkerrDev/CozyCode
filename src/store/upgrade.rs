//! Inspect the committed layout and the processes still using it together.
//! A running row alone can also be the remains of a crashed worker.
use super::{SCHEMA_VERSION, Store, declarations, schema_version};
use crate::{Result, check, lock::Lock};
use rusqlite::{Connection, OpenFlags};
use std::{fs::File, io::ErrorKind, path::Path};

fn held(path: &Path) -> Result<bool> {
    let file = match File::open(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        other => other?,
    };
    match Lock::acquire(file) {
        Ok(_) => Ok(false),
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

#[derive(Default)]
struct Owners {
    working: bool,
    abandoned: bool,
}

fn owners(folder: &Path, db: &Connection) -> Result<Owners> {
    let mut owners = Owners::default();
    if db.table_exists(Some("main"), "threads")? {
        let mut query = db.prepare("SELECT id FROM threads WHERE status='running' LIMIT 4097")?;
        for (index, id) in query.query_map([], |r| r.get::<_, i64>(0))?.enumerate() {
            let id = id?;
            check(index < 4096, "Too many active threads to check safely")?;
            if held(&folder.join(format!("thread-{id}.lock")))? {
                owners.working = true;
            } else {
                owners.abandoned = true;
            }
        }
    }
    Ok(owners)
}

pub(super) fn needs_recovery(folder: &Path, db: &Connection) -> Result<bool> {
    Ok(owners(folder, db)?.abandoned)
}

pub(super) fn allow_migration(folder: &Path, db: &Connection) -> Result<()> {
    check(
        !owners(folder, db)?.working,
        "This database upgrade needs the running agents to finish. Retry when they finish.",
    )?;
    check(
        !open_session(folder)?,
        "Close the older CozyCode windows and terminals before this database upgrade.",
    )
}

pub(super) fn open_session(folder: &Path) -> Result<bool> {
    for kind in ["desktop", "terminal"] {
        for slot in 1..=16 {
            if held(&folder.join(format!("{kind}-{slot}.lock")))? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

impl Store {
    /// Check a candidate build against the existing workspace without creating,
    /// migrating, recovering or claiming any of its turns.
    /// # Errors
    /// Returns an error for an unreadable, unknown or busy migration.
    pub fn check_update_at(folder: &Path) -> Result<()> {
        if !folder.join("state.db").try_exists()? {
            return Ok(());
        }
        let mut db =
            Connection::open_with_flags(folder.join("state.db"), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let tx = db.transaction()?;
        let version = schema_version(&tx)?;
        super::compatibility(&tx, Some(folder))?;
        if !declarations::inspect(&tx, version)? || version != SCHEMA_VERSION {
            allow_migration(folder, &tx)?;
        }
        Ok(())
    }

    /// Check the same workspace the replacement desktop will open.
    /// # Errors
    /// Returns a configuration or compatibility error.
    pub fn check_update() -> Result<()> {
        let home =
            Self::home().ok_or_else(|| crate::Error::Invalid("Missing workspace folder".into()))?;
        Self::check_update_at(&home)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Error,
        session::{Client, Session},
    };
    use anyhow::Result;

    #[test]
    fn a_healthy_worker_does_not_require_the_writer_to_reopen() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::at(dir.path())?;
        let lock = store.lock(1)?;
        let db = store.writer()?;
        db.execute_batch(
            "INSERT INTO threads(id,project,provider,status) VALUES(1,1,'Test','running');
            INSERT INTO live_turns(thread) VALUES(1); BEGIN IMMEDIATE;",
        )?;
        Store::check_update_at(dir.path())?;
        let reopened = Store::at(dir.path())?;
        assert!(reopened.inspect(1)?.running());
        db.execute_batch("ROLLBACK")?;
        drop(lock);
        Store::check_update_at(dir.path())?;
        assert!(store.inspect(1)?.running());
        assert_eq!(Store::at(dir.path())?.inspect(1)?.status, "stopped");
        Ok(())
    }

    #[test]
    fn a_migration_waits_for_workers_and_windows_but_not_stale_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::at(dir.path())?;
        let db = store.writer()?;
        let worker = store.lock(1)?;
        db.execute_batch(
            "INSERT INTO threads(id,project,provider,status) VALUES(1,1,'Test','running');
            INSERT INTO live_turns(thread) VALUES(1); DROP INDEX transcript;",
        )?;
        assert!(Store::check_update_at(dir.path()).is_err());
        assert!(Store::at(dir.path()).is_err());
        let session = Session::reserve(&store, Client::Desktop)?;
        drop(worker);
        assert!(Store::check_update_at(dir.path()).is_err());
        drop(session);
        Store::check_update_at(dir.path())?;
        let missing = || {
            db.query_row(
                "SELECT count(*)=0 FROM sqlite_schema WHERE name='transcript'",
                [],
                |r| r.get::<_, bool>(0),
            )
        };
        assert!(missing()?);
        Store::at(dir.path())?;
        assert!(!missing()?);
        Ok(())
    }

    #[test]
    fn candidate_rejects_a_future_database_without_changing_it() -> Result<()> {
        let dir = tempfile::tempdir()?;
        Store::check_update_at(dir.path())?;
        assert!(!dir.path().join("state.db").exists());
        let store = Store::at(dir.path())?;
        let db = store.writer()?;
        db.execute_batch("PRAGMA user_version=99;")?;
        assert!(matches!(
            Store::check_update_at(dir.path()),
            Err(Error::Incompatible)
        ));
        assert_eq!(
            db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))?,
            99
        );
        Ok(())
    }
}
