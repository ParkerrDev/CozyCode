//! `steward disk`, `agents`, `sessions`, `memory` and `maintain`: what
//! the machine holds, read with the same crates the scanners use.

use super::prune::{Prune, open};
use super::{Parsed, no_more, parse, print_json};
use crate::out;
use anyhow::{Context as _, Result, bail};
use serde_json::{Value, json};
use std::io::IsTerminal as _;
use std::path::PathBuf;
use steward::prune::mcp::Tools as _;
use steward::prune::mcp::tools::{Machine, paged};
use steward::prune::{apply, scan, summary};

fn human(bytes: u64) -> String {
    sweep::human(bytes)
}

fn json<T: serde::Serialize>(value: &T) -> Result<()> {
    print_json(&serde_json::to_value(value)?)
}

fn depth(parsed: &Parsed, default: usize) -> Result<usize> {
    parsed.option("--depth").map_or(Ok(default), |text| {
        text.parse::<usize>()
            .ok()
            .filter(|depth| *depth <= 6)
            .with_context(|| format!("--depth wants a number from 0 to 6, not {text:?}"))
    })
}

fn context(prune: &Prune) -> Result<reclaim::Context> {
    Ok(scan::context(&prune.places, &prune.db, prune.now)?)
}

fn options(prune: &Prune) -> sessions::Options {
    sessions::Options {
        state_dir: Some(prune.places.state_dir()),
        ..sessions::Options::default()
    }
}

fn print_node(node: &disk::Node) -> Result<()> {
    for child in &node.children {
        out::line(format_args!(
            "{:>10}  {}",
            human(child.bytes),
            child.path.display()
        ))?;
    }
    Ok(())
}

/// `steward disk report [PATH] [--depth N] [--json]` and
/// `steward disk inspect PATH [--depth N] [--json]`.
pub fn disk(args: &[String]) -> Result<()> {
    let (command, rest) = args
        .split_first()
        .map_or(("", [].as_slice()), |(c, r)| (c.as_str(), r));
    let parsed = parse(rest, &["--json"], &["--depth", "--top"])?;
    let path = parsed.positional.first().map(PathBuf::from);
    if parsed.positional.len() > 1 {
        bail!("usage: steward disk report [PATH] | steward disk inspect PATH");
    }
    let node = match command {
        "report" => {
            let prune = open()?;
            let root = path.unwrap_or_else(|| prune.places.home.clone());
            let mut options = disk::ReportOptions::new(&root);
            options.depth = depth(&parsed, 1)?;
            options.timeout_seconds = prune.config.budget_seconds;
            if let Some(top) = parsed.option("--top") {
                options.top = top
                    .parse()
                    .with_context(|| format!("--top wants a number, not {top:?}"))?;
            }
            let report = disk::report(&options)?;
            if root == prune.places.home {
                prune
                    .db
                    .set_summary("disk", &summary::disk_json(&report), prune.now)?;
            }
            if parsed.flag("--json") {
                return json(&report);
            }
            report.tree
        }
        "inspect" => {
            let path = path.context("usage: steward disk inspect PATH")?;
            let node = disk::inspect(&path, depth(&parsed, 1)?)?;
            if parsed.flag("--json") {
                return json(&node);
            }
            node
        }
        _ => bail!("usage: steward disk report [PATH] | steward disk inspect PATH"),
    };
    out::line(format_args!(
        "{:>10}  {}",
        human(node.bytes),
        node.path.display()
    ))?;
    print_node(&node)
}

fn filter(parsed: &Parsed) -> Result<sessions::Filter> {
    let mut filter = serde_json::Map::new();
    let names = [
        ("--tool", "tool"),
        ("--project", "project"),
        ("--sort", "sort"),
    ];
    for (option, key) in names {
        if let Some(value) = parsed.option(option) {
            filter.insert(key.into(), json!(value));
        }
    }
    let numbers = [
        ("--min-idle-days", "min_idle_days"),
        ("--min-context", "min_context"),
        ("--min-bytes", "min_bytes"),
        ("--limit", "limit"),
    ];
    for (option, key) in numbers {
        if let Some(value) = parsed.option(option) {
            let n: u64 = value
                .parse()
                .with_context(|| format!("{option} wants a number"))?;
            filter.insert(key.into(), json!(n));
        }
    }
    filter.insert("top_level_only".into(), json!(parsed.flag("--top-level")));
    serde_json::from_value(Value::Object(filter)).context("a filter")
}

