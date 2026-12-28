//! One message of a transcript, read out of whichever JSON shape the tool
//! wrote it in.
//!
//! The tools agree more than they differ: a role (`role`, or `type` naming
//! one), and content that is either text or a list of parts, each with a
//! `type` and, for text, a `text`. Tool calls are parts or lists named
//! `tool_use`, `function_call`, `custom_tool_call` or `tool_calls`.

use serde_json::Value;

/// Who said it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
}

/// One message: its text, and the names of the tools it called.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Turn {
    pub role: Role,
    pub text: String,
    pub tools: Vec<String>,
}

/// The most parts of one message looked at.
const MAX_PARTS: usize = 512;

/// The role a name stands for.
#[must_use]
pub fn role_of(name: &str) -> Option<Role> {
    match name {
        "user" | "human" => Some(Role::User),
        "assistant" | "gemini" | "model" | "agent" | "ai" => Some(Role::Assistant),
        _ => None,
    }
}

/// Reads a message out of `value`: `{role|type, content|text|message}`.
#[must_use]
pub fn extract(value: &Value) -> Option<Turn> {
    let inner = value.get("message").filter(|inner| inner.is_object());
    let role = [inner, Some(value)]
        .into_iter()
        .flatten()
        .flat_map(|object| ["role", "type"].map(|key| object.get(key)))
        .flatten()
        .find_map(|name| name.as_str().and_then(role_of))?;
    let body = inner.unwrap_or(value);
    let content = body
        .get("content")
        .or_else(|| body.get("text"))
        .or_else(|| body.get("parts"));
    let mut turn = Turn {
        role,
        text: String::new(),
        tools: Vec::new(),
    };
    if let Some(content) = content {
        read_content(content, &mut turn);
    }
    read_tool_calls(value, &mut turn);
    Some(turn)
}

fn read_content(content: &Value, turn: &mut Turn) {
    match content {
        Value::String(text) => push_text(turn, text),
        Value::Array(parts) => {
            for part in parts.iter().take(MAX_PARTS) {
                read_part(part, turn);
            }
        }
        _ => {}
    }
}

fn read_part(part: &Value, turn: &mut Turn) {
    if let Some(text) = part.as_str() {
        push_text(turn, text);
        return;
    }
    let kind = part.get("type").and_then(Value::as_str).unwrap_or("text");
    match kind {
        "text" | "input_text" | "output_text" => {
            if let Some(text) = part.get("text").and_then(Value::as_str) {
                push_text(turn, text);
            }
        }
        "tool_use" | "function_call" | "custom_tool_call" | "tool-call" | "tool_call" => {
            turn.tools.push(tool_name(part));
        }
        _ => {}
    }
}

fn read_tool_calls(value: &Value, turn: &mut Turn) {
    let Some(calls) = value.get("tool_calls").and_then(Value::as_array) else {
        return;
    };
    for call in calls.iter().take(MAX_PARTS) {
        turn.tools.push(tool_name(call));
    }
}

/// The name of a tool call: `name`, or `function.name`.
#[must_use]
pub fn tool_name(call: &Value) -> String {
    call.get("name")
        .or_else(|| {
            call.get("function")
                .and_then(|function| function.get("name"))
        })
        .or_else(|| call.get("tool"))
        .and_then(Value::as_str)
        .unwrap_or("tool")
        .to_owned()
}

fn push_text(turn: &mut Turn, text: &str) {
    if text.trim().is_empty() {
        return;
    }
    if !turn.text.is_empty() {
        turn.text.push('\n');
    }
    turn.text.push_str(text);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_shapes_tools_write_are_read_alike() {
        let claude = json!({"type": "assistant", "message": {"role": "assistant", "content": [
            {"type": "text", "text": "Done."}, {"type": "tool_use", "name": "Bash"}]}});
        let turn = extract(&claude).unwrap();
        assert_eq!(turn.role, Role::Assistant);
        assert_eq!(turn.text, "Done.");
        assert_eq!(turn.tools, ["Bash"]);

        let codex = json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hi"}]});
        assert_eq!(extract(&codex).unwrap().text, "hi");

        let grok = json!({"type": "assistant", "content": "ok", "tool_calls": [{"function": {"name": "read"}}]});
        assert_eq!(extract(&grok).unwrap().tools, ["read"]);

        assert!(extract(&json!({"type": "system", "content": "x"})).is_none());
    }
}
