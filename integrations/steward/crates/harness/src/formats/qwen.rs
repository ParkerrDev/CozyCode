//! Qwen Code: `~/.qwen/tmp/<hash>/chats/*.json`, one object whose
//! `messages` each have a `type` (`user`, or the model's), a `timestamp`,
//! `content`, and for the model `toolCalls` (`id`, `name`, `args`,
//! `result`). Newer versions write the same messages one a line. None is on
//! this machine as this is written, so this reads the documented shape.

use crate::sink::{self, Call, Sink};
use serde_json::Value;

/// The most messages read from one chat.
const MAX_MESSAGES: usize = 100_000;

/// Reads a whole chat file's text into `sink`: one object with `messages`,
/// or one message a line.
pub fn file(sink: &mut Sink, text: &str, fallback: i64) {
    if let Ok(value) = serde_json::from_str::<Value>(text) {
        let messages = value.get("messages").and_then(Value::as_array);
        for message in messages.into_iter().flatten().take(MAX_MESSAGES) {
            one(sink, message, fallback);
        }
        return;
    }
    for line in text.lines().take(MAX_MESSAGES) {
        if let Ok(message) = serde_json::from_str::<Value>(line) {
            one(sink, &message, fallback);
        }
    }
}

fn one(sink: &mut Sink, message: &Value, fallback: i64) {
    let at = message
        .get("timestamp")
        .and_then(Value::as_str)
        .and_then(sessions::util::parse_time)
        .unwrap_or(fallback);
    if message.get("type").and_then(Value::as_str) == Some("user") {
        if let Some(text) = message.get("content").and_then(Value::as_str) {
            sink.prompt(text, at);
        }
        return;
    }
    let calls = message.get("toolCalls").and_then(Value::as_array);
    for call in calls.into_iter().flatten().take(512) {
        let name = call.get("name").and_then(Value::as_str).unwrap_or("");
        let args = call.get("args").map(Value::to_string).unwrap_or_default();
        let id = call.get("id").and_then(Value::as_str).unwrap_or("");
        sink.call(Call {
            name,
            input: &args,
            id: Some(id),
            at,
            script: false,
        });
        let result = call.get("result").map_or(0, |r| sink::len(&r.to_string()));
        sink.result(id, result);
    }
}
