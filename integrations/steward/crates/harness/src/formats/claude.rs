//! Claude Code: `~/.claude/projects/<project>/<session>.jsonl`, and its
//! subagents' transcripts in `<session>/subagents/`.
//!
//! An `assistant` line's `message.content` holds `tool_use` parts (`id`,
//! `name`, `input`); MCP tools are named `mcp__<server>__<tool>` and the
//! skill tool is `Skill` with `input.skill`. A `user` line's content is what
//! the person typed (a slash command as `<command-name>/name</command-name>`)
//! or `tool_result` parts whose `tool_use_id` names the call. Lines marked
//! `isMeta` are the harness's own. An `api-request-shape` line's
//! `shape.tools` is the tool definitions one request sent, and an
//! `attachment` of type `deferred_tools_delta` lists the tools it could
//! load on demand.

use crate::sink::{self, Call, Sink};
use serde::Deserialize;
use serde_json::Value;
use serde_json::value::RawValue;

/// The most parts read from one message.
const MAX_PARTS: usize = 512;

#[derive(Deserialize)]
struct Line<'a> {
    #[serde(rename = "type")]
    kind: Option<&'a str>,
    timestamp: Option<&'a str>,
    #[serde(rename = "isMeta", default)]
    meta: bool,
    #[serde(borrow)]
    message: Option<&'a RawValue>,
    #[serde(borrow)]
    attachment: Option<&'a RawValue>,
    #[serde(borrow)]
    shape: Option<&'a RawValue>,
}

/// Whether a line can hold anything counted, before it is parsed.
fn wanted(text: &str) -> bool {
    [
        "\"tool_use\"",
        "\"tool_result\"",
        "\"type\":\"user\"",
        "api-request-shape",
        "deferred_tools_delta",
    ]
    .iter()
    .any(|marker| text.contains(marker))
}

/// Reads one line of a Claude Code transcript into `sink`; `fallback` is the
/// time of a line that carries none.
pub fn line(sink: &mut Sink, text: &str, fallback: i64) {
    if !wanted(text) {
        return;
    }
    let Ok(line) = serde_json::from_str::<Line<'_>>(text) else {
        return;
    };
    let at = line
        .timestamp
        .and_then(sessions::util::parse_time)
        .unwrap_or(fallback);
    match line.kind {
        Some("assistant") => assistant(sink, line.message, at),
        Some("user") if !line.meta => user(sink, line.message, at),
        Some("api-request-shape") => shape(sink, line.shape),
        Some("attachment") => attachment(sink, line.attachment),
        _ => {}
    }
}

fn parts(message: Option<&RawValue>) -> Vec<Value> {
    let Some(raw) = message else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<Value>(raw.get()) else {
        return Vec::new();
    };
    match value.get("content") {
        Some(Value::Array(list)) => list.iter().take(MAX_PARTS).cloned().collect(),
        Some(Value::String(text)) => vec![serde_json::json!({"type": "text", "text": text})],
        _ => Vec::new(),
    }
}

fn assistant(sink: &mut Sink, message: Option<&RawValue>, at: i64) {
    for part in parts(message) {
        if part.get("type").and_then(Value::as_str) != Some("tool_use") {
            continue;
        }
        let name = part.get("name").and_then(Value::as_str).unwrap_or("");
        let input = part.get("input").cloned().unwrap_or(Value::Null);
        if name == "Skill"
            && let Some(skill) = input.get("skill").and_then(Value::as_str)
        {
            sink.skill_tool(skill, at);
        }
        let text = input.to_string();
        sink.call(Call {
            name,
            input: &text,
            id: part.get("id").and_then(Value::as_str),
            at,
            script: false,
        });
    }
}

/// The length of a tool result's content: its text, or the JSON of a part
/// that is not text.
#[must_use]
pub fn content_len(content: Option<&Value>) -> u64 {
    match content {
        Some(Value::String(text)) => sink::len(text),
        Some(Value::Array(list)) => list.iter().take(MAX_PARTS).fold(0_u64, |sum, part| {
            let one = part
                .get("text")
                .and_then(Value::as_str)
                .map_or_else(|| sink::len(&part.to_string()), sink::len);
            sum.saturating_add(one)
        }),
        Some(other) => sink::len(&other.to_string()),
        None => 0,
    }
}

fn user(sink: &mut Sink, message: Option<&RawValue>, at: i64) {
    for part in parts(message) {
        match part.get("type").and_then(Value::as_str) {
            Some("tool_result") => {
                let id = part
                    .get("tool_use_id")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                sink.result(id, content_len(part.get("content")));
            }
            Some("text") => {
                if let Some(text) = part.get("text").and_then(Value::as_str) {
                    sink.prompt(text, at);
                }
            }
            _ => {}
        }
    }
}

fn shape(sink: &mut Sink, shape: Option<&RawValue>) {
    let Some(value) = shape.and_then(|raw| serde_json::from_str::<Value>(raw.get()).ok()) else {
        return;
    };
    let tools = value.get("tools").and_then(Value::as_array);
    for tool in tools.into_iter().flatten().take(4096) {
        let Some(name) = tool.get("name").and_then(Value::as_str) else {
            continue;
        };
        if name.starts_with("mcp__") {
            sink.define(name, sink::len(&tool.to_string()));
        }
    }
}

fn attachment(sink: &mut Sink, attachment: Option<&RawValue>) {
    let Some(value) = attachment.and_then(|raw| serde_json::from_str::<Value>(raw.get()).ok())
    else {
        return;
    };
    if value.get("type").and_then(Value::as_str) != Some("deferred_tools_delta") {
        return;
    }
    let names = value.get("addedNames").and_then(Value::as_array);
    for name in names
        .into_iter()
        .flatten()
        .take(8192)
        .filter_map(Value::as_str)
    {
        if name.starts_with("mcp__") {
            sink.define(name, 0);
        }
    }
}
