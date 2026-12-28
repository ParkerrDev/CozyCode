//! `OpenCode`: sessions in `~/.local/share/opencode/opencode.db`.
//!
//! `session` has the title, folder (`directory`), times in milliseconds and
//! the parent of a subagent's session (`parent_id`). `message.data` is JSON
//! with the `role` and, for the assistant, `tokens` (`input`, and the cache's
//! `read` and `write`); `part.data` holds the text (`type` `text`) and tool
//! calls (`type` `tool`, with `tool`).

use crate::db;
use crate::model::{ContextSize, Conversation, Listing, Removal, Tool};
use crate::turn::{Role, Turn};
use crate::util;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const MAX_ROWS: i64 = 400_000;

#[derive(Debug, Default)]
struct Stats {
    messages: u64,
    bytes: u64,
    chars: u64,
    context: Option<u64>,
    prompts: util::Prompts,
}

/// The database under `data_home` (`~/.local/share`).
#[must_use]
pub fn database(data_home: &Path) -> PathBuf {
    data_home.join("opencode/opencode.db")
}

/// Lists `OpenCode`'s sessions.
pub fn read(data_home: &Path, out: &mut Listing) {
    let path = database(data_home);
    if !path.is_file() {
        return;
    }
    if let Err(error) = read_db(&path, out) {
        out.notes
            .push(format!("OpenCode sessions not read: {error}"));
    }
}

fn read_db(path: &Path, out: &mut Listing) -> Result<(), db::DbError> {
    let db = db::open(path)?;
    let mut stats = message_stats(&db)?;
    part_stats(&db, &mut stats)?;
    let mut statement = db
        .conn
        .prepare(
            "SELECT id, title, directory, time_created, time_updated, parent_id \
             FROM session ORDER BY id LIMIT ?1",
        )
        .map_err(|error| db.error(error))?;
    let rows = statement
        .query_map([MAX_ROWS], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, Option<String>>(5)?,
            ))
        })
        .map_err(|error| db.error(error))?;
    for (id, title, directory, created, updated, parent) in rows.flatten() {
        let stat = stats.remove(&id).unwrap_or_default();
        out.conversations.push(Conversation {
            tool: Tool::OpenCode,
            title: util::title(Some(&title), &stat.prompts),
            id,
            project: Some(directory),
            created: util::plausible(created),
            last_activity: util::plausible(updated),
            messages: stat.messages,
            partial: false,
            bytes: stat.bytes,
            context: context_of(&stat),
            parent,
            files: Vec::new(),
            database: Some(path.to_path_buf()),
            removal: Removal::Forget,
            prompts: stat.prompts.sample,
        });
    }
    Ok(())
}

fn context_of(stat: &Stats) -> ContextSize {
    stat.context.map_or(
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

fn message_stats(db: &db::Db) -> Result<BTreeMap<String, Stats>, db::DbError> {
    let mut stats: BTreeMap<String, Stats> = BTreeMap::new();
    let mut statement = db
        .conn
        .prepare(
            "SELECT session_id, length(data), json_extract(data, '$.role'), \
             json_extract(data, '$.tokens.input') + COALESCE(json_extract(data, '$.tokens.cache.read'), 0) \
               + COALESCE(json_extract(data, '$.tokens.cache.write'), 0) \
             FROM message ORDER BY session_id, time_created LIMIT ?1",
        )
        .map_err(|error| db.error(error))?;
    let rows = statement
        .query_map([MAX_ROWS], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<i64>>(3)?,
            ))
        })
        .map_err(|error| db.error(error))?;
    for (id, bytes, role, tokens) in rows.flatten() {
        let stat = stats.entry(id).or_default();
        stat.messages = stat.messages.saturating_add(1);
        stat.bytes = stat.bytes.saturating_add(bytes.try_into().unwrap_or(0));
        let tokens = tokens
            .and_then(|tokens| u64::try_from(tokens).ok())
            .filter(|&tokens| tokens > 0);
        if role.as_deref() == Some("assistant") && tokens.is_some() {
            stat.context = tokens;
        }
    }
    Ok(stats)
}

