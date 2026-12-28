//! harness: what every coding agent on this machine really uses, and how
//! each one is set up.
//!
//! [`reports()`] reads every harness's transcripts (Claude Code, Codex,
//! OpenCode, Cursor, Grok, Pi, Qwen Code, Antigravity; see [`scan`]) and
//! counts, per harness and over 7, 30 and 90 days and all time, the calls
//! to each MCP server and tool, the bytes and estimated tokens their results
//! put into context, and each skill's invocations (its skill tool, reads of
//! its `SKILL.md`, and `/name` or `$name` typed in a prompt). It asks each
//! stdio MCP server for its tools at most once a day to say what their
//! definitions cost a turn ([`tooldefs`]). The audit ([`audit`]) says which
//! harnesses are installed, where their program, config and instructions
//! file are, which MCP servers and skills each has, what every turn costs
//! each before any work, and where they drift apart, T3 Code's own copies of
//! a harness's config included.
//!
//! Everything here reads, except two caches it keeps for itself and the
//! servers it starts and stops. No environment value, header or token is
//! ever reported or written.

#![expect(
    clippy::doc_markdown,
    reason = "OpenCode, Antigravity and the rest are names, written as their makers spell them"
)]

pub mod audit;
pub mod formats;
pub mod lines;
pub mod model;
pub mod names;
pub mod scan;
pub mod sink;
pub mod tally;
pub mod text;
pub mod tooldefs;
pub mod usage;

pub use model::*;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// How the reports are made.
#[derive(Debug, Clone)]
pub struct Options {
    /// Where the per-transcript cache is kept; none keeps nothing.
    pub state_dir: Option<PathBuf>,
    /// Where the servers' tool lists are kept; none asks no server.
    pub data_dir: Option<PathBuf>,
    /// Whether servers whose answer is a day old are asked again.
    pub ask_servers: bool,
    /// Transcripts read at once.
    pub workers: usize,
    /// `PATH`, to find programs by.
    pub path: Option<String>,
    /// The skills inventory's options: environment, divisor, `/proc`.
    pub skills: skills::Options,
}

impl Options {
    /// The process's own environment, no caches, and as many readers as
    /// there are processors, up to eight.
    #[must_use]
    pub fn from_process() -> Self {
        Self {
            state_dir: None,
            data_dir: None,
            ask_servers: false,
            workers: std::thread::available_parallelism().map_or(4, |n| n.get().min(8)),
            path: std::env::var("PATH").ok(),
            skills: skills::Options::from_process(),
        }
    }
}

/// The servers' tool lists: asked again where a day old, or only read.
fn listed(context: &reclaim::Context, options: &Options, notes: &mut Vec<Note>) -> tooldefs::Cache {
    let Some(dir) = options.data_dir.as_deref() else {
        return tooldefs::Cache::new();
    };
    if !options.ask_servers {
        return tooldefs::load(dir);
    }
    let launches = skills::mcp::launches(context, &options.skills.env);
    let (cache, error) = tooldefs::refresh(dir, &launches, &context.home, context.now);
    if let Some(error) = error {
        notes.push(Note {
            what: dir.join(tooldefs::CACHE_FILE).display().to_string(),
            detail: format!("not saved: {error}"),
        });
    }
    cache
}

/// The usage report and the audit, from one read of everything.
#[must_use]
pub fn reports(context: &reclaim::Context, options: &Options) -> (UsageReport, AuditReport) {
    let inventory = skills::inventory_with(context, &options.skills);
    let mut notes = Vec::new();
    let listed = listed(context, options, &mut notes);
    let sources = scan::sources(context);
    let scanned = scan::scan(&sources, options.state_dir.as_deref(), options.workers);
    notes.extend(scanned.notes.iter().cloned());
    let mut names: Vec<String> = inventory.mcp.iter().map(|s| s.name.clone()).collect();
    names.extend(listed.keys().cloned());
    names.extend(usage::observed_servers(&scanned));
    let mut kept = BTreeSet::new();
    names.retain(|name| kept.insert(names::norm(name)));
    let divisor = options.skills.divisor.max(1);
    let plain = names::Servers::new(&names, &BTreeMap::new());
    let definitions = usage::definitions(&listed, &scanned, &plain, &names, divisor);
    let tools: BTreeMap<String, Vec<String>> = listed
        .iter()
        .map(|(server, l)| {
            (
                server.clone(),
                l.tools.iter().map(|t| t.name.clone()).collect(),
            )
        })
        .collect();
    let servers = names::Servers::new(&names, &tools);
    let audit_inputs = audit::Inputs {
        context,
        inventory: &inventory,
        definitions: &definitions,
        path: options.path.as_deref(),
        divisor,
        proc_root: &options.skills.proc_root,
    };
    let audit = audit::audit(&audit_inputs, Vec::new());
    let usage = usage::report(
        &usage::Inputs {
            inventory: &inventory,
            scanned: &scanned,
            definitions: &definitions,
            servers: &servers,
            always_on: audit.totals.always_on.clone(),
            now: context.now,
            divisor,
        },
        notes,
    );
    (usage, audit)
}
