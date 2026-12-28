//! Taking a conversation out of a tool's database: the one removal that is
//! not a file going to the Trash.
//!
//! It is done only when the tool is not running (no process of that name, and
//! none holding the database open), only after each database it touches has
//! been copied whole to a backup (`VACUUM INTO`, a consistent copy), and only
//! when the database's schema is the one this crate knows: every column that
//! names a thread or session is one it either clears or knowingly leaves. Each
//! database's rows go in one transaction. It cannot be undone from the
//! journal; the backups are how it is undone.

use crate::Error;
use crate::model::{Conversation, Removal, Tool};
use crate::procs;
use rusqlite::Connection;
use serde::Serialize;
use std::path::{Path, PathBuf};

/// What [`forget`] did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Forgotten {
    /// The databases rows were taken from.
    pub databases: Vec<PathBuf>,
    /// The copy of each, made first: copy one back over its database (with
    /// the tool closed) to undo.
    pub backups: Vec<PathBuf>,
    /// Rows removed, all databases together.
    pub rows: u64,
}

/// What one database is cleared of.
struct Spec {
    path: PathBuf,
    /// Columns whose name ends with this name a thread or session.
    suffix: &'static str,
    /// `(table, column)`: rows where the column is the id are removed.
    clear: &'static [(&'static str, &'static str)],
    /// `(table, column)`: columns that name a thread but are left alone.
    leave: &'static [(&'static str, &'static str)],
}

const CODEX_STATE: &[(&str, &str)] = &[
    ("threads", "id"),
    ("thread_dynamic_tools", "thread_id"),
    ("thread_attachments", "thread_id"),
    ("guardian_review_feedback", "thread_id"),
    ("thread_read_receipts", "thread_id"),
    ("thread_spawn_edges", "child_thread_id"),
    ("thread_spawn_edges", "parent_thread_id"),
];
const CODEX_STATE_LEAVE: &[(&str, &str)] = &[
    ("threads", "attached_thread_parent_id"),
    ("rollout_migration_state", "last_checked_thread_id"),
];
const CODEX_HISTORY: &[(&str, &str)] = &[
    ("thread_items", "thread_id"),
    ("thread_turns", "thread_id"),
    ("thread_realtime_items", "thread_id"),
    ("thread_history_projection_state", "thread_id"),
];
const CODEX_GOALS: &[(&str, &str)] = &[
    ("thread_goals", "thread_id"),
    ("thread_goal_continuation_deferrals", "thread_id"),
];
const CODEX_QUEUE: &[(&str, &str)] = &[
    ("queued_items", "thread_id"),
    ("queued_thread_revisions", "thread_id"),
];
const OPENCODE: &[(&str, &str)] = &[
    ("part", "session_id"),
    ("message", "session_id"),
    ("todo", "session_id"),
    ("session_share", "session_id"),
    ("session_message", "session_id"),
    ("session_part", "session_id"),
    ("session_inbox", "session_id"),
    ("instruction_entry", "session_id"),
    ("instruction_state", "session_id"),
    ("blob_ref", "session_id"),
    ("session_v2", "id"),
    ("session", "id"),
];
const OPENCODE_LEAVE: &[(&str, &str)] = &[("job", "session_id"), ("automation", "session_id")];

/// The programs that must not be running.
fn programs(tool: Tool) -> &'static [&'static str] {
    match tool {
        Tool::Codex => &["codex", "codex-app-server", "Codex"],
        Tool::OpenCode => &["opencode", "opencode-cli"],
        _ => &[],
    }
}

fn specs(conversation: &Conversation) -> Result<Vec<Spec>, Error> {
    let database = conversation
        .database
        .clone()
        .ok_or_else(|| Error::Refused("it is not kept in a database".to_owned()))?;
    match conversation.tool {
        Tool::Codex => {
            let root = database.parent().map(Path::to_path_buf).unwrap_or_default();
            let mut out = Vec::new();
            for (prefix, clear) in [
                ("thread_history", CODEX_HISTORY),
                ("goals", CODEX_GOALS),
                ("queue", CODEX_QUEUE),
            ] {
                if let Some(path) = crate::stores::codex::newest_db(&root, prefix) {
                    out.push(Spec {
                        path,
                        suffix: "thread_id",
                        clear,
                        leave: &[],
                    });
                }
            }
            out.push(Spec {
                path: database,
                suffix: "thread_id",
                clear: CODEX_STATE,
                leave: CODEX_STATE_LEAVE,
            });
            Ok(out)
        }
        Tool::OpenCode => Ok(vec![Spec {
            path: database,
            suffix: "session_id",
            clear: OPENCODE,
            leave: OPENCODE_LEAVE,
        }]),
        other => Err(Error::Refused(format!(
            "{}'s database is not one this crate changes",
            other.label()
        ))),
    }
}

