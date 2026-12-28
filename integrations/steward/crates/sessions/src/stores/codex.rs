//! Codex: threads in `~/.codex/state_<n>.sqlite` (table `threads`), their
//! items in `~/.codex/thread_history_<n>.sqlite` (`thread_items`,
//! `thread_turns`), and their rollouts, JSON-lines transcripts in
//! `~/.codex/sessions/<yyyy>/<mm>/<dd>/rollout-*.jsonl` and, compressed,
//! `~/.codex/archived_sessions`.
//!
//! A thread may be in any of the three, so they are joined by id. In a
//! rollout, `session_meta` gives the folder, `response_item` lines of type
//! `message` are the messages, `event_msg` lines of type `user_message` are
//! what the person typed, and `event_msg` lines of type `token_count` say what
//! the latest turn sent: `info.last_token_usage.input_tokens` (cached input is
//! part of it).

use crate::cache::{Cache, Summary};
use crate::db;
use crate::model::{ContextSize, Conversation, Listing, Removal, Tool};
use crate::turn::{self, Turn};
use crate::util;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The most threads read from a database.
const MAX_ROWS: i64 = 50_000;

/// A row of `threads`.
#[derive(Debug, Clone, Default)]
struct Row {
    rollout: String,
    created: Option<i64>,
    updated: Option<i64>,
    cwd: String,
    title: String,
    source: String,
}

/// What `thread_items` holds for one thread.
#[derive(Debug, Clone, Default)]
struct History {
    messages: u64,
    chars: u64,
    bytes: u64,
    first: Option<i64>,
    last: Option<i64>,
    prompts: util::Prompts,
}

#[derive(Debug, Default)]
struct Thread {
    row: Option<Row>,
    history: Option<History>,
    rollout: Option<PathBuf>,
    summary: Option<Summary>,
}

/// The newest `<prefix>_<n>.sqlite` in `dir`.
#[must_use]
pub fn newest_db(dir: &Path, prefix: &str) -> Option<PathBuf> {
    util::files_with(dir, "sqlite", util::MAX_FILES)
        .into_iter()
        .filter_map(|path| {
            let stem = util::stem_of(&path);
            let number = stem
                .strip_prefix(prefix)?
                .strip_prefix('_')?
                .parse::<u32>()
                .ok()?;
            Some((number, path))
        })
        .max()
        .map(|(_, path)| path)
}

/// Lists Codex's threads under `root` (`~/.codex`).
pub fn read(root: &Path, cache: &mut Cache, out: &mut Listing) {
    if !root.is_dir() {
        return;
    }
    let mut threads: BTreeMap<String, Thread> = BTreeMap::new();
    let state = newest_db(root, "state");
    if let Some(path) = &state {
        read_rows(path, &mut threads, out);
    }
    if let Some(path) = newest_db(root, "thread_history") {
        read_history(&path, &mut threads, out);
    }
    read_rollouts(root, cache, &mut threads);
    for (id, thread) in threads {
        out.conversations
            .push(conversation(id, thread, state.as_deref()));
    }
}

fn read_rows(path: &Path, threads: &mut BTreeMap<String, Thread>, out: &mut Listing) {
    let result = db::open(path).and_then(|db| {
        let mut statement = db
            .conn
            .prepare(
                "SELECT id, rollout_path, created_at, updated_at, cwd, \
                 COALESCE(NULLIF(name, ''), NULLIF(title, ''), first_user_message, ''), source \
                 FROM threads LIMIT ?1",
            )
            .map_err(|error| db.error(error))?;
        let rows = statement
            .query_map([MAX_ROWS], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    Row {
                        rollout: row.get(1)?,
                        created: row.get::<_, Option<i64>>(2)?.and_then(util::plausible),
                        updated: row.get::<_, Option<i64>>(3)?.and_then(util::plausible),
                        cwd: row.get(4)?,
                        title: row.get(5)?,
                        source: row.get(6)?,
                    },
                ))
            })
            .map_err(|error| db.error(error))?;
        for (id, row) in rows.flatten() {
            threads.entry(id).or_default().row = Some(row);
        }
        Ok(())
    });
    if let Err(error) = result {
        out.notes.push(format!("Codex threads not read: {error}"));
    }
}

fn read_history(path: &Path, threads: &mut BTreeMap<String, Thread>, out: &mut Listing) {
    let result = db::open(path).and_then(|db| {
        history_counts(&db, threads)?;
        history_prompts(&db, threads)
    });
    if let Err(error) = result {
        out.notes
            .push(format!("Codex thread history not read: {error}"));
    }
}

