//! OpenCode: `~/.local/share/opencode/opencode.db`.
//!
//! Current versions keep a session's parts in `session_part`: a row of type
//! `tool` has JSON `data` with `name`, `id` and `state` (`input`, and the
//! result as `content` parts or an `output` string). MCP tools are named
//! `<server>_<tool>`. In Code Mode the tool is `execute` and `state.input.code`
//! calls `tools.<server>.<tool>(...)` or `tools["<server>"].<tool>(...)`;
//! T3 Code's server is keyed `t3-code-<thread id>`. The skill tool is
//! `skill`, with `input.id` (or `input.name`). What the person typed is a
//! `session_message` of type `user`, its `data.text`. Older versions kept the
//! same in `part` (`data.type` `tool`, `data.tool`, `data.callID`,
//! `data.state.output`) and `message`. Times are milliseconds.

use crate::sink::{self, Call, Sink};
use serde_json::Value;
use std::path::Path;

/// The most rows read from one table.
const MAX_ROWS: i64 = 2_000_000;

/// Reads OpenCode's database into `sink`.
///
/// # Errors
/// When the database cannot be opened or read.
pub fn read(path: &Path, sink: &mut Sink) -> Result<(), sessions::db::DbError> {
    let db = sessions::db::open(path)?;
    if db.has_table("session_part") {
        rows(
            &db,
            "SELECT time_created, data FROM session_part WHERE type = 'tool' LIMIT ?1",
            |at, data| tool(sink, at, data),
        )?;
    }
    if db.has_table("session_message") {
        rows(
            &db,
            "SELECT time_created, data FROM session_message WHERE type = 'user' LIMIT ?1",
            |at, data| prompt(sink, at, data),
        )?;
    }
    if db.has_table("part") {
        rows(
            &db,
            "SELECT p.time_created, p.data FROM part p LEFT JOIN message m ON m.id = p.message_id \
             WHERE json_extract(p.data, '$.type') = 'tool' \
             OR (json_extract(p.data, '$.type') = 'text' AND json_extract(m.data, '$.role') = 'user') \
             LIMIT ?1",
            |at, data| old_part(sink, at, data),
        )?;
    }
    Ok(())
}

fn rows(
    db: &sessions::db::Db,
    query: &str,
    mut each: impl FnMut(i64, &str),
) -> Result<(), sessions::db::DbError> {
    let mut statement = db.conn.prepare(query).map_err(|error| db.error(error))?;
    let mut found = statement
        .query([MAX_ROWS])
        .map_err(|error| db.error(error))?;
    while let Some(row) = found.next().map_err(|error| db.error(error))? {
        let at: i64 = row.get(0).map_err(|error| db.error(error))?;
        let data: String = row.get(1).map_err(|error| db.error(error))?;
        each(sessions::util::plausible(at).unwrap_or(0), &data);
    }
    Ok(())
}

fn result_len(state: Option<&Value>) -> u64 {
    let Some(state) = state else {
        return 0;
    };
    match (state.get("content"), state.get("output")) {
        (Some(content), _) => crate::formats::claude::content_len(Some(content)),
        (None, Some(Value::String(output))) => sink::len(output),
        (None, Some(other)) => sink::len(&other.to_string()),
        (None, None) => 0,
    }
}

fn record(sink: &mut Sink, at: i64, name: &str, id: &str, state: Option<&Value>) {
    let input = state
        .and_then(|s| s.get("input"))
        .cloned()
        .unwrap_or(Value::Null);
    if name == "skill" {
        let skill = input
            .get("id")
            .or_else(|| input.get("name"))
            .and_then(Value::as_str);
        sink.skill_tool(skill.unwrap_or(""), at);
    }
    let code = (name == "execute")
        .then(|| input.get("code").and_then(Value::as_str))
        .flatten();
    let text = input.to_string();
    sink.call(Call {
        name,
        input: code.unwrap_or(&text),
        id: Some(id),
        at,
        script: code.is_some(),
    });
    sink.result(id, result_len(state));
}

fn tool(sink: &mut Sink, at: i64, data: &str) {
    let Ok(value) = serde_json::from_str::<Value>(data) else {
        return;
    };
    let name = value.get("name").and_then(Value::as_str).unwrap_or("");
    let id = value.get("id").and_then(Value::as_str).unwrap_or("");
    record(sink, at, name, id, value.get("state"));
}

fn prompt(sink: &mut Sink, at: i64, data: &str) {
    let Ok(value) = serde_json::from_str::<Value>(data) else {
        return;
    };
    if let Some(text) = value.get("text").and_then(Value::as_str) {
        sink.prompt(text, at);
    }
}

fn old_part(sink: &mut Sink, at: i64, data: &str) {
    let Ok(value) = serde_json::from_str::<Value>(data) else {
        return;
    };
    if value.get("type").and_then(Value::as_str) == Some("text") {
        if let Some(text) = value.get("text").and_then(Value::as_str) {
            sink.prompt(text, at);
        }
        return;
    }
    let name = value.get("tool").and_then(Value::as_str).unwrap_or("");
    let id = value.get("callID").and_then(Value::as_str).unwrap_or("");
    record(sink, at, name, id, value.get("state"));
}
