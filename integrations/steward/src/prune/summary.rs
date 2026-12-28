//! The summaries a panel shows beside the proposals: the disk, the agents'
//! conversations, the skills and MCP servers, and memory. Each is made when
//! a scan or a command reads the thing anyway, and cached in `prune.db`, so
//! the panel never scans.
//!
//! Shapes (every size in bytes, every time in seconds since the epoch):
//!
//! - `disk`: `root`, `scanned_at`, `freshness`, `complete`, `total`, `free`,
//!   `available`, `bytes`, `files`, `top` (`name`, `path`, `bytes`,
//!   `category`, `reclaim`).
//! - `agents`: `conversations`, `bytes`, `tokens`, `stale` and
//!   `stale_bytes` (idle 30 days or more), `tools` (`tool`, `label`,
//!   `conversations`, `bytes`, `tokens`, `last_activity`), and from the
//!   harnesses' transcripts and setup `usage` (`generated_at`,
//!   `mcp_servers`, `mcp_servers_used`, `mcp_calls`, `mcp_result_tokens`,
//!   `skills`, `skills_used`, `skill_invocations`, each count a window of
//!   `d7`, `d30`, `d90` and `all`; `top_mcp` (`server`, `calls_30d`,
//!   `result_tokens_30d`), `unused_mcp` (configured, not called in 90
//!   days), `top_skills` (`skill`, `invocations_30d`), `unused_skills`) and
//!   `audit` (`harnesses`, `installed`, `drift`, `always_on`: `harness`,
//!   `skills`, `mcp_definitions`, `mcp_deferred`, `instructions`, `total`).
//! - `skills`: `skills`, `plugins`, `mcp_servers`, `attention`, `running`,
//!   `agents` (`agent`, `skills`, `loaded`, `mcp_servers`,
//!   `tokens_per_turn`, `running`).
//! - `memory`: `ram` and `swap` (`total_bytes`, `used_bytes`, and for ram
//!   `available_bytes`, `cache_bytes`), `apps_total`, `stuck`, `top`
//!   (`unit`, `name`, `bytes`, `quittable`).

use crate::prune::db::{Db, DbError};
use crate::prune::places::Places;
use reclaim::Context;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

/// Children listed in the disk summary.
const DISK_TOP: usize = 12;
/// Apps listed in the memory summary.
const MEMORY_TOP: usize = 10;
/// Idle days after which a conversation counts as stale in the summary.
const STALE_DAYS: i64 = 30;

/// The disk summary of the home folder, from disktree's cache when it has
/// one, waiting at most `timeout_seconds` for a walk.
///
/// # Errors
/// When disktree's scanner cannot report on the home folder.
pub fn disk(home: &Path, timeout_seconds: u64) -> Result<Value, String> {
    let mut options = disk::ReportOptions::new(home);
    options.depth = 1;
    options.top = DISK_TOP;
    options.timeout_seconds = timeout_seconds;
    let report = disk::report(&options).map_err(|why| why.to_string())?;
    Ok(disk_json(&report))
}

/// The disk summary of a report.
#[must_use]
pub fn disk_json(report: &disk::DiskReport) -> Value {
    let top: Vec<Value> = report
        .tree
        .children
        .iter()
        .take(DISK_TOP)
        .map(|node| {
            json!({
                "name": node.name,
                "path": node.path,
                "bytes": node.bytes,
                "category": node.category,
                "reclaim": node.reclaim,
            })
        })
        .collect();
    json!({
        "root": report.root,
        "scanned_at": report.freshness.scanned_at,
        "freshness": report.freshness.status,
        "complete": report.complete,
        "total": report.space.as_ref().map(|s| s.total),
        "free": report.space.as_ref().map(|s| s.free),
        "available": report.space.as_ref().map(|s| s.available),
        "bytes": report.tree.bytes,
        "files": report.stats.files,
        "top": top,
    })
}

/// The agents summary: every conversation, by tool.
#[must_use]
pub fn agents(context: &Context, options: &sessions::Options) -> Value {
    agents_json(
        &sessions::conversations(context, options).conversations,
        context.now,
    )
}

