//! The tools: what each takes, and the machine they read.

mod look;
mod prune;

use super::Tools;
use crate::prune::config::PruneConfig;
use crate::prune::places::Places;
use serde_json::{Value, json};

/// The most bytes one answer sends; a longer one asks for paging.
pub const MAX_OUTPUT: usize = 256 * 1024;
/// A page's length when none is asked for.
pub const DEFAULT_LIMIT: u64 = 20;
/// The longest page.
pub const MAX_LIMIT: u64 = 100;

/// The tools over this machine and its `prune.db`.
pub struct Machine {
    pub places: Places,
    pub config: PruneConfig,
}

fn tool(name: &str, description: &str, properties: &Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        },
    })
}

fn paging() -> Value {
    json!({
        "offset": { "type": "integer", "minimum": 0 },
        "limit": { "type": "integer", "minimum": 1, "maximum": MAX_LIMIT },
    })
}

fn with_paging(mut properties: Value) -> Value {
    if let (Some(map), Value::Object(page)) = (properties.as_object_mut(), paging()) {
        map.extend(page);
    }
    properties
}

fn prune_tools() -> Vec<Value> {
    let text = json!({ "type": "string" });
    vec![
        tool(
            "prune_scan",
            "Scan sources for unused things and store them as proposals. With no sources, every source that is on, and the panel's summaries; this can take minutes.",
            &json!({ "sources": { "type": "array", "items": text } }),
            &[],
        ),
        tool(
            "prune_proposals",
            "List proposals, biggest first, each with evidence and its first items.",
            &with_paging(
                json!({ "status": { "type": "string", "enum": ["open", "approved", "denied", "kept", "applied", "partial", "failed", "gone"] }, "kind": text, "source": text, "max_items": { "type": "integer", "minimum": 0, "maximum": 200 } }),
            ),
            &[],
        ),
        tool(
            "prune_proposal",
            "One proposal in full: evidence, items (capped at max_items), notes, outcome.",
            &json!({ "id": text, "max_items": { "type": "integer", "minimum": 0, "maximum": 2000 } }),
            &["id"],
        ),
        tool(
            "prune_note",
            "Annotate a proposal with a note and an optional priority from 1 (low) to 5 (high). Recorded as yours.",
            &json!({ "id": text, "text": text, "priority": { "type": "integer", "minimum": 1, "maximum": 5 } }),
            &["id", "text"],
        ),
        tool(
            "prune_suggest",
            "Suggest your own proposal: paths to move to the Trash, with evidence (facts with numbers and dates). Only paths the guard allows. It is stored open for the person to decide.",
            &json!({ "title": text, "detail": text, "kind": text, "risk": { "type": "string", "enum": ["low", "medium", "high"] }, "evidence": { "type": "array", "items": text, "minItems": 1 }, "paths": { "type": "array", "items": text, "minItems": 1 } }),
            &["title", "evidence", "paths"],
        ),
        tool(
            "prune_history",
            "The person's decisions, newest first.",
            &paging(),
            &[],
        ),
        tool(
            "prune_prefs",
            "What the person's decisions taught (per source and kind), the base thresholds, and which sources are on.",
            &json!({}),
            &[],
        ),
    ]
}

fn look_tools() -> Vec<Value> {
    let text = json!({ "type": "string" });
    let int = json!({ "type": "integer", "minimum": 0 });
    vec![
        tool(
            "disk_report",
            "Disk use under a folder (the home folder by default), from disktree's cache when fresh.",
            &json!({ "path": text, "depth": { "type": "integer", "minimum": 0, "maximum": 4 }, "top": { "type": "integer", "minimum": 1, "maximum": 100 } }),
            &[],
        ),
        tool(
            "disk_inspect",
            "One folder's tree, to a depth.",
            &json!({ "path": text, "depth": { "type": "integer", "minimum": 0, "maximum": 4 } }),
            &["path"],
        ),
        tool(
            "conversations",
            "Every agent conversation on this machine (Claude Code, Codex, T3 Code, OpenCode, Cursor and the rest).",
            &with_paging(
                json!({ "tool": text, "project": text, "min_idle_days": int, "min_bytes": int, "min_context": int, "top_level_only": { "type": "boolean" }, "sort": { "type": "string", "enum": ["activity", "age", "size", "context", "messages"] } }),
            ),
            &[],
        ),
        tool(
            "conversation_clusters",
            "Groups of similar conversations in one project, newest member first; a cluster's key is its newest member's key.",
            &paging(),
            &[],
        ),
        tool(
            "conversation_merge",
            "Write the Markdown digest of a cluster (deletes nothing), then open a proposal to take the originals away for the person to decide.",
            &json!({ "cluster": text }),
            &["cluster"],
        ),
    ]
}

