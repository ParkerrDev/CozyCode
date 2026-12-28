//! T3 Code: threads in `~/.t3/userdata/statev2.sqlite`.
//!
//! T3 Code is event-sourced: `orchestration_v2_events` is the record, and the
//! `orchestration_v2_projection_*` tables are rebuilt from it. Threads are
//! read from `orchestration_v2_projection_threads` (its `payload_json` holds
//! the thread's `worktreePath` and `lineage.parentThreadId`), their folder
//! from `projection_projects.workspace_root`, their messages from
//! `orchestration_v2_projection_messages`, and their context from the latest
//! `orchestration_v2_projection_provider_turns` row's
//! `tokenUsage.usedTokens`. Deleting projection rows would be undone, or
//! contradicted, by the event log, so T3 Code's threads are report-only.

use crate::db;
use crate::model::{ContextSize, Conversation, Listing, Removal, Tool};
use crate::turn::{Role, Turn};
use crate::util;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const MAX_ROWS: i64 = 100_000;

#[derive(Debug, Default)]
struct Stats {
    messages: u64,
    bytes: u64,
    chars: u64,
    used_tokens: Option<u64>,
    prompts: util::Prompts,
}

/// The database under `root` (`~/.t3`).
#[must_use]
pub fn database(root: &Path) -> PathBuf {
    root.join("userdata/statev2.sqlite")
}

/// Lists T3 Code's threads under `root` (`~/.t3`).
pub fn read(root: &Path, out: &mut Listing) {
    let path = database(root);
    if !path.is_file() {
        return;
    }
    if let Err(error) = read_db(&path, out) {
        out.notes.push(format!("T3 Code threads not read: {error}"));
    }
}

fn context_of(stat: &Stats) -> ContextSize {
    stat.used_tokens.map_or(
        ContextSize {
            tokens: util::estimate_tokens(stat.chars),
            estimated: true,
        },
        |tokens| ContextSize {
            tokens,
            estimated: false,
        },
    )
}

fn read_db(path: &Path, out: &mut Listing) -> Result<(), db::DbError> {
    let db = db::open(path)?;
    let mut stats: BTreeMap<String, Stats> = BTreeMap::new();
    message_stats(&db, &mut stats)?;
    turn_tokens(&db, &mut stats)?;
    let mut statement = db
        .conn
        .prepare(
            "SELECT t.thread_id, t.title, t.created_at, t.updated_at, \
             COALESCE(json_extract(t.payload_json, '$.worktreePath'), p.workspace_root), \
             json_extract(t.payload_json, '$.lineage.parentThreadId'), length(t.payload_json) \
             FROM orchestration_v2_projection_threads t \
             LEFT JOIN projection_projects p ON p.project_id = t.project_id \
             WHERE t.deleted_at IS NULL ORDER BY t.thread_id LIMIT ?1",
        )
        .map_err(|error| db.error(error))?;
    let rows = statement
        .query_map([MAX_ROWS], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, i64>(6)?,
            ))
        })
        .map_err(|error| db.error(error))?;
    for (id, title, created, updated, folder, parent, own) in rows.flatten() {
        let stat = stats.remove(&id).unwrap_or_default();
        let context = context_of(&stat);
        out.conversations.push(Conversation {
            tool: Tool::T3Code,
            title: util::title(Some(&title), &stat.prompts),
            id,
            project: folder,
            created: util::parse_time(&created),
            last_activity: util::parse_time(&updated),
            messages: stat.messages,
            partial: false,
            bytes: stat.bytes.saturating_add(own.try_into().unwrap_or(0)),
            context,
            parent,
            files: Vec::new(),
            database: Some(path.to_path_buf()),
            removal: Removal::ReportOnly {
                why: "T3 Code keeps its threads as an event log that its tables are rebuilt from; delete the thread in T3 Code".to_owned(),
            },
            prompts: stat.prompts.sample,
        });
    }
    Ok(())
}

fn message_stats(db: &db::Db, stats: &mut BTreeMap<String, Stats>) -> Result<(), db::DbError> {
    let mut statement = db
        .conn
        .prepare(
            "SELECT thread_id, role, length(payload_json), json_extract(payload_json, '$.text') \
             FROM orchestration_v2_projection_messages ORDER BY thread_id, created_at LIMIT ?1",
        )
        .map_err(|error| db.error(error))?;
    let rows = statement
        .query_map([MAX_ROWS.saturating_mul(4)], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })
        .map_err(|error| db.error(error))?;
    for (id, role, bytes, text) in rows.flatten() {
        let stat = stats.entry(id).or_default();
        stat.messages = stat.messages.saturating_add(1);
        stat.bytes = stat.bytes.saturating_add(bytes.try_into().unwrap_or(0));
        let text = text.unwrap_or_default();
        stat.chars = stat.chars.saturating_add(text.len() as u64);
        if role == "user" {
            stat.prompts.push(&text);
        }
    }
    Ok(())
}