fn history_counts(db: &db::Db, threads: &mut BTreeMap<String, Thread>) -> Result<(), db::DbError> {
    let mut statement = db
        .conn
        .prepare(
            "SELECT thread_id, \
             count(*) FILTER (WHERE item_type IN ('userMessage', 'agentMessage')), \
             COALESCE(sum(length(item_json)) FILTER (WHERE item_type IN ('userMessage', 'agentMessage')), 0), \
             COALESCE(sum(length(item_json)), 0), min(created_at_ms), max(created_at_ms) \
             FROM thread_items GROUP BY thread_id LIMIT ?1",
        )
        .map_err(|error| db.error(error))?;
    let rows = statement
        .query_map([MAX_ROWS], |row| {
            Ok((
                row.get::<_, String>(0)?,
                History {
                    messages: row.get::<_, i64>(1)?.try_into().unwrap_or(0),
                    chars: row.get::<_, i64>(2)?.try_into().unwrap_or(0),
                    bytes: row.get::<_, i64>(3)?.try_into().unwrap_or(0),
                    first: row.get::<_, Option<i64>>(4)?.and_then(util::plausible),
                    last: row.get::<_, Option<i64>>(5)?.and_then(util::plausible),
                    prompts: util::Prompts::default(),
                },
            ))
        })
        .map_err(|error| db.error(error))?;
    for (id, history) in rows.flatten() {
        threads.entry(id).or_default().history = Some(history);
    }
    Ok(())
}

fn history_prompts(db: &db::Db, threads: &mut BTreeMap<String, Thread>) -> Result<(), db::DbError> {
    let mut statement = db
        .conn
        .prepare(
            "SELECT thread_id, item_json FROM thread_items WHERE item_type = 'userMessage' \
             ORDER BY thread_id, rollout_ordinal LIMIT ?1",
        )
        .map_err(|error| db.error(error))?;
    let rows = statement
        .query_map([MAX_ROWS], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|error| db.error(error))?;
    for (id, json) in rows.flatten() {
        let Some(history) = threads
            .get_mut(&id)
            .and_then(|thread| thread.history.as_mut())
        else {
            continue;
        };
        if let Some(text) = item_text(&json) {
            history.prompts.push(&text);
        }
    }
    Ok(())
}

/// The text of a `thread_items` item: `text`, or the `text` of its
/// `content` parts.
fn item_text(json: &str) -> Option<String> {
    let value: Value = serde_json::from_str(json).ok()?;
    if let Some(text) = value.get("text").and_then(Value::as_str) {
        return Some(text.to_owned());
    }
    let mut out = String::new();
    for part in value.get("content")?.as_array()?.iter().take(64) {
        if let Some(text) = part.get("text").and_then(Value::as_str) {
            out.push_str(text);
            out.push('\n');
        }
    }
    Some(out)
}

fn read_rollouts(root: &Path, cache: &mut Cache, threads: &mut BTreeMap<String, Thread>) {
    let by_path: BTreeMap<PathBuf, String> = threads
        .iter()
        .filter_map(|(id, thread)| {
            let row = thread.row.as_ref()?;
            Some((PathBuf::from(&row.rollout), id.clone()))
        })
        .collect();
    let is_rollout = |name: &str| {
        name.starts_with("rollout-")
            && (util::ends_with(name, ".jsonl") || util::ends_with(name, ".jsonl.zst"))
    };
    let mut files = util::walk_files(&root.join("sessions"), 4, util::MAX_FILES, is_rollout);
    files.extend(util::walk_files(
        &root.join("archived_sessions"),
        1,
        util::MAX_FILES,
        is_rollout,
    ));
    for file in files {
        let id = by_path
            .get(&file)
            .cloned()
            .unwrap_or_else(|| id_from_name(&file));
        let thread = threads.entry(id).or_default();
        if util::ends_with(&util::name_of(&file), ".jsonl") {
            thread.summary = Some(cache.summary(&file, summarize));
        }
        thread.rollout = Some(file);
    }
}

/// The thread id at the end of a rollout's name: its last 36 characters
/// before `.jsonl`.
fn id_from_name(path: &Path) -> String {
    let name = util::name_of(path);
    let stem = name.trim_end_matches(".zst").trim_end_matches(".jsonl");
    let start = stem.len().saturating_sub(36);
    stem.get(start..).unwrap_or(stem).to_owned()
}

