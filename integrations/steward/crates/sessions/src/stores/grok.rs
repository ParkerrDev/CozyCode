//! Grok's command line: one folder per session in
//! `~/.grok/sessions/<folder, percent-encoded>/<id>/`.
//!
//! `summary.json` has the title (`session_summary`), `created_at`,
//! `last_active_at` and the folder (`info.cwd`). `chat_history.jsonl` is the
//! transcript: lines of `type` `user` (content parts; those with a
//! `synthetic_reason` are the tool's own), `assistant` (text, and
//! `tool_calls`), `tool_result`, `reasoning` and `system`. No usage is
//! recorded, so the context is an estimate.

use crate::model::{ContextSize, Conversation, Listing, Removal, Tool};
use crate::turn::{self, Turn};
use crate::util;
use serde_json::Value;
use std::path::Path;

/// Lists Grok's sessions under `root` (`~/.grok`).
pub fn read(root: &Path, out: &mut Listing) {
    for folder in util::folders(&root.join("sessions"), util::MAX_FILES) {
        let cwd = util::percent_decode(&util::name_of(&folder));
        for session in util::folders(&folder, util::MAX_FILES) {
            if session.join("chat_history.jsonl").is_file()
                || session.join("summary.json").is_file()
            {
                out.conversations.push(conversation(&session, &cwd));
            }
        }
    }
}

fn conversation(session: &Path, cwd: &str) -> Conversation {
    let summary: Value = util::read_capped(&session.join("summary.json"), 1024 * 1024)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null);
    let text = |pointer: &str| summary.pointer(pointer).and_then(Value::as_str);
    let mut prompts = util::Prompts::default();
    let (mut messages, mut chars) = (0_u64, 0_u64);
    let history = session.join("chat_history.jsonl");
    let stats = util::each_line(&history, |line| {
        let Some(turn) = grok_turn(line) else {
            return;
        };
        messages = messages.saturating_add(1);
        chars = chars.saturating_add(turn.text.len() as u64);
        if turn.role == turn::Role::User {
            prompts.push(&turn.text);
        }
    });
    let files = vec![session.to_path_buf()];
    let last = text("/last_active_at")
        .or_else(|| text("/updated_at"))
        .and_then(util::parse_time);
    Conversation {
        tool: Tool::Grok,
        id: util::name_of(session),
        title: util::title(text("/session_summary"), &prompts),
        project: text("/info/cwd")
            .map(str::to_owned)
            .or_else(|| Some(cwd.to_owned())),
        created: text("/created_at").and_then(util::parse_time),
        last_activity: last.or_else(|| util::modified(&history)),
        messages,
        partial: stats.is_ok_and(|stats| stats.partial),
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
    }
}

fn grok_turn(line: &str) -> Option<Turn> {
    let value: Value = serde_json::from_str(line).ok()?;
    if value.get("synthetic_reason").is_some() {
        return None;
    }
    turn::extract(&value)
}

/// The messages of a session, for a merge.
#[must_use]
pub fn transcript(conversation: &Conversation) -> Vec<Turn> {
    let mut turns = Vec::new();
    let Some(session) = conversation.files.first() else {
        return turns;
    };
    let _read = util::each_line(&session.join("chat_history.jsonl"), |line| {
        if let Some(turn) = grok_turn(line) {
            crate::merge::push_turn(&mut turns, turn);
        }
    });
    turns
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_folder_is_one_conversation() {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("sessions/%2Fhome%2Fme%2Fapp/01a1");
        std::fs::create_dir_all(&session).unwrap();
        std::fs::write(
            session.join("summary.json"),
            r#"{"info":{"cwd":"/home/me/app"},"session_summary":"Fix the menu","created_at":"2026-11-19T23:11:44Z","last_active_at":"2026-11-19T23:50:54Z"}"#,
        )
        .unwrap();
        std::fs::write(
            session.join("chat_history.jsonl"),
            "{\"type\":\"system\",\"content\":\"rules\"}\n\
             {\"type\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"context\"}],\"synthetic_reason\":\"x\"}\n\
             {\"type\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"fix the menu\"}]}\n\
             {\"type\":\"assistant\",\"content\":\"done\",\"tool_calls\":[{\"function\":{\"name\":\"edit\"}}]}\n",
        )
        .unwrap();
        let mut out = Listing::default();
        read(dir.path(), &mut out);
        let conversation = out.conversations.first().unwrap();
        assert_eq!(conversation.id, "01a1");
        assert_eq!(conversation.title, "Fix the menu");
        assert_eq!(conversation.messages, 2);
        assert_eq!(conversation.project.as_deref(), Some("/home/me/app"));
        assert_eq!(transcript(conversation).len(), 2);
    }
}