fn conversations(parsed: &Parsed, prune: &Prune) -> Result<()> {
    let context = context(prune)?;
    let all = sessions::conversations(&context, &options(prune));
    let fresh = summary::agents_json(&all.conversations, prune.now);
    prune.db.set_summary(
        "agents",
        &summary::with_stored_harness(&prune.db, fresh),
        prune.now,
    )?;
    let chosen = sessions::apply(all.conversations, &filter(parsed)?, prune.now);
    if parsed.flag("--json") {
        let mut out = paged(&chosen, (0, usize::MAX), "conversations");
        if let Some(map) = out.as_object_mut() {
            map.insert("notes".into(), json!(all.notes));
        }
        return print_json(&out);
    }
    for c in &chosen {
        out::line(format_args!(
            "{:>10}  {:<12} {:>8} tokens  {}  [{}]",
            human(c.bytes),
            c.tool.label(),
            c.context.tokens,
            c.title,
            c.key()
        ))?;
    }
    Ok(())
}

fn listed<T: serde::Serialize>(
    parsed: &Parsed,
    all: &[T],
    key: &str,
    line: impl Fn(&T) -> String,
) -> Result<()> {
    if parsed.flag("--json") {
        return print_json(&paged(all, (0, usize::MAX), key));
    }
    for one in all {
        out::line(line(one))?;
    }
    Ok(())
}

fn skills_view(parsed: &Parsed, prune: &Prune, mcp: bool) -> Result<()> {
    let inventory = skills::inventory(&context(prune)?);
    prune
        .db
        .set_summary("skills", &summary::skills_json(&inventory), prune.now)?;
    if mcp {
        return listed(parsed, &inventory.mcp, "mcp_servers", |server| {
            serde_json::to_string(server).unwrap_or_default()
        });
    }
    if parsed.flag("--json") {
        return json(&inventory);
    }
    for total in &inventory.totals {
        out::line(format_args!(
            "{:<12} {:>4} skills, {:>4} loaded, {:>3} MCP servers, {:>6} tokens a turn",
            format!("{:?}", total.agent),
            total.skills,
            total.loaded,
            total.mcp_servers,
            total.tokens_per_turn
        ))?;
    }
    Ok(())
}

fn harness_reports(prune: &Prune) -> Result<(harness::UsageReport, harness::AuditReport)> {
    let context = context(prune)?;
    let options = summary::harness_options(&prune.places);
    let (usage, audit) = harness::reports(&context, &options);
    summary::store_harness(&prune.db, &usage, &audit, prune.now)?;
    Ok((usage, audit))
}

fn usage_view(parsed: &Parsed, prune: &Prune) -> Result<()> {
    let (usage, _) = harness_reports(prune)?;
    if parsed.flag("--json") {
        return json(&usage);
    }
    let totals = &usage.totals;
    out::line(format_args!(
        "MCP calls {} in 7 days, {} in 30, {} in all; {} of {} servers used in 30 days",
        totals.mcp_calls.d7,
        totals.mcp_calls.d30,
        totals.mcp_calls.all,
        totals.mcp_servers_used.d30,
        totals.mcp_servers
    ))?;
    out::line(format_args!(
        "skill uses {} in 7 days, {} in 30, {} in all; {} of {} skills used in 30 days",
        totals.skill_invocations.d7,
        totals.skill_invocations.d30,
        totals.skill_invocations.all,
        totals.skills_used.d30,
        totals.skills
    ))?;
    for server in &usage.mcp {
        out::line(format_args!(
            "{:>7} calls 30d {:>7} all {:>10} result tokens 30d {:>8} defs  mcp {}",
            server.usage.calls.d30,
            server.usage.calls.all,
            server.usage.result_tokens.d30,
            server.definitions.tokens,
            server.server
        ))?;
    }
    for skill in &usage.skills {
        out::line(format_args!(
            "{:>7} uses 30d {:>7} all {:>8} body tokens  skill {}",
            skill.invocations.total.d30,
            skill.invocations.total.all,
            skill.cost.body_tokens,
            skill.skill
        ))?;
    }
    Ok(())
}

