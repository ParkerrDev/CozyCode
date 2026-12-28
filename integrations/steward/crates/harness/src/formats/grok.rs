//! Grok's command line: `~/.grok/sessions/<folder>/<id>/chat_history.jsonl`.
//!
//! An `assistant` line has `tool_calls` (`id`, `name`, `arguments` as a JSON
//! string). MCP tools are reached through `use_tool`, whose arguments name
//! the tool as `<server>__<tool>` in `tool_name`. A `tool_result` line has
//! the `tool_call_id` and `content`. A `user` line's content parts with a
//! `synthetic_reason` are the harness's own. Lines carry no time, so every
//! event is dated by the file's last change.

use crate::formats::claude::content_len;
use crate::sink::{Call, Sink};
use serde_json::Value;

/// Reads one line of a Grok transcript into `sink`.
pub fn line(sink: &mut Sink, text: &str, at: i64) {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return;
    };
    match value.get("type").and_then(Value::as_str) {
        Some("assistant") => calls(sink, &value, at),
        Some("tool_result") => {
            let id = value
                .get("tool_call_id")
                .and_then(Value::as_str)
                .unwrap_or("");
            sink.result(id, content_len(value.get("content")));
        }
        Some("user") => user(sink, &value, at),
        _ => {}
    }
}

fn calls(sink: &mut Sink, value: &Value, at: i64) {
    let list = value.get("tool_calls").and_then(Value::as_array);
    for call in list.into_iter().flatten().take(256) {
        let name = call.get("name").and_then(Value::as_str).unwrap_or("");
        let arguments = call.get("arguments").and_then(Value::as_str).unwrap_or("");
        let parsed: Value = serde_json::from_str(arguments).unwrap_or(Value::Null);
        let routed = (name == "use_tool")
            .then(|| parsed.get("tool_name").and_then(Value::as_str))
            .flatten()
            .map(|tool| format!("mcp__{tool}"));
        let input = parsed.get("tool_input").map(Value::to_string);
        sink.call(Call {
            name: routed.as_deref().unwrap_or(name),
            input: input.as_deref().unwrap_or(arguments),
            id: call.get("id").and_then(Value::as_str),
            at,
            script: false,
        });
    }
}

fn user(sink: &mut Sink, value: &Value, at: i64) {
    match value.get("content") {
        Some(Value::String(text)) => sink.prompt(text, at),
        Some(Value::Array(parts)) => {
            for part in parts.iter().take(64) {
                if part.get("synthetic_reason").is_some() {
                    continue;
                }
                if let Some(text) = part.get("text").and_then(Value::as_str) {
                    sink.prompt(text, at);
                }
            }
        }
        _ => {}
    }
}
