//! `ChatGPT` has no Linux app; what can be on the machine is a data export:
//! `conversations.json` in `~/Downloads` or a folder one level down (an
//! unpacked export). It is a list of conversations, each with a `title`,
//! `create_time` and `update_time` in seconds, and a `mapping` of message
//! nodes (`message.author.role`, `message.content.parts`). The export is one
//! file for every conversation in it, so its conversations are report-only. A
//! still-zipped export is not read.

use crate::model::{ContextSize, Conversation, Listing, Removal, Tool};
use crate::turn::{Role, Turn};
use crate::util;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The largest export read.
const MAX_BYTES: u64 = 512 * 1024 * 1024;
/// The most conversations read from one export.
const MAX_CONVERSATIONS: usize = 100_000;
/// The most message nodes read from one conversation.
const MAX_NODES: usize = 100_000;

/// The exports in `downloads`.
#[must_use]
pub fn exports(downloads: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    let top = downloads.join("conversations.json");
    if top.is_file() {
        found.push(top);
    }
    for folder in util::folders(downloads, util::MAX_FILES) {
        let inside = folder.join("conversations.json");
        if inside.is_file() {
            found.push(inside);
        }
    }
    found
}

/// Lists the conversations in every export in `downloads`.
pub fn read(downloads: &Path, out: &mut Listing) {
    for export in exports(downloads) {
        let Some(list) = util::read_capped(&export, MAX_BYTES)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        else {
            out.notes
                .push(format!("ChatGPT export not read: {}", export.display()));
            continue;
        };
        for item in list
            .as_array()
            .into_iter()
            .flatten()
            .take(MAX_CONVERSATIONS)
        {
            out.conversations.push(conversation(&export, item));
        }
    }
}

fn conversation(export: &Path, item: &Value) -> Conversation {
    let turns = turns_of(item);
    let mut prompts = util::Prompts::default();
    let mut chars = 0_u64;
    for turn in &turns {
        chars = chars.saturating_add(turn.text.len() as u64);
        if turn.role == Role::User {
            prompts.push(&turn.text);
        }
    }
    let time = |key: &str| {
        item.get(key)
            .and_then(Value::as_f64)
            .and_then(|seconds| format!("{seconds:.0}").parse::<i64>().ok())
            .and_then(util::plausible)
    };
    Conversation {
        tool: Tool::ChatGpt,
        id: item
            .get("id")
            .or_else(|| item.get("conversation_id"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        title: util::title(item.get("title").and_then(Value::as_str), &prompts),
        project: None,
        created: time("create_time"),
        last_activity: time("update_time").or_else(|| time("create_time")),
        messages: turns.len() as u64,
        partial: false,
        bytes: chars,
        context: ContextSize {
            tokens: util::estimate_tokens(chars),
            estimated: true,
        },
        parent: None,
        files: Vec::new(),
        database: Some(export.to_path_buf()),
        removal: Removal::ReportOnly {
            why: "it is one conversation in a ChatGPT export file that holds them all".to_owned(),
        },
        prompts: prompts.sample,
    }
}

fn turns_of(item: &Value) -> Vec<Turn> {
    let mut nodes: Vec<(f64, Turn)> = Vec::new();
    let Some(mapping) = item.get("mapping").and_then(Value::as_object) else {
        return Vec::new();
    };
    for node in mapping.values().take(MAX_NODES) {
        let Some(message) = node.get("message") else {
            continue;
        };
        let role = match message.pointer("/author/role").and_then(Value::as_str) {
            Some("user") => Role::User,
            Some("assistant") => Role::Assistant,
            _ => continue,
        };
        let text: Vec<&str> = message
            .pointer("/content/parts")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let when = message
            .get("create_time")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let turn = Turn {
            role,
            text: text.join("\n"),
            tools: Vec::new(),
        };
        nodes.push((when, turn));
    }
    nodes.sort_by(|a, b| a.0.total_cmp(&b.0));
    nodes
        .into_iter()
        .map(|(_, turn)| turn)
        .filter(|turn| !turn.text.is_empty())
        .collect()
}

/// Finds the conversation in its export again, for a merge.
#[must_use]
pub fn transcript(conversation: &Conversation) -> Vec<Turn> {
    let Some(export) = &conversation.database else {
        return Vec::new();
    };
    let Some(list) = util::read_capped(export, MAX_BYTES)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
    else {
        return Vec::new();
    };
    list.as_array()
        .into_iter()
        .flatten()
        .take(MAX_CONVERSATIONS)
        .find(|item| {
            item.get("id")
                .or_else(|| item.get("conversation_id"))
                .and_then(Value::as_str)
                == Some(conversation.id.as_str())
        })
        .map(turns_of)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_export_is_listed_in_message_order() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("conversations.json"),
            r#"[{"id":"c1","title":"Trip plan","create_time":1790000000.5,"update_time":1790000100.0,
               "mapping":{"b":{"message":{"author":{"role":"assistant"},"create_time":2.0,"content":{"parts":["Sure"]}}},
                          "a":{"message":{"author":{"role":"user"},"create_time":1.0,"content":{"parts":["Plan a trip"]}}},
                          "r":{"message":null}}}]"#,
        )
        .unwrap();
        let mut out = Listing::default();
        read(dir.path(), &mut out);
        let conversation = out.conversations.first().unwrap();
        assert_eq!(conversation.title, "Trip plan");
        assert_eq!(conversation.messages, 2);
        assert_eq!(conversation.last_activity, Some(1_790_000_100));
        let turns = transcript(conversation);
        assert_eq!(turns.first().unwrap().text, "Plan a trip");
    }
}