/// Removes `conversation`'s rows from its tool's databases, after copying
/// each to `backup_dir`. Its files, if it has any, are not touched: they are
/// separate items that go to the Trash.
///
/// # Errors
/// When the conversation is not one kept in a database this crate changes,
/// the tool is running, a schema is not the known one, or a backup or the
/// removal fails.
pub fn forget(conversation: &Conversation, backup_dir: &Path) -> Result<Forgotten, Error> {
    forget_with(
        conversation,
        backup_dir,
        Path::new("/proc"),
        jiff::Timestamp::now().as_second(),
    )
}

/// [`forget`], with where `/proc` is and what time it is.
///
/// # Errors
/// As [`forget`].
pub fn forget_with(
    conversation: &Conversation,
    backup_dir: &Path,
    proc: &Path,
    now: i64,
) -> Result<Forgotten, Error> {
    if conversation.removal != Removal::Forget {
        return Err(Error::Refused(format!(
            "{} is not removed from a database",
            conversation.key()
        )));
    }
    let specs = specs(conversation)?;
    refuse_while_running(conversation.tool, &specs, proc)?;
    let mut connections = Vec::new();
    for spec in &specs {
        let conn = Connection::open(&spec.path).map_err(|error| sql(&spec.path, error))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|error| sql(&spec.path, error))?;
        check_schema(&conn, spec)?;
        connections.push(conn);
    }
    std::fs::create_dir_all(backup_dir)
        .map_err(|error| Error::Io(backup_dir.to_path_buf(), error))?;
    let mut done = Forgotten {
        databases: Vec::new(),
        backups: Vec::new(),
        rows: 0,
    };
    for (spec, conn) in specs.iter().zip(&connections) {
        let name = format!(
            "{}-{}-{now}.sqlite",
            crate::util::stem_of(&spec.path),
            crate::util::one_line(&conversation.id, 64).replace(['/', ' '], "_")
        );
        let backup = backup_dir.join(name);
        conn.execute("VACUUM INTO ?1", [backup.to_string_lossy().as_ref()])
            .map_err(|error| sql(&spec.path, error))?;
        done.backups.push(backup);
    }
    for (spec, conn) in specs.iter().zip(connections.iter_mut()) {
        let rows = clear(conn, spec, &conversation.id)?;
        done.rows = done.rows.saturating_add(rows);
        done.databases.push(spec.path.clone());
    }
    Ok(done)
}

fn sql(path: &Path, error: rusqlite::Error) -> Error {
    Error::Db(crate::db::DbError::Sqlite(path.to_path_buf(), error))
}

fn refuse_while_running(tool: Tool, specs: &[Spec], proc: &Path) -> Result<(), Error> {
    let processes = procs::snapshot(proc, true);
    if let Some(process) = procs::named(&processes, programs(tool)).first() {
        return Err(Error::Refused(format!(
            "{} is running: {}",
            tool.label(),
            process.label()
        )));
    }
    for spec in specs {
        if let Some(process) = processes.iter().find(|process| process.uses(&spec.path)) {
            return Err(Error::Refused(format!(
                "{} has {} open",
                process.label(),
                spec.path.display()
            )));
        }
    }
    Ok(())
}