fn audit_view(parsed: &Parsed, prune: &Prune) -> Result<()> {
    let (_, audit) = harness_reports(prune)?;
    if parsed.flag("--json") {
        return json(&audit);
    }
    for setup in &audit.harnesses {
        out::line(format_args!(
            "{:<12} {:<9} {:>3} MCP servers {:>4} skills {:>8} tokens a turn  {}",
            setup.label,
            if setup.installed {
                "installed"
            } else {
                "missing"
            },
            setup.mcp_servers.len(),
            setup.skills.len(),
            setup.always_on.total,
            setup
                .binary
                .as_deref()
                .map(|path| path.display().to_string())
                .unwrap_or_default()
        ))?;
    }
    for drift in &audit.drift {
        out::line(format_args!(
            "drift {}",
            serde_json::to_string(drift).unwrap_or_default()
        ))?;
    }
    Ok(())
}

/// `steward agents conversations|clusters|workspaces|skills|mcp|usage|audit [--json]`.
pub fn agents(args: &[String]) -> Result<()> {
    let (command, rest) = args
        .split_first()
        .map_or(("", [].as_slice()), |(c, r)| (c.as_str(), r));
    let wanted = [
        "--tool",
        "--project",
        "--sort",
        "--min-idle-days",
        "--min-context",
        "--min-bytes",
        "--limit",
    ];
    let parsed = parse(rest, &["--json", "--top-level"], &wanted)?;
    no_more(&parsed, "agents")?;
    let prune = open()?;
    match command {
        "conversations" => conversations(&parsed, &prune),
        "clusters" => {
            let clusters = sessions::clusters(&context(&prune)?, &options(&prune));
            listed(&parsed, &clusters, "clusters", |c| {
                format!(
                    "{:>10}  {} conversations in {}  [{}]",
                    human(c.bytes),
                    c.members.len(),
                    c.project,
                    c.newest().map(|m| m.key.as_str()).unwrap_or_default()
                )
            })
        }
        "workspaces" => {
            let workspaces = sessions::workspaces(&context(&prune)?, &options(&prune));
            listed(&parsed, &workspaces, "workspaces", |w| {
                format!(
                    "{:>10}  {:<12} {}",
                    human(w.bytes),
                    w.agent,
                    w.path.display()
                )
            })
        }
        "skills" => skills_view(&parsed, &prune, false),
        "mcp" => skills_view(&parsed, &prune, true),
        "usage" => usage_view(&parsed, &prune),
        "audit" => audit_view(&parsed, &prune),
        _ => bail!(
            "usage: steward agents conversations|clusters|workspaces|skills|mcp|usage|audit [--json]"
        ),
    }
}

fn confirmed(question: &str, yes: bool) -> Result<bool> {
    if yes {
        return Ok(true);
    }
    if !std::io::stdin().is_terminal() {
        bail!("this asks on a terminal; to go ahead without asking, pass --yes");
    }
    out::ask(question)?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(answer.trim() == "y")
}

/// `steward sessions merge CLUSTER_KEY` and `steward sessions forget TOOL ID`.
pub fn sessions(args: &[String]) -> Result<()> {
    let (command, rest) = args
        .split_first()
        .map_or(("", [].as_slice()), |(c, r)| (c.as_str(), r));
    let parsed = parse(rest, &["--json", "--yes"], &[])?;
    let prune = open()?;
    match (command, parsed.positional.as_slice()) {
        ("merge", [key]) => {
            let mut machine = Machine {
                places: prune.places.clone(),
                config: prune.config.clone(),
            };
            let merged = machine
                .call("cli", "conversation_merge", &json!({ "cluster": key }))
                .map_err(anyhow::Error::msg)?;
            if parsed.flag("--json") {
                return print_json(&merged);
            }
            out::line(format_args!(
                "Digest written: {}",
                merged
                    .get("digest")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
            ))?;
            if let Some(id) = merged.get("proposal").and_then(Value::as_str) {
                out::line(format_args!(
                    "To take the originals away: steward prune show {id}"
                ))?;
            }
            Ok(())
        }
        ("forget", [tool, id]) => {
            let key = format!("{tool}:{id}");
            let found = sessions::find(&context(&prune)?, &options(&prune), &key)
                .with_context(|| format!("no conversation {key}"))?;
            let question = format!(
                "Remove the rows of {} ({}) from its database, keeping a backup? Type y: ",
                found.title, key
            );
            if !confirmed(&question, parsed.flag("--yes"))? {
                return Ok(out::line("Nothing removed.")?);
            }
            let forgotten = sessions::forget(&found, &prune.places.backups())?;
            if parsed.flag("--json") {
                return json(&forgotten);
            }
            Ok(out::line(format_args!(
                "Removed {} rows; backups in {}",
                forgotten.rows,
                prune.places.backups().display()
            ))?)
        }
        _ => bail!("usage: steward sessions merge CLUSTER_KEY | steward sessions forget TOOL ID"),
    }
}

