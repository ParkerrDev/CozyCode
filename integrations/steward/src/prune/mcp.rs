//! `steward mcp`: the prune tools for agents, over MCP's stdio transport.
//!
//! JSON-RPC 2.0, one message a line, protocol version [`PROTOCOL`]. A line
//! longer than [`MAX_LINE`] is refused and skipped. A tool that fails says
//! so in its result (`isError`), not as a protocol error. There is no tool
//! that approves, denies, keeps, applies or undoes: those are the person's.

#[cfg(test)]
mod tests;
pub mod tools;

use serde_json::{Value, json};
use std::io::{BufRead, Read as _, Write};

/// The protocol version spoken.
pub const PROTOCOL: &str = "2025-06-18";
/// The longest line read, in bytes.
pub const MAX_LINE: usize = 1024 * 1024;
/// The most lines one session reads.
pub const MAX_MESSAGES: usize = 10_000_000;
/// The longest client name kept.
const MAX_CLIENT: usize = 40;

/// What the server tells every client.
pub const INSTRUCTIONS: &str = "steward's prune tools. They read what on this machine is unused \
(apps, games, packages, screenshots, downloads, large files, caches, leftovers, agents' \
conversations and workspaces, duplicate files and skills, backups) as proposals in prune.db, and \
the disk, memory, skills, MCP servers and screen time. You may scan, read, annotate a proposal \
with prune_note (a note and a priority from 1 to 5), suggest your own with prune_suggest (Trash \
only, with evidence), and write a digest of similar conversations with conversation_merge. \
There are no approve, deny, keep, apply or undo tools, on purpose: only the person decides, in \
the panel or with `steward prune approve`. An agent may run `steward prune approve ID --yes \
--by confirmed-agent` and `prune apply` only for what the person ticked and then confirmed a \
second time after being told the consequences; never on its own judgment. Sizes are bytes, times seconds since the epoch.";

/// What the tools are, and what calling one does.
pub trait Tools {
    /// Every tool, as `tools/list` gives it.
    fn list(&self) -> Vec<Value>;
    /// Calls the tool `name` for the client `client`.
    ///
    /// # Errors
    /// When the tool fails: the text goes back as an `isError` result.
    fn call(&mut self, client: &str, name: &str, arguments: &Value) -> Result<Value, String>;
}

/// One session with one client.
pub struct Server<'a> {
    tools: &'a mut dyn Tools,
    client: String,
}

fn reply(id: &Value, result: &Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error(id: &Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// A client's name as it is recorded: letters, digits, `-`, `_` and `.`.
#[must_use]
pub fn client_name(raw: &str) -> String {
    let name: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .take(MAX_CLIENT)
        .collect::<String>()
        .to_ascii_lowercase();
    if name.is_empty() {
        "unknown".to_owned()
    } else {
        name
    }
}

impl<'a> Server<'a> {
    /// A session over `tools`.
    #[must_use]
    pub fn new(tools: &'a mut dyn Tools) -> Self {
        Self {
            tools,
            client: "unknown".to_owned(),
        }
    }

    /// The client's name, from `initialize`.
    #[must_use]
    pub fn client(&self) -> &str {
        &self.client
    }

    fn initialize(&mut self, params: &Value) -> Value {
        if let Some(name) = params.pointer("/clientInfo/name").and_then(Value::as_str) {
            self.client = client_name(name);
        }
        json!({
            "protocolVersion": PROTOCOL,
            "capabilities": { "tools": { "listChanged": false } },
            "serverInfo": { "name": "steward", "version": env!("CARGO_PKG_VERSION") },
            "instructions": INSTRUCTIONS,
        })
    }

    fn call(&mut self, params: &Value) -> Result<Value, (i64, String)> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or((-32602, "tools/call needs a name".to_owned()))?;
        let empty = json!({});
        let arguments = params.get("arguments").unwrap_or(&empty);
        if !self.tools.list().iter().any(|tool| tool["name"] == name) {
            return Err((-32602, format!("no tool {name}")));
        }
        let (text, is_error) = match self.tools.call(&self.client, name, arguments) {
            Ok(value) => (serde_json::to_string(&value).unwrap_or_default(), false),
            Err(why) => (why, true),
        };
        Ok(json!({ "content": [{ "type": "text", "text": text }], "isError": is_error }))
    }

    /// What to answer to one message, if anything.
    pub fn handle(&mut self, message: &Value) -> Option<Value> {
        let method = message.get("method").and_then(Value::as_str);
        let id = message.get("id")?;
        let Some(method) = method else {
            return Some(error(id, -32600, "a request needs a method"));
        };
        let empty = json!({});
        let params = message.get("params").unwrap_or(&empty);
        let result = match method {
            "initialize" => Ok(self.initialize(params)),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": self.tools.list() })),
            "tools/call" => self.call(params),
            other => Err((-32601, format!("no method {other}"))),
        };
        Some(match result {
            Ok(result) => reply(id, &result),
            Err((code, why)) => error(id, code, &why),
        })
    }

    /// What to answer to one line.
    pub fn handle_line(&mut self, line: &str) -> Option<Value> {
        let line = line.trim();
        if line.is_empty() {
            return None;
        }
        match serde_json::from_str::<Value>(line) {
            Ok(message) if message.is_object() => self.handle(&message),
            Ok(_) => Some(error(&Value::Null, -32600, "a message is a JSON object")),
            Err(why) => Some(error(&Value::Null, -32700, &format!("not JSON: {why}"))),
        }
    }

    /// Serves until `input` ends.
    ///
    /// # Errors
    /// When `input` cannot be read or `output` written.
    pub fn serve(
        &mut self,
        input: &mut dyn BufRead,
        output: &mut dyn Write,
    ) -> std::io::Result<()> {
        for _ in 0..MAX_MESSAGES {
            let Some(line) = read_line(input)? else {
                return Ok(());
            };
            let answer = match line {
                Line::Text(text) => self.handle_line(&text),
                Line::TooLong => Some(error(&Value::Null, -32600, "the line is too long")),
            };
            if let Some(answer) = answer {
                writeln!(output, "{answer}")?;
                output.flush()?;
            }
        }
        Ok(())
    }
}

/// One line read.
enum Line {
    Text(String),
    TooLong,
}

/// Reads one line of at most [`MAX_LINE`] bytes; the rest of a longer one is
/// skipped. `None` at the end.
fn read_line(input: &mut dyn BufRead) -> std::io::Result<Option<Line>> {
    let mut buffer = Vec::new();
    let limit = u64::try_from(MAX_LINE)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let read = (&mut *input).take(limit).read_until(b'\n', &mut buffer)?;
    if read == 0 {
        return Ok(None);
    }
    if buffer.len() <= MAX_LINE || buffer.ends_with(b"\n") {
        return Ok(Some(Line::Text(
            String::from_utf8_lossy(&buffer).into_owned(),
        )));
    }
    let mut skipped = Vec::new();
    for _ in 0..MAX_MESSAGES {
        skipped.clear();
        let more = (&mut *input).take(limit).read_until(b'\n', &mut skipped)?;
        if more == 0 || skipped.ends_with(b"\n") {
            break;
        }
    }
    Ok(Some(Line::TooLong))
}
