//! The tools that look at the machine: the disk, the agents'
//! conversations and workspaces, skills, MCP servers, memory and screen
//! time. Each stores the panel's summary of what it read when it reads the
//! whole of it anyway.

use super::{Machine, needed, number, page, paged, text};
use crate::names::Names;
use crate::prune::db::Db;
use crate::prune::places::now;
use crate::prune::{scan, summary};
use crate::report;
use crate::store::Reader;
use crate::time::{Calendar, Clock as _, SystemClock};
use reclaim::Context;
use serde_json::{Value, json};
use std::path::PathBuf;

fn to_json<T: serde::Serialize>(value: &T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|why| why.to_string())
}

fn context(machine: &Machine) -> Result<(Db, Context), String> {
    let db = Db::open(&machine.places.prune_db()).map_err(|why| why.to_string())?;
    let context = scan::context(&machine.places, &db, now()).map_err(|why| why.to_string())?;
    Ok((db, context))
}

fn options(machine: &Machine) -> sessions::Options {
    sessions::Options {
        state_dir: Some(machine.places.state_dir()),
        ..sessions::Options::default()
    }
}

/// Keeps a summary; a panel showing an older one is no worse.
fn keep_summary(db: &Db, name: &str, value: &Value) {
    let _ = db.set_summary(name, value, now());
}

fn usize_of(n: u64) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

fn disk_report(machine: &Machine, arguments: &Value) -> Result<Value, String> {
    let path = text(arguments, "path").map_or_else(|| machine.places.home.clone(), PathBuf::from);
    let mut options = disk::ReportOptions::new(&path);
    options.depth = usize_of(number(arguments, "depth", 1, 4)?);
    options.top = usize_of(number(arguments, "top", 20, 100)?.max(1));
    options.timeout_seconds = machine.config.budget_seconds;
    let report = disk::report(&options).map_err(|why| why.to_string())?;
    if path == machine.places.home {
        let (db, _) = context(machine)?;
        keep_summary(&db, "disk", &summary::disk_json(&report));
    }
    to_json(&report)
}

fn disk_inspect(arguments: &Value) -> Result<Value, String> {
    let path = PathBuf::from(needed(arguments, "path")?);
    let depth = usize_of(number(arguments, "depth", 1, 4)?);
    to_json(&disk::inspect(&path, depth).map_err(|why| why.to_string())?)
}

fn conversations(machine: &Machine, arguments: &Value) -> Result<Value, String> {
    let (offset, limit) = page(arguments)?;
    let mut filter_args = arguments.clone();
    if let Some(map) = filter_args.as_object_mut() {
        map.remove("offset");
        map.remove("limit");
    }
    let filter: sessions::Filter =
        serde_json::from_value(filter_args).map_err(|why| format!("a filter: {why}"))?;
    let (db, context) = context(machine)?;
    let options = options(machine);
    let all = sessions::conversations(&context, &options);
    let fresh = summary::agents_json(&all.conversations, context.now);
    keep_summary(&db, "agents", &summary::with_stored_harness(&db, fresh));
    let chosen = sessions::apply(all.conversations, &filter, context.now);
    let mut out = paged(&chosen, (offset, limit), "conversations");
    if let Some(map) = out.as_object_mut() {
        map.insert("notes".into(), json!(all.notes));
    }
    Ok(out)
}

fn harness_reports(
    machine: &Machine,
) -> Result<(harness::UsageReport, harness::AuditReport), String> {
    let (db, context) = context(machine)?;
    let options = summary::harness_options(&machine.places);
    let (usage, audit) = harness::reports(&context, &options);
    let _ = summary::store_harness(&db, &usage, &audit, now());
    Ok((usage, audit))
}

fn agent_usage(machine: &Machine, arguments: &Value) -> Result<Value, String> {
    let section = text(arguments, "section").unwrap_or("summary");
    let page = page(arguments)?;
    let (usage, _) = harness_reports(machine)?;
    match section {
        "summary" => Ok(json!({
            "schema": usage.schema,
            "generated_at": usage.generated_at,
            "divisor": usage.divisor,
            "totals": usage.totals,
            "notes": usage.notes,
        })),
        "mcp" => Ok(paged(&usage.mcp, page, "mcp")),
        "skills" => Ok(paged(&usage.skills, page, "skills")),
        "harnesses" => Ok(json!({ "harnesses": usage.harnesses })),
        other => Err(format!(
            "no section {other}: summary, mcp, skills or harnesses"
        )),
    }
}

fn agent_audit(machine: &Machine, arguments: &Value) -> Result<Value, String> {
    let section = text(arguments, "section").unwrap_or("all");
    let (_, audit) = harness_reports(machine)?;
    match section {
        "all" => to_json(&audit),
        "summary" => Ok(json!({
            "schema": audit.schema,
            "generated_at": audit.generated_at,
            "divisor": audit.divisor,
            "shared_instructions": audit.shared_instructions,
            "totals": audit.totals,
            "drift": audit.drift,
            "notes": audit.notes,
        })),
        "harnesses" => Ok(json!({ "harnesses": audit.harnesses })),
        other => Err(format!("no section {other}: summary, harnesses or all")),
    }
}