/// The agents summary of `conversations`.
#[must_use]
pub fn agents_json(conversations: &[sessions::Conversation], now: i64) -> Value {
    let mut tools: BTreeMap<&'static str, (sessions::Tool, u64, u64, u64, i64)> = BTreeMap::new();
    let (mut bytes, mut tokens, mut stale, mut stale_bytes) = (0_u64, 0_u64, 0_u64, 0_u64);
    for c in conversations {
        let row = tools.entry(c.tool.as_str()).or_insert((c.tool, 0, 0, 0, 0));
        row.1 = row.1.saturating_add(1);
        row.2 = row.2.saturating_add(c.bytes);
        row.3 = row.3.saturating_add(c.context.tokens);
        row.4 = row.4.max(c.last_activity.unwrap_or(0));
        bytes = bytes.saturating_add(c.bytes);
        tokens = tokens.saturating_add(c.context.tokens);
        if c.idle_days(now).is_some_and(|days| days >= STALE_DAYS) {
            stale = stale.saturating_add(1);
            stale_bytes = stale_bytes.saturating_add(c.bytes);
        }
    }
    let tools: Vec<Value> = tools
        .values()
        .map(|(tool, count, bytes, tokens, last)| {
            json!({
                "tool": tool.as_str(),
                "label": tool.label(),
                "conversations": count,
                "bytes": bytes,
                "tokens": tokens,
                "last_activity": last,
            })
        })
        .collect();
    json!({
        "conversations": conversations.len(),
        "bytes": bytes,
        "tokens": tokens,
        "stale": stale,
        "stale_bytes": stale_bytes,
        "tools": tools,
    })
}

/// The two parts of the agents summary the harness reports make.
const HARNESS_KEYS: [&str; 2] = ["usage", "audit"];
/// Rows in the summary's top lists.
const HARNESS_TOP: usize = 5;
/// Names in the summary's unused list.
const HARNESS_UNUSED: usize = 20;

/// The harness reports' options: steward's own caches, and servers asked
/// again once their tool lists are a day old.
#[must_use]
pub fn harness_options(places: &Places) -> harness::Options {
    harness::Options {
        state_dir: Some(places.state_dir()),
        data_dir: Some(places.data_dir()),
        ask_servers: true,
        ..harness::Options::from_process()
    }
}

/// The agents summary `fresh`, keeping the harness parts `db` holds, for
/// writers that read only the conversations.
#[must_use]
pub fn with_stored_harness(db: &Db, mut fresh: Value) -> Value {
    if let Ok(Some(stored)) = db.summary("agents") {
        put_harness(&mut fresh, &stored);
    }
    fresh
}

/// Puts the harness reports' parts into the stored agents summary.
///
/// # Errors
/// When the database cannot be read or written.
pub fn store_harness(
    db: &Db,
    usage: &harness::UsageReport,
    audit: &harness::AuditReport,
    now: i64,
) -> Result<(), DbError> {
    let mut value = db.summary("agents")?.unwrap_or_else(|| json!({}));
    put_harness(&mut value, &harness_json(usage, audit));
    db.set_summary("agents", &value, now)
}

/// The agents summary with the harness reports' parts: everything read now.
#[must_use]
pub fn agents_with_harness(
    context: &Context,
    options: &sessions::Options,
    harness: &harness::Options,
) -> Value {
    let mut value = agents(context, options);
    let (usage, audit) = harness::reports(context, harness);
    put_harness(&mut value, &harness_json(&usage, &audit));
    value
}

