//! Antigravity's command line: `~/.gemini/antigravity-cli`.
//!
//! `conversation_summaries.db` lists the conversations (`title`,
//! `step_count`, `last_modified_time`, `workspace_uris` as a JSON list of
//! `file://` addresses, `parent_conversation_id`). Each conversation is a
//! database of its own, `conversations/<id>.db`, whose `steps` are protocol
//! buffers this crate does not decode, with a `brain/<id>` folder and an
//! `annotations/<id>.pbtxt` beside it. Those files go to the Trash together;
//! the summary row stays until Antigravity next rebuilds its index.

use crate::db;
use crate::model::{ContextSize, Conversation, Listing, Removal, Tool};
use crate::util;
use serde_json::Value;
use std::path::{Path, PathBuf};

const MAX_ROWS: i64 = 50_000;

struct Row {
    id: String,
    title: String,
    steps: i64,
    modified: String,
    input: String,
    workspaces: String,
    parent: String,
}

/// Lists Antigravity's conversations under `root` (`~/.gemini/antigravity-cli`).
pub fn read(root: &Path, out: &mut Listing) {
    let index = root.join("conversation_summaries.db");
    if !index.is_file() {
        return;
    }
    match rows(&index) {
        Ok(rows) => {
            for row in rows {
                out.conversations.push(conversation(root, row));
            }
        }
        Err(error) => out
            .notes
            .push(format!("Antigravity conversations not read: {error}")),
    }
}

fn rows(index: &Path) -> Result<Vec<Row>, db::DbError> {
    let db = db::open(index)?;
    let mut statement = db
        .conn
        .prepare(
            "SELECT conversation_id, title, step_count, last_modified_time, last_user_input_time, \
             workspace_uris, parent_conversation_id FROM conversation_summaries \
             ORDER BY conversation_id LIMIT ?1",
        )
        .map_err(|error| db.error(error))?;
    let rows = statement
        .query_map([MAX_ROWS], |row| {
            Ok(Row {
                id: row.get(0)?,
                title: row.get(1)?,
                steps: row.get(2)?,
                modified: row.get(3)?,
                input: row.get(4)?,
                workspaces: row.get(5)?,
                parent: row.get(6)?,
            })
        })
        .map_err(|error| db.error(error))?;
    Ok(rows.flatten().collect())
}

fn conversation(root: &Path, row: Row) -> Conversation {
    let store = root.join("conversations").join(format!("{}.db", row.id));
    let mut files: Vec<PathBuf> = if store.is_file() {
        db::files_of(&store)
    } else {
        Vec::new()
    };
    for extra in [
        root.join("brain").join(&row.id),
        root.join("annotations").join(format!("{}.pbtxt", row.id)),
    ] {
        if extra.exists() {
            files.push(extra);
        }
    }
    let payload = payload_bytes(&store);
    let project = serde_json::from_str::<Value>(&row.workspaces)
        .ok()
        .and_then(|list| list.get(0).and_then(Value::as_str).map(str::to_owned))
        .map(|uri| uri.trim_start_matches("file://").to_owned());
    let last = util::latest(
        util::parse_time(&row.modified),
        util::parse_time(&row.input),
    );
    Conversation {
        tool: Tool::Antigravity,
        title: util::title(Some(&row.title), &util::Prompts::default()),
        project,
        created: None,
        last_activity: last.or_else(|| util::modified(&store)),
        messages: row.steps.try_into().unwrap_or(0),
        partial: false,
        bytes: util::bytes_of(&files),
        context: ContextSize {
            tokens: util::estimate_tokens(payload),
            estimated: true,
        },
        parent: Some(row.parent).filter(|parent| !parent.is_empty()),
        files,
        database: None,
        removal: Removal::Trash,
        prompts: String::new(),
        id: row.id,
    }
}

fn payload_bytes(store: &Path) -> u64 {
    if !store.is_file() {
        return 0;
    }
    db::open(store)
        .ok()
        .and_then(|db| {
            db.conn
                .query_row(
                    "SELECT COALESCE(sum(length(step_payload)), 0) FROM steps",
                    [],
                    |row| row.get::<_, i64>(0),
                )
                .ok()
        })
        .and_then(|bytes| bytes.try_into().ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_conversation_takes_its_database_and_brain_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("conversations")).unwrap();
        std::fs::create_dir_all(root.join("brain/c1/scratch")).unwrap();
        let conn = rusqlite::Connection::open(root.join("conversation_summaries.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE conversation_summaries (conversation_id TEXT, title TEXT, step_count INTEGER, \
               last_modified_time TEXT, last_user_input_time TEXT, workspace_uris TEXT, parent_conversation_id TEXT);
             INSERT INTO conversation_summaries VALUES ('c1', 'Port the mod', 19, '2026-11-09 19:40:15.8+00:00', \
               '0001-01-01 00:00:00+00:00', '[\"file:///home/me/Work\"]', '');",
        )
        .unwrap();
        let store = rusqlite::Connection::open(root.join("conversations/c1.db")).unwrap();
        store
            .execute_batch(
                "CREATE TABLE steps (step_payload BLOB); INSERT INTO steps VALUES (zeroblob(400));",
            )
            .unwrap();
        drop(store);
        let mut out = Listing::default();
        read(root, &mut out);
        let conversation = out.conversations.first().unwrap();
        assert_eq!(conversation.title, "Port the mod");
        assert_eq!(conversation.project.as_deref(), Some("/home/me/Work"));
        assert_eq!(conversation.messages, 19);
        assert_eq!(conversation.context.tokens, 100);
        assert_eq!(conversation.files.len(), 2);
    }
}