fn merge(machine: &Machine, arguments: &Value) -> Result<Value, String> {
    let key = needed(arguments, "cluster")?;
    let (mut db, context) = context(machine)?;
    let options = options(machine);
    let cluster = sessions::clusters(&context, &options)
        .into_iter()
        .find(|cluster| cluster.newest().is_some_and(|member| member.key == key))
        .ok_or_else(|| format!("no cluster {key}: conversation_clusters lists them"))?;
    let members: Vec<sessions::Conversation> = cluster
        .members
        .iter()
        .filter_map(|member| sessions::find(&context, &options, &member.key))
        .collect();
    let digest = sessions::merge(&members, &machine.places.conversations())
        .map_err(|why| why.to_string())?;
    let id = format!("sessions.similar:{key}");
    let fresh = scan::fresh(
        &machine.places,
        &machine.config,
        &db,
        "sessions.similar",
        now(),
    )
    .map_err(|why| why.to_string())?;
    let found: Vec<reclaim::Candidate> = fresh
        .candidates
        .into_iter()
        .filter(|c| c.id == id)
        .collect();
    let proposal = if found.is_empty() { None } else { Some(id) };
    db.add(found, now()).map_err(|why| why.to_string())?;
    Ok(json!({ "digest": digest, "proposal": proposal }))
}

fn skills(machine: &Machine, arguments: &Value, mcp: bool) -> Result<Value, String> {
    let (db, context) = context(machine)?;
    let inventory = skills::inventory(&context);
    keep_summary(&db, "skills", &summary::skills_json(&inventory));
    if mcp {
        return Ok(paged(&inventory.mcp, page(arguments)?, "mcp_servers"));
    }
    let mut out = paged(&inventory.skills, page(arguments)?, "skills");
    if let Some(map) = out.as_object_mut() {
        map.insert("generated_at".into(), json!(inventory.generated_at));
        map.insert("totals".into(), to_json(&inventory.totals)?);
        map.insert("plugins".into(), to_json(&inventory.plugins)?);
        map.insert("running".into(), to_json(&inventory.running)?);
        map.insert("attention".into(), to_json(&inventory.attention)?);
        map.insert("notes".into(), to_json(&inventory.notes)?);
    }
    Ok(out)
}

fn memory(machine: &Machine, arguments: &Value) -> Result<Value, String> {
    let limit = usize_of(number(arguments, "limit", 20, 100)?.max(1));
    let report = sweep::memory(limit, now()).map_err(|why| why.to_string())?;
    let (db, _) = context(machine)?;
    keep_summary(&db, "memory", &summary::memory_json(&report));
    to_json(&report)
}

/// Screen time, read from steward's own database, which is only read.
///
/// # Errors
/// When nothing is recorded yet or the database cannot be read.
pub fn screen_time(machine: &Machine, arguments: &Value) -> Result<Value, String> {
    let reader = Reader::open(&machine.places.steward_db()).map_err(|why| why.to_string())?;
    let calendar = Calendar::system();
    let at = SystemClock.now();
    let names = Names::installed();
    let days = u32::try_from(number(arguments, "days", 7, 3_650)?.max(1)).unwrap_or(7);
    let failed = |why: crate::store::StoreError| why.to_string();
    match text(arguments, "range").unwrap_or("today") {
        "today" => Ok(report::today(&reader, &calendar, at)
            .map_err(failed)?
            .to_json(&names)),
        "week" => Ok(report::week(&reader, &calendar, at)
            .map_err(failed)?
            .to_json()),
        "apps" => Ok(report::apps(&reader, &calendar, at, days)
            .map_err(failed)?
            .to_json(&names)),
        other => Err(format!("no range {other}: today, week or apps")),
    }
}

/// The tool `name`.
///
/// # Errors
/// When the tool fails or there is no such tool.
pub fn call(machine: &Machine, name: &str, arguments: &Value) -> Result<Value, String> {
    match name {
        "disk_report" => disk_report(machine, arguments),
        "disk_inspect" => disk_inspect(arguments),
        "conversations" => conversations(machine, arguments),
        "conversation_clusters" => {
            let (_, context) = context(machine)?;
            let clusters = sessions::clusters(&context, &options(machine));
            Ok(paged(&clusters, page(arguments)?, "clusters"))
        }
        "conversation_merge" => merge(machine, arguments),
        "workspaces" => {
            let (_, context) = context(machine)?;
            let workspaces = sessions::workspaces(&context, &options(machine));
            Ok(paged(&workspaces, page(arguments)?, "workspaces"))
        }
        "skills_inventory" => skills(machine, arguments, false),
        "mcp_servers" => skills(machine, arguments, true),
        "agent_usage" => agent_usage(machine, arguments),
        "agent_audit" => agent_audit(machine, arguments),
        "memory" => memory(machine, arguments),
        "screen_time" => screen_time(machine, arguments),
        other => Err(format!("no tool {other}")),
    }
}
