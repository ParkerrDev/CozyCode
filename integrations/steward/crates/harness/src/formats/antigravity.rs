//! Antigravity's command line: one database a conversation,
//! `~/.gemini/antigravity-cli/conversations/<id>.db`, whose `steps` hold
//! protocol buffers this crate does not decode whole. A tool call inside a
//! step is a message whose field 2 is the tool's name and field 3 its
//! arguments as JSON; MCP tools are named `mcp_<server>_<tool>`. Calls are
//! found by that pattern and counted once per conversation for each name and
//! arguments. Results are not measured, and every call is dated by the
//! database's last change. `history.jsonl` beside it is what the person
//! typed (`display`, `timestamp` in milliseconds).

use crate::sink::{Call, Sink};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;

/// The most steps read from one conversation.
const MAX_STEPS: i64 = 200_000;
/// The most calls taken from one step.
const MAX_CALLS: usize = 256;

/// Reads one conversation's database into `sink`.
///
/// # Errors
/// When the database cannot be opened or read.
pub fn read(path: &Path, sink: &mut Sink, at: i64) -> Result<(), sessions::db::DbError> {
    let db = sessions::db::open(path)?;
    let mut statement = db
        .conn
        .prepare("SELECT step_payload FROM steps WHERE step_payload IS NOT NULL LIMIT ?1")
        .map_err(|error| db.error(error))?;
    let mut rows = statement
        .query([MAX_STEPS])
        .map_err(|error| db.error(error))?;
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    while let Some(row) = rows.next().map_err(|error| db.error(error))? {
        let payload: Vec<u8> = row.get(0).map_err(|error| db.error(error))?;
        for (name, arguments) in calls(&payload) {
            if seen.len() < 100_000 && seen.insert((name.clone(), arguments.clone())) {
                sink.call(Call {
                    name: &name,
                    input: &arguments,
                    id: None,
                    at,
                    script: false,
                });
            }
        }
    }
    Ok(())
}

/// A varint at the start of `bytes`: its value and length.
fn varint(bytes: &[u8]) -> Option<(usize, usize)> {
    let mut value = 0_usize;
    for (index, byte) in bytes.iter().take(4).enumerate() {
        let part =
            usize::from(byte & 0x7f).checked_shl(u32::try_from(index).ok()?.checked_mul(7)?)?;
        value |= part;
        if byte & 0x80 == 0 {
            return Some((value, index.checked_add(1)?));
        }
    }
    None
}

/// A length-delimited field with tag `tag` at the start of `bytes`: its
/// contents and where the bytes after it start.
fn field(bytes: &[u8], tag: u8) -> Option<(&[u8], usize)> {
    if bytes.first() != Some(&tag) {
        return None;
    }
    let (len, size) = varint(bytes.get(1..)?)?;
    let start = size.checked_add(1)?;
    let end = start.checked_add(len)?;
    Some((bytes.get(start..end)?, end))
}

fn is_name(bytes: &[u8]) -> bool {
    !bytes.is_empty()
        && bytes.len() <= 128
        && bytes.first().is_some_and(u8::is_ascii_alphabetic)
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

/// Every `(name, arguments)` call in one step.
#[must_use]
pub fn calls(payload: &[u8]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for at in 0..payload.len() {
        if out.len() >= MAX_CALLS {
            break;
        }
        let Some(rest) = payload.get(at..) else {
            break;
        };
        let Some((name, next)) = field(rest, 0x12) else {
            continue;
        };
        if !is_name(name) {
            continue;
        }
        let Some((arguments, _)) = rest.get(next..).and_then(|after| field(after, 0x1a)) else {
            continue;
        };
        if arguments.first() != Some(&b'{') {
            continue;
        }
        let (Ok(name), Ok(arguments)) = (std::str::from_utf8(name), std::str::from_utf8(arguments))
        else {
            continue;
        };
        out.push((name.to_owned(), arguments.to_owned()));
    }
    out
}

/// Reads `history.jsonl`'s prompts into `sink`.
pub fn history(sink: &mut Sink, text: &str, fallback: i64) {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return;
    };
    let at = value
        .get("timestamp")
        .and_then(Value::as_i64)
        .and_then(sessions::util::plausible)
        .unwrap_or(fallback);
    if let Some(display) = value.get("display").and_then(Value::as_str) {
        sink.prompt(display, at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_is_found_by_its_name_and_arguments_fields() {
        let name = b"mcp_t3-code_t3_thread_read";
        let args = br#"{"limit":3}"#;
        let mut step = b"\x0a\x04call".to_vec();
        step.push(0x12);
        step.push(u8::try_from(name.len()).unwrap());
        step.extend_from_slice(name);
        step.push(0x1a);
        step.push(u8::try_from(args.len()).unwrap());
        step.extend_from_slice(args);
        assert_eq!(
            calls(&step),
            [(
                "mcp_t3-code_t3_thread_read".to_owned(),
                r#"{"limit":3}"#.to_owned()
            )]
        );
        assert_eq!(varint(&[0xac, 0x02]), Some((300, 2)));
    }
}
