//! The prune tools: scanning, reading, annotating and suggesting. Nothing
//! here decides.

use super::{Machine, needed, number, page, text};
use crate::prune::db::{By, Db, Filter, Status};
use crate::prune::places::now;
use crate::prune::{learn, registry, scan, view};
use reclaim::{Action, Candidate, Confidence, Evidence, Item, Kind, Risk};
use serde_json::{Value, json};
use std::path::PathBuf;

/// The most paths one suggestion takes.
const MAX_PATHS: usize = 200;
/// The most facts one suggestion gives.
const MAX_FACTS: usize = 20;
/// The longest fact, title or detail, in characters.
const MAX_TEXT: usize = 500;

fn db(machine: &Machine) -> Result<Db, String> {
    Db::open(&machine.places.prune_db()).map_err(|why| why.to_string())
}

fn strings(arguments: &Value, name: &str, max: usize) -> Result<Vec<String>, String> {
    let Some(values) = arguments.get(name) else {
        return Ok(Vec::new());
    };
    let values = values
        .as_array()
        .ok_or_else(|| format!("{name} is a list of text"))?;
    if values.len() > max {
        return Err(format!("{name} takes at most {max}"));
    }
    values
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("{name} is a list of text"))
        })
        .collect()
}

/// `prune_scan`.
pub fn scan(machine: &Machine, arguments: &Value) -> Result<Value, String> {
    let sources = strings(arguments, "sources", 64)?;
    let mut db = db(machine)?;
    let report = scan::scan(&machine.places, &machine.config, &mut db, &sources, now())
        .map_err(|why| why.to_string())?;
    serde_json::to_value(report).map_err(|why| why.to_string())
}

/// `prune_proposals`.
pub fn proposals(machine: &Machine, arguments: &Value) -> Result<Value, String> {
    let (offset, limit) = page(arguments)?;
    let status = match text(arguments, "status") {
        Some(name) => Some(Status::parse(name).ok_or_else(|| format!("no status {name}"))?),
        None => None,
    };
    let filter = Filter {
        status,
        kind: text(arguments, "kind").map(str::to_owned),
        source: text(arguments, "source").map(str::to_owned),
        offset,
        limit: Some(limit),
    };
    let max_items = number(arguments, "max_items", 5, 200)?;
    let max_items = usize::try_from(max_items).unwrap_or(5);
    let listed = view::list(&db(machine)?, &filter, max_items).map_err(|why| why.to_string())?;
    serde_json::to_value(listed).map_err(|why| why.to_string())
}

/// `prune_proposal`.
pub fn proposal(machine: &Machine, arguments: &Value) -> Result<Value, String> {
    let id = needed(arguments, "id")?;
    let max_items = number(arguments, "max_items", 200, 2_000)?;
    let max_items = usize::try_from(max_items).unwrap_or(200);
    let shown = view::one(&db(machine)?, id, max_items).map_err(|why| why.to_string())?;
    serde_json::to_value(shown).map_err(|why| why.to_string())
}

/// `prune_note`: the author is the client.
pub fn note(machine: &Machine, client: &str, arguments: &Value) -> Result<Value, String> {
    let id = needed(arguments, "id")?;
    let note = needed(arguments, "text")?;
    let priority = match number(arguments, "priority", 0, 5)? {
        0 => None,
        n => Some(u8::try_from(n).map_err(|why| why.to_string())?),
    };
    let who = format!("agent:{client}");
    let by = By {
        who: &who,
        now: now(),
    };
    let note_id = db(machine)?
        .note(id, note, priority, by)
        .map_err(|why| why.to_string())?;
    Ok(json!({ "note": note_id, "proposal": id, "author": who }))
}

fn suggested_kind(arguments: &Value) -> Result<Kind, String> {
    let Some(name) = text(arguments, "kind") else {
        return Ok(Kind::File);
    };
    let kind = Kind::parse(name).ok_or_else(|| format!("no kind {name}"))?;
    if matches!(
        kind,
        Kind::System | Kind::Package | Kind::Orphans | Kind::App
    ) {
        return Err(format!(
            "{name} needs a scanner of its own; suggest files instead"
        ));
    }
    Ok(kind)
}