fn summarize(path: &Path) -> Summary {
    let mut summary = Summary::default();
    let mut prompts = util::Prompts::default();
    let stats = util::each_line(path, |line| take_line(&mut summary, &mut prompts, line));
    summary.partial = stats.map_or(true, |stats| stats.partial);
    summary.first_prompt = prompts.first;
    summary.prompts = prompts.sample;
    summary
}

fn take_line(summary: &mut Summary, prompts: &mut util::Prompts, line: &str) {
    let Ok(value) = serde_json::from_str::<Value>(line) else {
        return;
    };
    let time = value
        .get("timestamp")
        .and_then(Value::as_str)
        .and_then(util::parse_time);
    summary.created = util::earliest(summary.created, time);
    summary.last = util::latest(summary.last, time);
    let Some(payload) = value.get("payload") else {
        return;
    };
    let kind = payload.get("type").and_then(Value::as_str);
    match (value.get("type").and_then(Value::as_str), kind) {
        (Some("session_meta"), _) => {
            summary.cwd = payload
                .get("cwd")
                .and_then(Value::as_str)
                .map(str::to_owned);
            summary.parent = parent_of(payload.get("source"));
        }
        (Some("response_item"), Some("message")) => {
            if let Some(turn) = turn::extract(payload) {
                summary.messages = summary.messages.saturating_add(1);
                summary.chars = summary.chars.saturating_add(turn.text.len() as u64);
            }
        }
        (Some("event_msg"), Some("user_message")) => {
            if let Some(text) = payload.get("message").and_then(Value::as_str) {
                prompts.push(text);
            }
        }
        (Some("event_msg"), Some("token_count")) => {
            let tokens = payload
                .pointer("/info/last_token_usage/input_tokens")
                .and_then(Value::as_u64);
            if tokens.is_some() {
                summary.context = tokens;
            }
        }
        _ => {}
    }
}

