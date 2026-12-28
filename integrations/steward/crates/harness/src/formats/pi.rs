//! Pi: `~/.pi/agent/sessions/<folder>/<id>.jsonl`. None is on this machine
//! as this is written, so this reads the documented shape: lines of
//! `{type: "message", timestamp, message: {role, content}}`. An assistant's
//! content has `toolCall` parts (`id`, `name`, `arguments`); a message of
//! role `toolResult` has `toolCallId` and `content`; a `user` message is
//! what the person typed. MCP tools reached through an adapter's `mcp` tool
//! name the server and tool in its arguments.

use crate::formats::claude::content_len;
use crate::sink::{Call, Sink};
use serde_json::Value;

/// Reads one line of a Pi session into `sink`.
pub fn line(sink: &mut Sink, text: &str, fallback: i64) {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return;
    };
    let Some(message) = value.get("message") else {
        return;
    };
    let at = value
        .get("timestamp")
        .and_then(Value::as_str)
        .and_then(sessions::util::parse_time)
        .unwrap_or(fallback);
    match message.get("role").and_then(Value::as_str) {
        Some("assistant") => calls(sink, message, at),
        Some("toolResult") => {
            let id = message
                .get("toolCallId")
                .and_then(Value::as_str)
                .unwrap_or("");
            sink.result(id, content_len(message.get("content")));
        }
        Some("user") => match message.get("content") {
            Some(Value::String(text)) => sink.prompt(text, at),
            Some(Value::Array(parts)) => {
                for text in parts
                    .iter()
                    .take(64)
                    .filter_map(|p| p.get("text")?.as_str())
                {
                    sink.prompt(text, at);
                }
            }
            _ => {}
        },
        _ => {}
    }
}

fn calls(sink: &mut Sink, message: &Value, at: i64) {
    let parts = message.get("content").and_then(Value::as_array);
    for part in parts.into_iter().flatten().take(512) {
        if part.get("type").and_then(Value::as_str) != Some("toolCall") {
            continue;
        }
        let name = part.get("name").and_then(Value::as_str).unwrap_or("");
        let arguments = part.get("arguments").cloned().unwrap_or(Value::Null);
        let server = arguments.get("server").and_then(Value::as_str);
        let tool = arguments.get("tool").and_then(Value::as_str);
        let routed = match (name, server, tool) {
            ("mcp", Some(server), Some(tool)) => Some(format!("mcp__{server}__{tool}")),
            ("mcp", None, Some(tool)) => Some(tool.to_owned()),
            _ => None,
        };
        let text = arguments.to_string();
        sink.call(Call {
            name: routed.as_deref().unwrap_or(name),
            input: &text,
            id: part.get("id").and_then(Value::as_str),
            at,
            script: false,
        });
    }
}