fn risk(arguments: &Value) -> Result<Risk, String> {
    match text(arguments, "risk").unwrap_or("medium") {
        "low" => Ok(Risk::Low),
        "medium" => Ok(Risk::Medium),
        "high" => Ok(Risk::High),
        other => Err(format!("no risk {other}")),
    }
}

/// Each path as an item, if the guard allows it.
fn items(machine: &Machine, db: &Db, paths: &[String]) -> Result<Vec<Item>, String> {
    let context = scan::context(&machine.places, db, now()).map_err(|why| why.to_string())?;
    let mut items = Vec::with_capacity(paths.len());
    for raw in paths {
        let path = PathBuf::from(raw);
        if !path.is_absolute() {
            return Err(format!("{raw} is not an absolute path"));
        }
        context
            .guard
            .allows(&path)
            .map_err(|why| format!("{raw}: {why}"))?;
        let measure = reclaim::size::measure(&path).map_err(|why| format!("{raw}: {why}"))?;
        items.push(Item {
            key: raw.clone(),
            label: raw.clone(),
            bytes: measure.bytes,
            modified: Some(measure.newest_change),
            action: Action::Trash { path },
        });
    }
    Ok(items)
}

fn clipped(text: &str) -> String {
    text.trim().chars().take(MAX_TEXT).collect()
}

/// `prune_suggest`: only Trash, only what the guard allows, never ticked
/// beforehand, and stored open under `agent:<client>`.
pub fn suggest(machine: &Machine, client: &str, arguments: &Value) -> Result<Value, String> {
    let title = clipped(needed(arguments, "title")?);
    let facts = strings(arguments, "evidence", MAX_FACTS)?;
    let paths = strings(arguments, "paths", MAX_PATHS)?;
    let first = paths.first().ok_or("paths is needed")?;
    if title.is_empty() || facts.iter().all(|fact| fact.trim().is_empty()) {
        return Err("a suggestion needs a title and evidence".to_owned());
    }
    let mut db = db(machine)?;
    let items = items(machine, &db, &paths)?;
    let source = format!("agent:{client}");
    let mut evidence = vec![Evidence::fact(format!("Suggested by the agent {client}"))];
    evidence.extend(facts.iter().map(|fact| Evidence::fact(clipped(fact))));
    let id = match paths.len() {
        1 => format!("{source}:{first}"),
        n => format!("{source}:{first}+{}", n.saturating_sub(1)),
    };
    let candidate = Candidate {
        id: id.clone(),
        source: source.clone(),
        kind: suggested_kind(arguments)?,
        title,
        detail: clipped(text(arguments, "detail").unwrap_or_default()),
        bytes: items
            .iter()
            .fold(0_u64, |sum, item| sum.saturating_add(item.bytes)),
        risk: risk(arguments)?,
        confidence: Confidence::Low,
        evidence,
        items,
    };
    db.add(vec![candidate], now())
        .map_err(|why| why.to_string())?;
    let shown = view::one(&db, &id, 50).map_err(|why| why.to_string())?;
    serde_json::to_value(shown).map_err(|why| why.to_string())
}

/// `prune_history`.
pub fn history(machine: &Machine, arguments: &Value) -> Result<Value, String> {
    let (offset, limit) = page(arguments)?;
    let decisions = db(machine)?
        .decisions(offset, limit)
        .map_err(|why| why.to_string())?;
    Ok(json!({ "offset": offset, "decisions": decisions }))
}

/// `prune_prefs`.
pub fn prefs(machine: &Machine) -> Result<Value, String> {
    let db = db(machine)?;
    let learned = learn::all(&db).map_err(|why| why.to_string())?;
    let sources: Vec<Value> = registry::names()
        .into_iter()
        .map(|name| json!({ "source": name, "enabled": machine.config.enabled(name) }))
        .collect();
    Ok(json!({
        "learned": learned,
        "thresholds": machine.config.thresholds,
        "sources": sources,
    }))
}