fn turn_tokens(db: &db::Db, stats: &mut BTreeMap<String, Stats>) -> Result<(), db::DbError> {
    let mut statement = db
        .conn
        .prepare(
            "SELECT thread_id, max(ordinal), json_extract(payload_json, '$.tokenUsage.usedTokens') \
             FROM orchestration_v2_projection_provider_turns GROUP BY thread_id LIMIT ?1",
        )
        .map_err(|error| db.error(error))?;
    let rows = statement
        .query_map([MAX_ROWS], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<i64>>(2)?))
        })
        .map_err(|error| db.error(error))?;
    for (id, tokens) in rows.flatten() {
        stats.entry(id).or_default().used_tokens = tokens.and_then(|tokens| tokens.try_into().ok());
    }
    Ok(())
}

/// Which thread each worktree folder belongs to: `(folder, thread id)`.
#[must_use]
pub fn worktrees(root: &Path) -> Vec<(String, String)> {
    let Ok(db) = db::open(&database(root)) else {
        return Vec::new();
    };
    let Ok(mut statement) = db.conn.prepare(
        "SELECT json_extract(payload_json, '$.worktreePath'), thread_id \
         FROM orchestration_v2_projection_threads \
         WHERE deleted_at IS NULL AND json_extract(payload_json, '$.worktreePath') IS NOT NULL LIMIT ?1",
    ) else {
        return Vec::new();
    };
    statement
        .query_map([MAX_ROWS], |row| Ok((row.get(0)?, row.get(1)?)))
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

/// The messages of a thread, for a merge.
#[must_use]
pub fn transcript(conversation: &Conversation) -> Vec<Turn> {
    let mut turns = Vec::new();
    let Some(path) = &conversation.database else {
        return turns;
    };
    let Ok(db) = db::open(path) else {
        return turns;
    };
    let Ok(mut statement) = db.conn.prepare(
        "SELECT role, json_extract(payload_json, '$.text') FROM orchestration_v2_projection_messages \
         WHERE thread_id = ?1 ORDER BY created_at LIMIT ?2",
    ) else {
        return turns;
    };
    let Ok(rows) = statement.query_map(rusqlite::params![conversation.id, MAX_ROWS], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
    }) else {
        return turns;
    };
    for (role, text) in rows.flatten() {
        let role = if role == "user" {
            Role::User
        } else {
            Role::Assistant
        };
        crate::merge::push_turn(
            &mut turns,
            Turn {
                role,
                text: text.unwrap_or_default(),
                tools: Vec::new(),
            },
        );
    }
    turns
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn threads_are_listed_and_never_offered() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("userdata")).unwrap();
        let conn = rusqlite::Connection::open(database(dir.path())).unwrap();
        conn.execute_batch(
            "CREATE TABLE orchestration_v2_projection_threads (thread_id TEXT, project_id TEXT, title TEXT, \
               created_at TEXT, updated_at TEXT, deleted_at TEXT, payload_json TEXT);
             CREATE TABLE projection_projects (project_id TEXT, workspace_root TEXT);
             CREATE TABLE orchestration_v2_projection_messages (thread_id TEXT, role TEXT, created_at TEXT, payload_json TEXT);
             CREATE TABLE orchestration_v2_projection_provider_turns (thread_id TEXT, ordinal INTEGER, payload_json TEXT);
             INSERT INTO projection_projects VALUES ('p', '/home/me/app');
             INSERT INTO orchestration_v2_projection_threads VALUES ('t', 'p', 'Blue bar', '2026-10-01T00:00:00Z', '2026-10-02T00:00:00Z', NULL, '{\"worktreePath\":\"/home/me/.t3/scratch/x\"}');
             INSERT INTO orchestration_v2_projection_messages VALUES ('t', 'user', '1', '{\"text\":\"make it blue\"}');
             INSERT INTO orchestration_v2_projection_provider_turns VALUES ('t', 1, '{\"tokenUsage\":{\"usedTokens\":10}}');
             INSERT INTO orchestration_v2_projection_provider_turns VALUES ('t', 2, '{\"tokenUsage\":{\"usedTokens\":99}}');",
        )
        .unwrap();
        drop(conn);
        let mut out = Listing::default();
        read(dir.path(), &mut out);
        let thread = out.conversations.first().unwrap();
        assert_eq!(thread.title, "Blue bar");
        assert_eq!(thread.project.as_deref(), Some("/home/me/.t3/scratch/x"));
        assert_eq!(thread.context.tokens, 99);
        assert!(matches!(thread.removal, Removal::ReportOnly { .. }));
        assert_eq!(transcript(thread).len(), 1);
        assert_eq!(worktrees(dir.path()).len(), 1);
    }
}