/// `steward memory [--json]`, `memory quit UNIT [--force]`, `memory kill PID [--force]`.
pub fn memory(args: &[String]) -> Result<()> {
    let parsed = parse(args, &["--json", "--force"], &["--limit"])?;
    let force = parsed.flag("--force");
    let said: Value = match parsed.positional.as_slice() {
        [] => {
            let limit = parsed
                .option("--limit")
                .map_or(Ok(20), str::parse)
                .context("--limit wants a number")?;
            let report = sweep::memory(limit, steward::prune::places::now())?;
            if let Ok(prune) = open() {
                prune
                    .db
                    .set_summary("memory", &summary::memory_json(&report), prune.now)?;
            }
            if !parsed.flag("--json") {
                for app in &report.apps {
                    out::line(format_args!("{:>10}  {}", human(app.bytes), app.name))?;
                }
                return Ok(());
            }
            serde_json::to_value(report)?
        }
        [verb, unit] if verb == "quit" => serde_json::to_value(sweep::quit(unit, force)?)?,
        [verb, pid] if verb == "kill" => {
            let pid: u32 = pid
                .parse()
                .with_context(|| format!("{pid:?} is not a process id"))?;
            serde_json::to_value(sweep::kill(pid, force)?)?
        }
        _ => bail!(
            "usage: steward memory [--json] | memory quit UNIT [--force] | memory kill PID [--force]"
        ),
    };
    if parsed.flag("--json") {
        return print_json(&said);
    }
    Ok(out::line(serde_json::to_string(&said)?)?)
}

/// `steward maintain [TASK] [--json]`.
pub fn maintain(args: &[String]) -> Result<()> {
    let parsed = parse(args, &["--json"], &[])?;
    let Some(id) = parsed.positional.first() else {
        if parsed.flag("--json") {
            let tasks: Vec<Value> = sweep::TASKS.iter().map(|t| json!({ "id": t.id, "title": t.title, "description": t.description, "root": t.root })).collect();
            return print_json(&Value::Array(tasks));
        }
        for task in &sweep::TASKS {
            let root = if task.root { "  (asks for root)" } else { "" };
            out::line(format_args!("{:<12} {}{root}", task.id, task.description))?;
        }
        return Ok(());
    };
    let task =
        sweep::task_info(id).with_context(|| format!("no task {id:?}. Try: steward maintain"))?;
    let outcome = if task.root {
        let exe = std::env::current_exe()?.display().to_string();
        let call = [
            "pkexec".to_owned(),
            exe,
            "root".to_owned(),
            task.id.to_owned(),
        ];
        let ran = apply::real_root(&call).map_err(anyhow::Error::msg)?;
        serde_json::from_str::<Value>(ran.stdout.trim()).unwrap_or_else(
            |_| json!([{ "verb": task.id, "ok": false, "message": ran.stderr.trim() }]),
        )
    } else {
        let prune = open()?;
        let host = sweep::RealHost::from_env();
        serde_json::to_value(vec![sweep::run_user_task(id, &context(&prune)?, &host)])?
    };
    if parsed.flag("--json") {
        return print_json(&outcome);
    }
    for one in outcome.as_array().into_iter().flatten() {
        let ok = if one["ok"] == true { "done" } else { "failed" };
        out::line(format_args!(
            "{}: {ok} {}",
            one["verb"].as_str().unwrap_or_default(),
            one["message"].as_str().unwrap_or_default()
        ))?;
    }
    Ok(())
}