/// The usage and audit parts of the agents summary.
#[must_use]
pub fn harness_json(usage: &harness::UsageReport, audit: &harness::AuditReport) -> Value {
    let top_mcp: Vec<Value> = usage
        .mcp
        .iter()
        .filter(|server| server.usage.calls.d30 > 0)
        .take(HARNESS_TOP)
        .map(|server| json!({ "server": server.server, "calls_30d": server.usage.calls.d30, "result_tokens_30d": server.usage.result_tokens.d30 }))
        .collect();
    let unused_mcp: Vec<&str> = usage
        .mcp
        .iter()
        .filter(|server| server.configured && server.usage.calls.d90 == 0)
        .take(HARNESS_UNUSED)
        .map(|server| server.server.as_str())
        .collect();
    let top_skills: Vec<Value> = usage
        .skills
        .iter()
        .filter(|skill| skill.installed && skill.invocations.total.d30 > 0)
        .take(HARNESS_TOP)
        .map(
            |skill| json!({ "skill": skill.skill, "invocations_30d": skill.invocations.total.d30 }),
        )
        .collect();
    let unused_skills = usage
        .skills
        .iter()
        .filter(|skill| skill.installed && skill.invocations.total.d90 == 0)
        .count();
    let totals = &usage.totals;
    json!({
        "usage": {
            "generated_at": usage.generated_at,
            "mcp_servers": totals.mcp_servers,
            "mcp_servers_used": totals.mcp_servers_used,
            "mcp_calls": totals.mcp_calls,
            "mcp_result_tokens": totals.mcp_result_tokens,
            "skills": totals.skills,
            "skills_used": totals.skills_used,
            "skill_invocations": totals.skill_invocations,
            "top_mcp": top_mcp,
            "unused_mcp": unused_mcp,
            "top_skills": top_skills,
            "unused_skills": unused_skills,
        },
        "audit": {
            "harnesses": audit.totals.harnesses,
            "installed": audit.totals.installed,
            "drift": audit.totals.drift,
            "always_on": audit.totals.always_on,
        },
    })
}

/// Puts the harness parts of `from` into the agents summary `into`.
pub fn put_harness(into: &mut Value, from: &Value) {
    let Some(map) = into.as_object_mut() else {
        return;
    };
    for key in HARNESS_KEYS {
        if let Some(part) = from.get(key) {
            map.insert(key.to_owned(), part.clone());
        }
    }
}

/// The skills summary.
#[must_use]
pub fn skills(context: &Context) -> Value {
    skills_json(&skills::inventory(context))
}

/// The skills summary of an inventory.
#[must_use]
pub fn skills_json(inventory: &skills::Inventory) -> Value {
    let agents: Vec<Value> = inventory
        .totals
        .iter()
        .map(|total| {
            json!({
                "agent": total.agent,
                "skills": total.skills,
                "loaded": total.loaded,
                "mcp_servers": total.mcp_servers,
                "tokens_per_turn": total.tokens_per_turn,
                "running": total.running,
            })
        })
        .collect();
    json!({
        "skills": inventory.skills.len(),
        "plugins": inventory.plugins.len(),
        "mcp_servers": inventory.mcp.len(),
        "attention": inventory.attention.len(),
        "running": inventory.running,
        "agents": agents,
    })
}

/// The memory summary, now.
///
/// # Errors
/// When `/proc` cannot be read.
pub fn memory(now: i64) -> Result<Value, String> {
    let report = sweep::memory(MEMORY_TOP, now).map_err(|why| why.to_string())?;
    Ok(memory_json(&report))
}

/// The memory summary of a report.
#[must_use]
pub fn memory_json(report: &sweep::MemoryReport) -> Value {
    let top: Vec<Value> = report
        .apps
        .iter()
        .take(MEMORY_TOP)
        .map(|app| {
            json!({
                "unit": app.unit,
                "name": app.name,
                "bytes": app.bytes,
                "quittable": app.quittable,
            })
        })
        .collect();
    json!({
        "ram": {
            "total_bytes": report.ram.total_bytes,
            "used_bytes": report.ram.used_bytes,
            "available_bytes": report.ram.available_bytes,
            "cache_bytes": report.ram.cache_bytes,
        },
        "swap": {
            "total_bytes": report.swap.total_bytes,
            "used_bytes": report.swap.used_bytes,
        },
        "apps_total": report.apps_total,
        "stuck": report.stuck.len(),
        "top": top,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversation_writers_keep_the_harness_parts() {
        let db = Db::in_memory().unwrap();
        let stored =
            json!({ "conversations": 1, "usage": { "mcp_servers": 3 }, "audit": { "drift": 2 } });
        db.set_summary("agents", &stored, 1).unwrap();
        let fresh = with_stored_harness(&db, json!({ "conversations": 5 }));
        assert_eq!(fresh["conversations"], 5);
        assert_eq!(fresh["usage"]["mcp_servers"], 3);
        assert_eq!(fresh["audit"]["drift"], 2);
        let mut plain = json!({ "conversations": 2 });
        put_harness(&mut plain, &json!({ "other": 1 }));
        assert!(plain.get("other").is_none());
    }
}
