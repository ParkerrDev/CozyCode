//! Codex: rollouts in `~/.codex/sessions/<yyyy>/<mm>/<dd>/rollout-*.jsonl`,
//! and compressed with zstd in `~/.codex/archived_sessions`.
//!
//! Every line is `{timestamp, type, payload}`. A `response_item` whose
//! payload is a `function_call` has `name`, `arguments` and `call_id`, and a
//! `namespace` that, for an MCP server, is `mcp__<server>`; a
//! `custom_tool_call` has `name` and `input`, and when the name is `exec`
//! the input is a Code Mode script that calls `tools.mcp__<server>__<tool>`
//! (with the server's dashes made underscores) and `tools.exec_command`.
//! Their results are `function_call_output` and `custom_tool_call_output`
//! with the same `call_id`; a result's length is its JSON's. What the person
//! typed is an `event_msg` of type `user_message` (`message`), or in newer
//! rollouts an `item_completed` whose `item` is a `UserMessage`. An
//! `additional_tools` item lists tool definitions by namespace.

use crate::sink::{self, Call, Sink};
use serde::Deserialize;
use serde_json::Value;
use serde_json::value::RawValue;

#[derive(Deserialize)]
struct Line<'a> {
    timestamp: Option<&'a str>,
    #[serde(borrow)]
    payload: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct Payload<'a> {
    #[serde(rename = "type")]
    kind: Option<&'a str>,
    name: Option<String>,
    namespace: Option<String>,
    arguments: Option<String>,
    input: Option<String>,
    call_id: Option<String>,
    #[serde(borrow)]
    output: Option<&'a RawValue>,
    message: Option<String>,
    #[serde(borrow)]
    item: Option<&'a RawValue>,
    #[serde(borrow)]
    tools: Option<&'a RawValue>,
}

fn wanted(text: &str) -> bool {
    [
        "\"function_call",
        "\"custom_tool_call",
        "\"user_message\"",
        "\"UserMessage\"",
        "\"additional_tools\"",
    ]
    .iter()
    .any(|marker| text.contains(marker))
}

/// Reads one rollout line into `sink`.
pub fn line(sink: &mut Sink, text: &str, fallback: i64) {
    if !wanted(text) {
        return;
    }
    let Ok(line) = serde_json::from_str::<Line<'_>>(text) else {
        return;
    };
    let Some(payload) = line
        .payload
        .and_then(|raw| serde_json::from_str::<Payload<'_>>(raw.get()).ok())
    else {
        return;
    };
    let at = line
        .timestamp
        .and_then(sessions::util::parse_time)
        .unwrap_or(fallback);
    match payload.kind {
        Some("function_call" | "custom_tool_call") => call(sink, &payload, at),
        Some("function_call_output" | "custom_tool_call_output") => {
            let bytes = payload.output.map_or(0, |raw| sink::len(raw.get()));
            sink.result(payload.call_id.as_deref().unwrap_or(""), bytes);
        }
        Some("user_message") => {
            if let Some(message) = &payload.message {
                sink.prompt(message, at);
            }
        }
        Some("item_completed") => user_item(sink, payload.item, at),
        Some("additional_tools") => definitions(sink, payload.tools),
        _ => {}
    }
}

fn call(sink: &mut Sink, payload: &Payload<'_>, at: i64) {
    let name = payload.name.as_deref().unwrap_or("");
    let full = match payload.namespace.as_deref() {
        Some(namespace) if namespace.starts_with("mcp__") => format!("{namespace}__{name}"),
        _ => name.to_owned(),
    };
    let input = payload
        .arguments
        .as_deref()
        .or(payload.input.as_deref())
        .unwrap_or("");
    sink.call(Call {
        name: &full,
        input,
        id: payload.call_id.as_deref(),
        at,
        script: payload.kind == Some("custom_tool_call") && name == "exec",
    });
}

fn user_item(sink: &mut Sink, item: Option<&RawValue>, at: i64) {
    let Some(value) = item.and_then(|raw| serde_json::from_str::<Value>(raw.get()).ok()) else {
        return;
    };
    if value.get("type").and_then(Value::as_str) != Some("UserMessage") {
        return;
    }
    let content = value.get("content").and_then(Value::as_array);
    for part in content.into_iter().flatten().take(64) {
        if let Some(text) = part.get("text").and_then(Value::as_str) {
            sink.prompt(text, at);
        }
    }
}

fn definitions(sink: &mut Sink, tools: Option<&RawValue>) {
    let Some(Value::Array(spaces)) = tools.and_then(|raw| serde_json::from_str(raw.get()).ok())
    else {
        return;
    };
    for space in spaces.iter().take(256) {
        let Some(namespace) = space.get("name").and_then(Value::as_str) else {
            continue;
        };
        if !namespace.starts_with("mcp__") {
            continue;
        }
        let inner = space.get("tools").and_then(Value::as_array);
        for tool in inner.into_iter().flatten().take(1024) {
            if let Some(name) = tool.get("name").and_then(Value::as_str) {
                sink.define(
                    &format!("{namespace}__{name}"),
                    sink::len(&tool.to_string()),
                );
            }
        }
    }
}
