//! Opening a tool's SQLite database to read it, without changing it.
//!
//! A database is opened read-only. When that is not safe or does not work (a
//! write-ahead log with no shared-memory file beside it, which a reader would
//! have to create, or a database the tool holds locked), the database and its
//! log are copied to a temporary folder first and the copy is read.

use rusqlite::{Connection, OpenFlags};
use std::io::Read;
use std::path::{Path, PathBuf};

/// An open database, and the temporary copy behind it if one was made.
pub struct Db {
    pub conn: Connection,
    /// The database as the tool keeps it.
    pub path: PathBuf,
    _copy: Option<tempfile::TempDir>,
}

/// Why a database could not be read.
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("{0}: {1}")]
    Io(PathBuf, std::io::Error),
    #[error("{0}: {1}")]
    Sqlite(PathBuf, rusqlite::Error),
}

/// Opens `path` to read.
///
/// # Errors
/// When neither the database nor a copy of it can be opened.
pub fn open(path: &Path) -> Result<Db, DbError> {
    if !needs_copy(path)
        && let Ok(conn) = open_read_only(path)
    {
        return Ok(Db {
            conn,
            path: path.to_path_buf(),
            _copy: None,
        });
    }
    open_copy(path)
}

fn open_read_only(path: &Path) -> rusqlite::Result<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags)?;
    conn.busy_timeout(std::time::Duration::from_secs(2))?;
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |row| {
        row.get::<_, i64>(0)
    })?;
    Ok(conn)
}

/// Whether reading in place would make SQLite create a file beside the
/// database: it is in WAL mode (header bytes 18 and 19 are 2) and its
/// shared-memory file is not there.
fn needs_copy(path: &Path) -> bool {
    let mut header = [0_u8; 20];
    let wal_mode = std::fs::File::open(path)
        .and_then(|mut file| file.read_exact(&mut header))
        .is_ok()
        && header.get(18) == Some(&2);
    wal_mode && !sibling(path, "-shm").exists()
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

fn open_copy(path: &Path) -> Result<Db, DbError> {
    let io = |error| DbError::Io(path.to_path_buf(), error);
    let dir = tempfile::Builder::new()
        .prefix("steward-sessions-")
        .tempdir()
        .map_err(io)?;
    let copy = dir.path().join("copy.sqlite");
    std::fs::copy(path, &copy).map_err(io)?;
    let wal = sibling(path, "-wal");
    if wal.exists() {
        std::fs::copy(&wal, sibling(&copy, "-wal")).map_err(io)?;
    }
    let conn =
        Connection::open(&copy).map_err(|error| DbError::Sqlite(path.to_path_buf(), error))?;
    Ok(Db {
        conn,
        path: path.to_path_buf(),
        _copy: Some(dir),
    })
}

impl Db {
    /// Whether a table is there.
    #[must_use]
    pub fn has_table(&self, table: &str) -> bool {
        self.conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [table],
                |row| row.get::<_, i64>(0),
            )
            .is_ok_and(|count| count > 0)
    }

    /// Wraps an error with the database's path.
    #[must_use]
    pub fn error(&self, error: rusqlite::Error) -> DbError {
        DbError::Sqlite(self.path.clone(), error)
    }
}

/// The database file and the log and shared-memory files beside it that are
/// there.
#[must_use]
pub fn files_of(path: &Path) -> Vec<PathBuf> {
    let mut out = vec![path.to_path_buf()];
    for suffix in ["-wal", "-shm", "-journal"] {
        let other = sibling(path, suffix);
        if other.exists() {
            out.push(other);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_database_is_read_without_being_changed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.sqlite");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("CREATE TABLE t (x); INSERT INTO t VALUES (1);")
            .unwrap();
        drop(conn);
        let before = std::fs::read(&path).unwrap();
        let db = open(&path).unwrap();
        assert!(db.has_table("t"));
        assert!(!db.has_table("u"));
        drop(db);
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn a_wal_database_without_its_shared_memory_is_read_from_a_copy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("w.sqlite");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode = WAL; CREATE TABLE t (x); INSERT INTO t VALUES (7);",
        )
        .unwrap();
        drop(conn);
        let _ = std::fs::remove_file(sibling(&path, "-shm"));
        assert!(needs_copy(&path));
        let db = open(&path).unwrap();
        let value: i64 = db
            .conn
            .query_row("SELECT x FROM t", [], |row| row.get(0))
            .unwrap();
        assert_eq!(value, 7);
        assert!(!sibling(&path, "-shm").exists());
    }
}
