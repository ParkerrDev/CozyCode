//! Cursor's command line: `~/.cursor/projects/<folder>/agent-transcripts/
//! <id>/<id>.jsonl`, lines of `{role, message: {content: [...]}}`.
//!
//! An assistant's `tool_use` parts have `name` and `input`. MCP tools are
//! called through `CallDynamicTool`, whose input names the server as
//! `namespace` and the tool as `toolName` (the `cursor` namespace is the
//! harness's own). Results and times are not written, so every call is
//! dated by the file's last change and has no result length.

use crate::sink::{Call, Sink};
use serde_json::Value;

/// Reads one line of a Cursor transcript into `sink`.
pub fn line(sink: &mut Sink, text: &str, at: i64) {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return;
    };
    let role = value.get("role").and_then(Value::as_str);
    let parts = value
        .get("message")
        .and_then(|message| message.get("content"))
        .and_then(Value::as_array);
    for part in parts.into_iter().flatten().take(512) {
        match (role, part.get("type").and_then(Value::as_str)) {
            (Some("assistant"), Some("tool_use")) => call(sink, part, at),
            (Some("user"), Some("text")) => {
                if let Some(text) = part.get("text").and_then(Value::as_str) {
                    sink.prompt(text, at);
                }
            }
            _ => {}
        }
    }
}

fn call(sink: &mut Sink, part: &Value, at: i64) {
    let name = part.get("name").and_then(Value::as_str).unwrap_or("");
    let input = part.get("input").cloned().unwrap_or(Value::Null);
    let routed = if name == "CallDynamicTool" {
        let space = input.get("namespace").and_then(Value::as_str).unwrap_or("");
        let tool = input.get("toolName").and_then(Value::as_str).unwrap_or("");
        match space {
            "" | "cursor" => Some(tool.to_owned()),
            _ => Some(format!("mcp__{space}__{tool}")),
        }
    } else {
        None
    };
    let text = input.get("arguments").unwrap_or(&input).to_string();
    sink.call(Call {
        name: routed.as_deref().unwrap_or(name),
        input: &text,
        id: None,
        at,
        script: false,
    });
}
