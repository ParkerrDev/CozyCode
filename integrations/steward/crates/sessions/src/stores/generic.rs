//! The stores that are a folder of transcripts, one file a conversation, in
//! one of the common JSON shapes: Copilot CLI, Qwen Code, Gemini CLI, Kimi
//! and Pi. None of them is on this machine as this is written, so each is
//! read by its documented location and the shapes [`crate::turn`] knows; a
//! file in which no message is found becomes a note, not a conversation.
//!
//! - Copilot CLI: `~/.copilot/session-state/<id>.jsonl`, or
//!   `<id>/events.jsonl`, lines of `{type: "user.message", data: {content}}`.
//! - Qwen Code and Gemini CLI: `~/.qwen/tmp/<hash>/chats/*.json` and
//!   `~/.gemini/tmp/<hash>/chats/*.json`, one JSON object with `messages`.
//! - Kimi: `~/.kimi/sessions/**/*.jsonl`, lines of `{role, content}`.
//! - Pi: `~/.pi/agent/sessions/<folder>/*.jsonl`, lines of
//!   `{type: "message", message: {role, content}}`, the first a
//!   `{type: "session", cwd}`.

use crate::model::{ContextSize, Conversation, Listing, Removal, Tool};
use crate::turn::{self, Role, Turn};
use crate::util;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The largest single-object transcript read.
const MAX_JSON: u64 = 64 * 1024 * 1024;
/// The most messages read from one transcript.
const MAX_MESSAGES: usize = 100_000;

/// Lists the conversations of every store this module reads.
pub fn read(home: &Path, out: &mut Listing) {
    let copilot = home.join(".copilot/session-state");
    let found = util::walk_files(&copilot, 1, util::MAX_FILES, |name| {
        util::ends_with(name, ".jsonl")
    });
    store(Tool::Copilot, found, out);
    for (tool, root) in [(Tool::Qwen, ".qwen/tmp"), (Tool::GeminiCli, ".gemini/tmp")] {
        let found = util::walk_files(&home.join(root), 3, util::MAX_FILES, |name| {
            util::ends_with(name, ".json")
        })
        .into_iter()
        .filter(|path| {
            path.parent()
                .is_some_and(|parent| util::name_of(parent) == "chats")
        })
        .collect();
        store(tool, found, out);
    }
    let kimi = util::walk_files(&home.join(".kimi/sessions"), 3, util::MAX_FILES, |name| {
        util::ends_with(name, ".jsonl")
    });
    store(Tool::Kimi, kimi, out);
    let pi = util::walk_files(
        &home.join(".pi/agent/sessions"),
        2,
        util::MAX_FILES,
        |name| util::ends_with(name, ".jsonl"),
    );
    store(Tool::Pi, pi, out);
}

fn store(tool: Tool, files: Vec<PathBuf>, out: &mut Listing) {
    let mut unknown = 0_usize;
    for file in files {
        match conversation(tool, &file) {
            Some(conversation) => out.conversations.push(conversation),
            None => unknown = unknown.saturating_add(1),
        }
    }
    if unknown > 0 {
        out.notes.push(format!(
            "{}: {unknown} files in a format this crate does not read",
            tool.label()
        ));
    }
}

/// Everything a transcript file holds, in order.
fn values(file: &Path) -> (Vec<Value>, bool) {
    if util::ends_with(&util::name_of(file), ".json") {
        let value = util::read_capped(file, MAX_JSON)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .unwrap_or(Value::Null);
        let mut out = vec![value.clone()];
        if let Some(messages) = value.get("messages").and_then(Value::as_array) {
            out.extend(messages.iter().take(MAX_MESSAGES).cloned());
        }
        return (out, false);
    }
    let mut out = Vec::new();
    let stats = util::each_line(file, |line| {
        if let Ok(value) = serde_json::from_str::<Value>(line) {
            out.push(value);
        }
    });
    (out, stats.map_or(true, |stats| stats.partial))
}

/// A message in any of the shapes these stores write.
fn any_turn(value: &Value) -> Option<Turn> {
    if let Some(kind) = value.get("type").and_then(Value::as_str) {
        let role = match kind {
            "user.message" => Some(Role::User),
            "assistant.message" => Some(Role::Assistant),
            _ => None,
        };
        if let (Some(role), Some(data)) = (role, value.get("data")) {
            let mut turn = turn::extract(
                &serde_json::json!({"role": "user", "content": data.get("content")}),
            )?;
            turn.role = role;
            return Some(turn);
        }
    }
    turn::extract(value)
}