fn agent_tools() -> Vec<Value> {
    vec![
        tool(
            "workspaces",
            "Agents' working copies: worktrees and scratch folders, with whether they are in use.",
            &paging(),
            &[],
        ),
        tool(
            "skills_inventory",
            "Agent skills and plugins by agent, with per-turn token cost and what needs attention.",
            &paging(),
            &[],
        ),
        tool(
            "mcp_servers",
            "The MCP servers each agent is set up with (never secrets).",
            &paging(),
            &[],
        ),
        tool(
            "agent_usage",
            "What the coding agents really use, from every harness's transcripts: calls, result tokens and last use per MCP server and tool, invocations per skill, and what each costs a turn, over 7, 30 and 90 days and all time. section summary (the default: totals and notes), mcp or skills (paged, most used first) or harnesses (what each transcript store gave and could not record).",
            &with_paging(
                json!({ "section": { "type": "string", "enum": ["summary", "mcp", "skills", "harnesses"] } }),
            ),
            &[],
        ),
        tool(
            "agent_audit",
            "Every agent harness on this machine (Claude Code, Codex, OpenCode, Cursor, Grok, Pi, Qwen Code, Antigravity, T3 Code, Freebuff): program, config, instructions file and where it resolves, MCP servers, skills, tokens every turn costs, T3 Code's copies of a harness's config, and every drift between them. section summary (totals and drift), harnesses or all (the default).",
            &json!({ "section": { "type": "string", "enum": ["summary", "harnesses", "all"] } }),
            &[],
        ),
        tool(
            "memory",
            "Memory now: RAM, swap, apps by memory, stuck processes.",
            &json!({ "limit": { "type": "integer", "minimum": 1, "maximum": 100 } }),
            &[],
        ),
        tool(
            "screen_time",
            "Screen time recorded by steward: today, the week, or per app over days.",
            &json!({ "range": { "type": "string", "enum": ["today", "week", "apps"] }, "days": { "type": "integer", "minimum": 1, "maximum": 3650 } }),
            &[],
        ),
    ]
}

/// A text argument.
pub fn text<'a>(arguments: &'a Value, name: &str) -> Option<&'a str> {
    arguments.get(name).and_then(Value::as_str)
}

/// A text argument that must be there.
///
/// # Errors
/// When it is missing.
pub fn needed<'a>(arguments: &'a Value, name: &str) -> Result<&'a str, String> {
    text(arguments, name).ok_or_else(|| format!("{name} is needed"))
}

/// A number argument, at most `max`.
///
/// # Errors
/// When it is not a whole number within bounds.
pub fn number(arguments: &Value, name: &str, default: u64, max: u64) -> Result<u64, String> {
    match arguments.get(name) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => value
            .as_u64()
            .filter(|n| *n <= max)
            .ok_or_else(|| format!("{name} is a whole number from 0 to {max}")),
    }
}

/// The page `offset` and `limit` ask for.
///
/// # Errors
/// When either is out of bounds.
pub fn page(arguments: &Value) -> Result<(usize, usize), String> {
    let offset = number(arguments, "offset", 0, u64::from(u32::MAX))?;
    let limit = number(arguments, "limit", DEFAULT_LIMIT, MAX_LIMIT)?.max(1);
    Ok((
        usize::try_from(offset).unwrap_or(usize::MAX),
        usize::try_from(limit).unwrap_or(1),
    ))
}

/// A page of `all`, with its total.
#[must_use]
pub fn paged<T: serde::Serialize>(all: &[T], (offset, limit): (usize, usize), key: &str) -> Value {
    let items: Vec<&T> = all.iter().skip(offset).take(limit).collect();
    let mut out = serde_json::Map::new();
    out.insert("total".into(), json!(all.len()));
    out.insert("offset".into(), json!(offset));
    out.insert(key.into(), json!(items));
    Value::Object(out)
}

impl Tools for Machine {
    fn list(&self) -> Vec<Value> {
        let mut all = prune_tools();
        all.extend(look_tools());
        all.extend(agent_tools());
        all
    }

    fn call(&mut self, client: &str, name: &str, arguments: &Value) -> Result<Value, String> {
        let value = match name {
            "prune_scan" => prune::scan(self, arguments),
            "prune_proposals" => prune::proposals(self, arguments),
            "prune_proposal" => prune::proposal(self, arguments),
            "prune_note" => prune::note(self, client, arguments),
            "prune_suggest" => prune::suggest(self, client, arguments),
            "prune_history" => prune::history(self, arguments),
            "prune_prefs" => prune::prefs(self),
            other => look::call(self, other, arguments),
        }?;
        let size = serde_json::to_string(&value).map_or(0, |text| text.len());
        if size > MAX_OUTPUT {
            return Err(format!(
                "the answer is {size} bytes, over the {MAX_OUTPUT} sent at once: ask for less with limit, offset or max_items"
            ));
        }
        Ok(value)
    }
}