/// The parent thread named by a subagent's `source`.
fn parent_of(source: Option<&Value>) -> Option<String> {
    let source = match source? {
        Value::String(text) => serde_json::from_str::<Value>(text).ok()?,
        other => other.clone(),
    };
    source
        .pointer("/subagent/thread_spawn/parent_thread_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn conversation(id: String, thread: Thread, state: Option<&Path>) -> Conversation {
    let in_db = thread.row.is_some() || thread.history.is_some();
    let row = thread.row.unwrap_or_default();
    let history = thread.history.unwrap_or_default();
    let summary = thread.summary.unwrap_or_default();
    let files: Vec<PathBuf> = thread.rollout.into_iter().collect();
    let chars = summary.chars.max(history.chars);
    let context = summary.context.map_or(
        ContextSize {
            tokens: util::estimate_tokens(chars),
            estimated: true,
        },
        |tokens| ContextSize {
            tokens,
            estimated: false,
        },
    );
    let mut prompts = history.prompts;
    if prompts.sample.len() < summary.prompts.len() {
        prompts.sample.clone_from(&summary.prompts);
    }
    if prompts.first.is_none() {
        prompts.first.clone_from(&summary.first_prompt);
    }
    let last = [
        row.updated,
        summary.last,
        history.last,
        files.first().and_then(|file| util::modified(file)),
    ]
    .into_iter()
    .fold(None, util::latest);
    Conversation {
        tool: Tool::Codex,
        title: util::title(Some(&row.title), &prompts),
        project: Some(row.cwd).filter(|cwd| !cwd.is_empty()).or(summary.cwd),
        created: row.created.or(summary.created).or(history.first),
        last_activity: last,
        messages: summary.messages.max(history.messages),
        partial: summary.partial,
        bytes: util::bytes_of(&files).saturating_add(history.bytes),
        context,
        parent: parent_of(Some(&Value::String(row.source))).or(summary.parent),
        files,
        database: if in_db {
            state.map(Path::to_path_buf)
        } else {
            None
        },
        removal: if in_db {
            Removal::Forget
        } else {
            Removal::Trash
        },
        prompts: prompts.sample,
        id,
    }
}

/// The messages of a thread, for a merge: from its rollout when there is one
/// to read, otherwise from the thread history.
#[must_use]
pub fn transcript(conversation: &Conversation, root: &Path) -> Vec<Turn> {
    let mut turns = Vec::new();
    if let Some(file) = conversation
        .files
        .first()
        .filter(|file| util::ends_with(&util::name_of(file), ".jsonl"))
    {
        let _read = util::each_line(file, |line| {
            let Ok(value) = serde_json::from_str::<Value>(line) else {
                return;
            };
            if value.get("type").and_then(Value::as_str) != Some("response_item") {
                return;
            }
            if let Some(turn) = value.get("payload").and_then(rollout_turn) {
                crate::merge::push_turn(&mut turns, turn);
            }
        });
        return turns;
    }
    if let Some(path) = newest_db(root, "thread_history") {
        history_transcript(&path, &conversation.id, &mut turns);
    }
    turns
}

fn rollout_turn(payload: &Value) -> Option<Turn> {
    match payload.get("type").and_then(Value::as_str)? {
        "message" => turn::extract(payload),
        "function_call" | "custom_tool_call" | "local_shell_call" => Some(Turn {
            role: turn::Role::Assistant,
            text: String::new(),
            tools: vec![turn::tool_name(payload)],
        }),
        _ => None,
    }
}

fn history_transcript(path: &Path, id: &str, turns: &mut Vec<Turn>) {
    let Ok(db) = db::open(path) else {
        return;
    };
    let Ok(mut statement) = db.conn.prepare(
        "SELECT item_type, item_json FROM thread_items WHERE thread_id = ?1 \
         ORDER BY rollout_ordinal LIMIT ?2",
    ) else {
        return;
    };
    let Ok(rows) = statement.query_map(rusqlite::params![id, MAX_ROWS], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    }) else {
        return;
    };
    for (kind, json) in rows.flatten() {
        let turn = match kind.as_str() {
            "userMessage" | "agentMessage" => Turn {
                role: if kind == "userMessage" {
                    turn::Role::User
                } else {
                    turn::Role::Assistant
                },
                text: item_text(&json).unwrap_or_default(),
                tools: Vec::new(),
            },
            "reasoning" | "contextCompaction" => continue,
            other => Turn {
                role: turn::Role::Assistant,
                text: String::new(),
                tools: vec![other.to_owned()],
            },
        };
        crate::merge::push_turn(turns, turn);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_codex(root: &Path) {
        let day = root.join("sessions/2026/10/01");
        std::fs::create_dir_all(&day).unwrap();
        let lines = [
            r#"{"timestamp":"2026-10-01T10:00:00Z","type":"session_meta","payload":{"id":"t1","cwd":"/home/me/app"}}"#,
            r#"{"timestamp":"2026-10-01T10:00:01Z","type":"event_msg","payload":{"type":"user_message","message":"Fix the login page"}}"#,
            r#"{"timestamp":"2026-10-01T10:00:01Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Fix the login page"}]}}"#,
            r#"{"timestamp":"2026-10-01T10:00:09Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Fixed."}]}}"#,
            r#"{"timestamp":"2026-10-01T10:00:09Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":4242}}}}"#,
        ];
        let name = "rollout-2026-10-01T10-00-00-0199aaaa-bbbb-7ccc-8ddd-eeeeeeeeeeee.jsonl";
        std::fs::write(day.join(name), lines.join("\n")).unwrap();
        let conn = rusqlite::Connection::open(root.join("state_5.sqlite")).unwrap();
        conn.execute_batch(
            "CREATE TABLE threads (id TEXT PRIMARY KEY, rollout_path TEXT, created_at INTEGER, \
             updated_at INTEGER, cwd TEXT, title TEXT, name TEXT, first_user_message TEXT, source TEXT);",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO threads VALUES ('only-db', '/gone.jsonl', 1790000000, 1790000100, '/home/me/app', '', NULL, 'Old prompt', 'cli')",
            [],
        )
        .unwrap();
    }

    #[test]
    fn rollouts_and_rows_are_joined_by_id() {
        let dir = tempfile::tempdir().unwrap();
        fake_codex(dir.path());
        let mut out = Listing::default();
        read(dir.path(), &mut Cache::default(), &mut out);
        assert!(
            out.notes.iter().any(|note| note.contains("thread history")) || out.notes.is_empty()
        );
        assert_eq!(out.conversations.len(), 2);
        let rollout = out
            .conversations
            .iter()
            .find(|c| c.id == "0199aaaa-bbbb-7ccc-8ddd-eeeeeeeeeeee")
            .unwrap();
        assert_eq!(rollout.title, "Fix the login page");
        assert_eq!(rollout.messages, 2);
        assert_eq!(rollout.context.tokens, 4242);
        assert!(!rollout.context.estimated);
        assert_eq!(rollout.removal, Removal::Trash);
        assert_eq!(transcript(rollout, dir.path()).len(), 2);
        let row = out
            .conversations
            .iter()
            .find(|c| c.id == "only-db")
            .unwrap();
        assert_eq!(row.title, "Old prompt");
        assert_eq!(row.removal, Removal::Forget);
        assert_eq!(row.files, [] as [std::path::PathBuf; 0]);
    }
}