fn part_stats(db: &db::Db, stats: &mut BTreeMap<String, Stats>) -> Result<(), db::DbError> {
    let mut statement = db
        .conn
        .prepare(
            "SELECT p.session_id, length(p.data), json_extract(p.data, '$.text'), \
             json_extract(m.data, '$.role') \
             FROM part p LEFT JOIN message m ON m.id = p.message_id \
             ORDER BY p.session_id, p.time_created LIMIT ?1",
        )
        .map_err(|error| db.error(error))?;
    let rows = statement
        .query_map([MAX_ROWS], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })
        .map_err(|error| db.error(error))?;
    for (id, bytes, text, role) in rows.flatten() {
        let stat = stats.entry(id).or_default();
        stat.bytes = stat.bytes.saturating_add(bytes.try_into().unwrap_or(0));
        let text = text.unwrap_or_default();
        stat.chars = stat.chars.saturating_add(text.len() as u64);
        if role.as_deref() == Some("user") {
            stat.prompts.push(&text);
        }
    }
    Ok(())
}

/// The messages of a session, for a merge.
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
        "SELECT json_extract(m.data, '$.role'), json_extract(p.data, '$.type'), \
         json_extract(p.data, '$.text'), json_extract(p.data, '$.tool') \
         FROM part p JOIN message m ON m.id = p.message_id WHERE p.session_id = ?1 \
         ORDER BY m.time_created, p.id LIMIT ?2",
    ) else {
        return turns;
    };
    let Ok(rows) = statement.query_map(rusqlite::params![conversation.id, MAX_ROWS], |row| {
        Ok((
            row.get::<_, Option<String>>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, Option<String>>(3)?,
        ))
    }) else {
        return turns;
    };
    for (role, kind, text, tool) in rows.flatten() {
        let role = if role.as_deref() == Some("user") {
            Role::User
        } else {
            Role::Assistant
        };
        let tools = if kind.as_deref() == Some("tool") {
            vec![tool.unwrap_or_default()]
        } else {
            Vec::new()
        };
        crate::merge::push_turn(
            &mut turns,
            Turn {
                role,
                text: text.unwrap_or_default(),
                tools,
            },
        );
    }
    turns
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A small `OpenCode` database: one session with two messages.
    pub fn fake(data_home: &Path) -> PathBuf {
        let path = database(data_home);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE session (id TEXT PRIMARY KEY, title TEXT, directory TEXT, time_created INTEGER, time_updated INTEGER, parent_id TEXT);
             CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER, data TEXT);
             CREATE TABLE part (id TEXT PRIMARY KEY, message_id TEXT, session_id TEXT, time_created INTEGER, data TEXT);
             CREATE TABLE todo (session_id TEXT, content TEXT);
             INSERT INTO session VALUES ('s1', 'Agenda', '/home/me/agenda', 1790000000000, 1790000500000, NULL);
             INSERT INTO session VALUES ('s2', 'Other', '/home/me/other', 1790000000000, 1790000500000, NULL);
             INSERT INTO message VALUES ('m1', 's1', 1, '{\"role\":\"user\"}');
             INSERT INTO message VALUES ('m2', 's1', 2, '{\"role\":\"assistant\",\"tokens\":{\"input\":100,\"cache\":{\"read\":50,\"write\":0}}}');
             INSERT INTO part VALUES ('p1', 'm1', 's1', 1, '{\"type\":\"text\",\"text\":\"plan my week\"}');
             INSERT INTO part VALUES ('p2', 'm2', 's1', 2, '{\"type\":\"tool\",\"tool\":\"bash\"}');
             INSERT INTO todo VALUES ('s1', 'x');",
        )
        .unwrap();
        path
    }

    #[test]
    fn sessions_are_read_with_their_last_usage() {
        let dir = tempfile::tempdir().unwrap();
        fake(dir.path());
        let mut out = Listing::default();
        read(dir.path(), &mut out);
        assert_eq!(out.conversations.len(), 2, "{:?}", out.notes);
        let session = out.conversations.iter().find(|c| c.id == "s1").unwrap();
        assert_eq!(session.messages, 2);
        assert_eq!(session.context.tokens, 150);
        assert_eq!(session.created, Some(1_790_000_000));
        assert_eq!(transcript(session).len(), 2);
    }
}