fn conversation(tool: Tool, file: &Path) -> Option<Conversation> {
    let (values, partial) = values(file);
    let mut prompts = util::Prompts::default();
    let (mut messages, mut chars) = (0_u64, 0_u64);
    let mut project = None;
    let mut times = (None, None);
    for value in &values {
        if project.is_none() {
            project = value.get("cwd").and_then(Value::as_str).map(str::to_owned);
        }
        for key in ["timestamp", "startTime", "lastUpdated", "created_at"] {
            let time = value
                .get(key)
                .and_then(Value::as_str)
                .and_then(util::parse_time);
            times = (util::earliest(times.0, time), util::latest(times.1, time));
        }
        let Some(turn) = any_turn(value) else {
            continue;
        };
        messages = messages.saturating_add(1);
        chars = chars.saturating_add(turn.text.len() as u64);
        if turn.role == Role::User {
            prompts.push(&turn.text);
        }
    }
    if messages == 0 {
        return None;
    }
    let item = if util::name_of(file) == "events.jsonl" {
        file.parent()
            .map_or_else(|| file.to_path_buf(), Path::to_path_buf)
    } else {
        file.to_path_buf()
    };
    let files = vec![item];
    Some(Conversation {
        tool,
        id: util::name_of(files.first()?),
        title: util::title(None, &prompts),
        project,
        created: times.0,
        last_activity: util::latest(times.1, util::modified(file)),
        messages,
        partial,
        bytes: util::bytes_of(&files),
        context: ContextSize {
            tokens: util::estimate_tokens(chars),
            estimated: true,
        },
        parent: None,
        files,
        database: None,
        removal: Removal::Trash,
        prompts: prompts.sample,
    })
}

/// The messages of a conversation in one of these stores, for a merge.
#[must_use]
pub fn transcript(conversation: &Conversation) -> Vec<Turn> {
    let mut turns = Vec::new();
    let Some(item) = conversation.files.first() else {
        return turns;
    };
    let file = if item.is_dir() {
        item.join("events.jsonl")
    } else {
        item.clone()
    };
    for value in values(&file).0 {
        if let Some(turn) = any_turn(&value) {
            crate::merge::push_turn(&mut turns, turn);
        }
    }
    turns
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copilot_pi_and_gemini_shapes_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let copilot = home.join(".copilot/session-state/s1");
        std::fs::create_dir_all(&copilot).unwrap();
        std::fs::write(
            copilot.join("events.jsonl"),
            "{\"type\":\"user.message\",\"data\":{\"content\":\"add a test\"}}\n{\"type\":\"assistant.message\",\"data\":{\"content\":\"added\"}}\n",
        )
        .unwrap();
        let pi = home.join(".pi/agent/sessions/--home-me--");
        std::fs::create_dir_all(&pi).unwrap();
        std::fs::write(
            pi.join("a.jsonl"),
            "{\"type\":\"session\",\"cwd\":\"/home/me\"}\n{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"hello pi\"}]}}\n",
        )
        .unwrap();
        let gemini = home.join(".gemini/tmp/abc/chats");
        std::fs::create_dir_all(&gemini).unwrap();
        std::fs::write(
            gemini.join("session-1.json"),
            r#"{"sessionId":"x","startTime":"2026-10-01T00:00:00Z","messages":[{"type":"user","content":"hi gemini"},{"type":"gemini","content":"hello"}]}"#,
        )
        .unwrap();
        std::fs::write(gemini.join("odd.json"), "[1,2]").unwrap();
        let mut out = Listing::default();
        read(home, &mut out);
        let titles: Vec<&str> = out.conversations.iter().map(|c| c.title.as_str()).collect();
        assert!(titles.contains(&"add a test"), "{titles:?}");
        assert!(titles.contains(&"hello pi"));
        assert!(titles.contains(&"hi gemini"));
        assert_eq!(out.notes.len(), 1);
        let copilot = out
            .conversations
            .iter()
            .find(|c| c.tool == Tool::Copilot)
            .unwrap();
        assert_eq!(transcript(copilot).len(), 2);
    }
}