/// Every `(table, column)` in the database whose column ends with the
/// suffix, or is a table's `id` where the spec clears by `id`.
fn columns(conn: &Connection, spec: &Spec) -> Result<Vec<(String, String)>, Error> {
    let error = |error| sql(&spec.path, error);
    let mut tables = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name LIMIT 10000")
        .map_err(error)?;
    let names: Vec<String> = tables
        .query_map([], |row| row.get(0))
        .map_err(error)?
        .flatten()
        .collect();
    let mut out = Vec::new();
    for table in names {
        let mut info = conn
            .prepare("SELECT name FROM pragma_table_info(?1) LIMIT 10000")
            .map_err(error)?;
        let found: Vec<String> = info
            .query_map([&table], |row| row.get(0))
            .map_err(error)?
            .flatten()
            .collect();
        for column in found {
            let by_id = column == "id" && spec.clear.contains(&(table.as_str(), "id"));
            if column.ends_with(spec.suffix) || by_id {
                out.push((table.clone(), column));
            }
        }
    }
    Ok(out)
}

fn check_schema(conn: &Connection, spec: &Spec) -> Result<(), Error> {
    for (table, column) in columns(conn, spec)? {
        let known = |list: &[(&str, &str)]| list.iter().any(|&(t, c)| t == table && c == column);
        if !known(spec.clear) && !known(spec.leave) {
            return Err(Error::Refused(format!(
                "{} has a column this crate does not know ({table}.{column}), so its schema is not understood well enough to change",
                spec.path.display()
            )));
        }
    }
    Ok(())
}

fn clear(conn: &mut Connection, spec: &Spec, id: &str) -> Result<u64, Error> {
    let present = columns(conn, spec)?;
    let transaction = conn.transaction().map_err(|error| sql(&spec.path, error))?;
    let mut rows = 0_u64;
    for &(table, column) in spec.clear {
        if !present.iter().any(|(t, c)| t == table && c == column) {
            continue;
        }
        let statement = format!("DELETE FROM \"{table}\" WHERE \"{column}\" = ?1");
        let removed = transaction
            .execute(&statement, [id])
            .map_err(|error| sql(&spec.path, error))?;
        rows = rows.saturating_add(removed as u64);
    }
    transaction
        .commit()
        .map_err(|error| sql(&spec.path, error))?;
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Listing;

    fn opencode_session(dir: &Path) -> Conversation {
        crate::stores::opencode::tests::fake(dir);
        let mut out = Listing::default();
        crate::stores::opencode::read(dir, &mut out);
        out.conversations
            .into_iter()
            .find(|c| c.id == "s1")
            .unwrap()
    }

    #[test]
    fn a_session_s_rows_go_after_a_backup_and_the_rest_stay() {
        let dir = tempfile::tempdir().unwrap();
        let session = opencode_session(dir.path());
        let empty_proc = dir.path().join("proc");
        std::fs::create_dir_all(&empty_proc).unwrap();
        let backups = dir.path().join("backups");
        let done = forget_with(&session, &backups, &empty_proc, 1_800_000_000).unwrap();
        assert_eq!(done.rows, 6);
        assert_eq!(done.backups.len(), 1);
        let path = session.database.clone().unwrap();
        let conn = Connection::open(&path).unwrap();
        let left: i64 = conn
            .query_row("SELECT count(*) FROM session", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 1);
        let backup = Connection::open(&done.backups[0]).unwrap();
        let kept: i64 = backup
            .query_row("SELECT count(*) FROM part", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kept, 2);
    }

    #[test]
    fn an_unknown_column_or_a_running_tool_refuses() {
        let dir = tempfile::tempdir().unwrap();
        let session = opencode_session(dir.path());
        let path = session.database.clone().unwrap();
        let empty_proc = dir.path().join("proc");
        std::fs::create_dir_all(empty_proc.join("4242")).unwrap();
        std::fs::write(
            empty_proc.join("4242/cmdline"),
            "/usr/bin/opencode\0serve\0",
        )
        .unwrap();
        let running = forget_with(&session, &dir.path().join("b"), &empty_proc, 1);
        assert!(matches!(running, Err(Error::Refused(why)) if why.contains("running")));

        std::fs::remove_dir_all(empty_proc.join("4242")).unwrap();
        Connection::open(&path)
            .unwrap()
            .execute_batch("CREATE TABLE mystery (session_id TEXT)")
            .unwrap();
        let unknown = forget_with(&session, &dir.path().join("b"), &empty_proc, 1);
        assert!(matches!(unknown, Err(Error::Refused(why)) if why.contains("mystery.session_id")));
        let conn = Connection::open(&path).unwrap();
        let left: i64 = conn
            .query_row("SELECT count(*) FROM part", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 2);
    }
}
