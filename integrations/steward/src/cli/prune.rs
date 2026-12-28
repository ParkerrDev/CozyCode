//! `steward prune ...`: the proposals, and the person's decisions on them.

use super::{Parsed, no_more, parse, print_json};
use crate::out;
use anyhow::{Context as _, Result, bail};
use std::io::IsTerminal as _;
use steward::config::Config;
use steward::paths::Paths;
use steward::prune::config::PruneConfig;
use steward::prune::db::{By, Db, Filter, Status};
use steward::prune::places::{Places, now};
use steward::prune::{agent, apply, learn, registry, scan, view};

/// Growth of open bytes in one scan that is worth a notification.
const NOTIFY_GROWTH: u64 = 1024 * 1024 * 1024;
/// Items `show` lists.
const SHOW_ITEMS: usize = 10_000;

/// Where prune is, what it is set to, and its database.
pub(super) struct Prune {
    pub places: Places,
    pub config: PruneConfig,
    pub db: Db,
    pub now: i64,
}

pub(super) fn open() -> Result<Prune> {
    let paths = Paths::from_process()?;
    let config = Config::load(&paths.config_file())?.prune;
    let places = Places::from_process()?;
    let db = Db::open(&places.prune_db())?;
    Ok(Prune {
        places,
        config,
        db,
        now: now(),
    })
}

fn json<T: serde::Serialize>(value: &T) -> Result<()> {
    print_json(&serde_json::to_value(value)?)
}

fn human(bytes: u64) -> String {
    sweep::human(bytes)
}

/// `steward prune ...`.
pub fn run(args: &[String]) -> Result<()> {
    let (command, rest) = args
        .split_first()
        .map_or(("help", [].as_slice()), |(c, r)| (c.as_str(), r));
    match command {
        "scan" => scan_command(rest),
        "list" => list(rest),
        "show" => show(rest),
        "approve" => approve(rest),
        "deny" => deny(rest),
        "keep" => keep(rest),
        "exclude" => exclude(rest, true),
        "include" => exclude(rest, false),
        "note" => note(rest),
        "apply" => apply_command(rest),
        "undo" => undo(rest),
        "history" => history(rest),
        "prefs" => prefs(rest),
        "agent" => agent_command(rest),
        "panel" => panel(rest),
        "sources" => sources(rest),
        "help" => Ok(out::text(super::HELP)?),
        other => bail!("unknown prune command {other:?}. Try: steward help"),
    }
}

fn notify(grew: u64, open: u64) {
    let dirs: Vec<std::path::PathBuf> =
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect();
    let Some(program) = sweep::host::find_in(&dirs, "notify-send") else {
        return;
    };
    let body = format!(
        "{} more could be freed since the last scan, {} in all. Review: steward prune list",
        human(grew),
        human(open)
    );
    let mut command = std::process::Command::new(program);
    command.args(["--app-name=steward", "Prune", &body]);
    // A notification that cannot be shown changes nothing.
    let _ = sweep::host::run_bounded(&mut command, std::time::Duration::from_secs(10));
}

/// `steward prune scan [--source S]... [--json] [--notify]`.
fn scan_command(args: &[String]) -> Result<()> {
    let parsed = parse(args, &["--json", "--notify"], &["--source"])?;
    no_more(&parsed, "prune scan")?;
    let mut prune = open()?;
    let sources = parsed.all("--source");
    let report = scan::scan(
        &prune.places,
        &prune.config,
        &mut prune.db,
        &sources,
        prune.now,
    )?;
    let grew = report
        .open_bytes_after
        .saturating_sub(report.open_bytes_before);
    if parsed.flag("--notify") && grew > NOTIFY_GROWTH {
        notify(grew, report.open_bytes_after);
    }
    if parsed.flag("--json") {
        return json(&report);
    }
    for source in &report.sources {
        let mut line = format!(
            "{:<24} {:>5} found {:>10}  {:>6} ms",
            source.source,
            source.candidates,
            human(source.bytes),
            source.took_ms
        );
        if source.over_budget {
            line.push_str("  over its budget");
        }
        if let Some(error) = &source.error {
            line = format!("{line}  failed: {error}");
        }
        out::line(line)?;
    }
    out::line(format_args!(
        "Open now: {} (was {}), in {} ms. Review: steward prune list",
        human(report.open_bytes_after),
        human(report.open_bytes_before),
        report.took_ms
    ))?;
    Ok(())
}

fn number(parsed: &Parsed, name: &str, default: usize) -> Result<usize> {
    parsed.option(name).map_or(Ok(default), |text| {
        text.parse()
            .with_context(|| format!("{name} wants a number, not {text:?}"))
    })
}

/// `steward prune list [--status S] [--kind K] [--source S] [--json]`.
fn list(args: &[String]) -> Result<()> {
    let options = ["--status", "--kind", "--source", "--limit", "--offset"];
    let parsed = parse(args, &["--json"], &options)?;
    no_more(&parsed, "prune list")?;
    let status = match parsed.option("--status").unwrap_or("open") {
        "all" => None,
        name => Some(Status::parse(name).with_context(|| format!("no status {name:?}"))?),
    };
    let filter = Filter {
        status,
        kind: parsed.option("--kind").map(str::to_owned),
        source: parsed.option("--source").map(str::to_owned),
        offset: number(&parsed, "--offset", 0)?,
        limit: Some(number(&parsed, "--limit", 200)?),
    };
    let prune = open()?;
    let max_items = if parsed.flag("--json") {
        view::PANEL_ITEMS
    } else {
        0
    };
    let page = view::list(&prune.db, &filter, max_items)?;
    if parsed.flag("--json") {
        return json(&page);
    }
    for p in &page.proposals {
        let mut flags = String::new();
        if let Some(priority) = p.priority {
            flags = format!("  agent priority {priority}");
        }
        out::line(format_args!(
            "{:>10}  {:<9} {}  ({} items){flags}\n            {}",
            human(p.bytes),
            p.status.as_str(),
            p.title,
            p.items_total,
            p.id
        ))?;
    }
    out::line(format_args!(
        "{} of {} shown. Details: steward prune show ID",
        page.proposals.len(),
        page.total
    ))?;
    Ok(())
}

fn print_view(p: &view::ProposalView) -> Result<()> {
    out::line(format_args!("{}  ({})", p.title, p.id))?;
    out::line(format_args!(
        "{}, {} {}, risk {:?}, confidence {:?}{}",
        human(p.bytes),
        p.status.as_str(),
        p.kind,
        p.risk,
        p.confidence,
        if p.needs_root { ", needs root" } else { "" }
    ))?;
    if !p.detail.is_empty() {
        out::line(&p.detail)?;
    }
    for fact in &p.evidence {
        out::line(format_args!("  - {}", fact.fact))?;
    }
    for item in &p.items {
        let mark = if item.excluded { "left out" } else { "" };
        out::line(format_args!(
            "  {:>10}  {}  [{}] {mark}",
            human(item.bytes),
            item.label,
            item.key
        ))?;
    }
    for note in &p.notes {
        out::line(format_args!("  note from {}: {}", note.author, note.text))?;
    }
    Ok(())
}

fn one_id<'a>(parsed: &'a Parsed, usage: &str) -> Result<&'a str> {
    match parsed.positional.as_slice() {
        [id] => Ok(id),
        _ => bail!("usage: {usage}"),
    }
}

/// `steward prune show ID [--json]`.
fn show(args: &[String]) -> Result<()> {
    let parsed = parse(args, &["--json"], &[])?;
    let id = one_id(&parsed, "steward prune show ID [--json]")?;
    let shown = view::one(&open()?.db, id, SHOW_ITEMS)?;
    if parsed.flag("--json") {
        return json(&shown);
    }
    print_view(&shown)
}

/// Who an approval or denial is recorded as. `confirmed-agent` is an agent
/// carrying out what the person ticked and then confirmed a second time;
/// an agent never decides by itself, and its own name is refused.
fn who(parsed: &Parsed) -> Result<&str> {
    match parsed.option("--by").unwrap_or("cli") {
        who @ ("cli" | "panel" | "confirmed-agent") => Ok(who),
        other => {
            bail!("--by is cli, panel or confirmed-agent, not {other:?}: agents cannot decide")
        }
    }
}

fn confirmed(question: &str) -> Result<bool> {
    if !std::io::stdin().is_terminal() {
        bail!("approving asks on a terminal; to approve without asking, pass --yes");
    }
    out::ask(question)?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    Ok(answer.trim() == "y")
}

/// `steward prune approve ID [--exclude KEY]... [--yes] [--by panel]`.
fn approve(args: &[String]) -> Result<()> {
    let parsed = parse(args, &["--yes", "--json"], &["--exclude", "--by"])?;
    let id = one_id(
        &parsed,
        "steward prune approve ID [--exclude KEY]... [--yes]",
    )?;
    let by = who(&parsed)?;
    let excluded = parsed.all("--exclude");
    let prune = open()?;
    if !parsed.flag("--yes") {
        print_view(&view::one(&prune.db, id, 50)?)?;
        if !excluded.is_empty() {
            out::line(format_args!("Left out: {}", excluded.join(", ")))?;
        }
        if !confirmed("Approve this? Nothing is taken until `steward prune apply`. Type y: ")? {
            return Ok(out::line("Not approved.")?);
        }
    }
    let by = By {
        who: by,
        now: prune.now,
    };
    prune.db.approve(id, &excluded, by)?;
    let shown = view::one(&prune.db, id, 0)?;
    if parsed.flag("--json") {
        return json(&shown);
    }
    out::line(format_args!(
        "Approved {} ({}). Apply it with: steward prune apply {id}",
        shown.title,
        human(shown.items_bytes)
    ))?;
    Ok(())
}

/// `steward prune deny ID [--note TEXT]`.
fn deny(args: &[String]) -> Result<()> {
    let parsed = parse(args, &[], &["--note", "--by"])?;
    let id = one_id(&parsed, "steward prune deny ID [--note TEXT]")?;
    let by = who(&parsed)?;
    let prune = open()?;
    let by = By {
        who: by,
        now: prune.now,
    };
    prune.db.deny(id, parsed.option("--note"), by)?;
    Ok(out::line(format_args!(
        "Denied {id}. It is offered again only if it grows by half or 90 days pass."
    ))?)
}

/// `steward prune keep ID` and `steward prune keep --path GLOB`.
fn keep(args: &[String]) -> Result<()> {
    let parsed = parse(args, &[], &["--path", "--by"])?;
    let by = who(&parsed)?;
    let prune = open()?;
    let by = By {
        who: by,
        now: prune.now,
    };
    if let Some(pattern) = parsed.option("--path") {
        no_more(&parsed, "prune keep --path GLOB")?;
        prune.db.keep_path(pattern, by)?;
        return Ok(out::line(format_args!(
            "Kept for good: anything matching {pattern} is never offered or taken."
        ))?);
    }
    let id = one_id(
        &parsed,
        "steward prune keep ID, or: steward prune keep --path GLOB",
    )?;
    prune.db.keep(id, by)?;
    Ok(out::line(format_args!(
        "Kept {id} for good: it is never offered again."
    ))?)
}

/// `steward prune exclude ID KEY` and `steward prune include ID KEY`.
fn exclude(args: &[String], out_of_it: bool) -> Result<()> {
    let parsed = parse(args, &[], &["--by"])?;
    let [id, key] = parsed.positional.as_slice() else {
        bail!("usage: steward prune exclude ID KEY, or: steward prune include ID KEY");
    };
    let by = who(&parsed)?;
    let prune = open()?;
    prune.db.set_excluded(
        id,
        key,
        out_of_it,
        By {
            who: by,
            now: prune.now,
        },
    )?;
    let said = if out_of_it { "left out of" } else { "back in" };
    Ok(out::line(format_args!("{key} is {said} {id}."))?)
}

/// `steward prune note ID TEXT`.
fn note(args: &[String]) -> Result<()> {
    let parsed = parse(args, &[], &["--by"])?;
    let Some((id, words)) = parsed.positional.split_first() else {
        bail!("usage: steward prune note ID TEXT");
    };
    let by = who(&parsed)?;
    let prune = open()?;
    let by = By {
        who: by,
        now: prune.now,
    };
    prune.db.note(id, &words.join(" "), None, by)?;
    Ok(out::line(format_args!("Noted on {id}."))?)
}

fn apply_one(prune: &mut Prune, id: &str, by: &str) -> Result<apply::Applied> {
    let keep = prune.db.keep_patterns()?.1;
    let context = prune.places.context(prune.now, &keep)?;
    let (places, config, now) = (&prune.places, &prune.config, prune.now);
    let mut rescan = |db: &Db, source: &str| scan::fresh(places, config, db, source, now);
    let mut run = apply::real_run;
    let mut root = apply::real_root;
    let mut env = apply::Env {
        places,
        context: &context,
        who: by,
        now,
        sessions: sessions::Options {
            state_dir: Some(places.state_dir()),
            ..sessions::Options::default()
        },
        rescan: &mut rescan,
        run: &mut run,
        root: &mut root,
        exe: std::env::current_exe().context("cannot tell where this program is")?,
    };
    Ok(apply::apply(&mut prune.db, id, &mut env)?)
}

fn print_applied(applied: &apply::Applied) -> Result<()> {
    out::line(format_args!(
        "{}: {}, {} freed ({} done, {} refused, {} failed)",
        applied.id,
        applied.status.as_str(),
        human(applied.freed_bytes),
        applied.done,
        applied.refused,
        applied.failed
    ))?;
    for item in applied.items.iter().filter(|item| item.result != "done") {
        out::line(format_args!(
            "  {} {}: {}",
            item.result, item.label, item.message
        ))?;
    }
    for id in &applied.follow_ups {
        out::line(format_args!("  new proposal: {id}"))?;
    }
    Ok(())
}

/// `steward prune apply ID|--approved [--json]`.
fn apply_command(args: &[String]) -> Result<()> {
    let parsed = parse(args, &["--approved", "--json"], &["--by"])?;
    let by = who(&parsed)?;
    let mut prune = open()?;
    let ids: Vec<String> = if parsed.flag("--approved") {
        no_more(&parsed, "prune apply --approved")?;
        let filter = Filter {
            status: Some(Status::Approved),
            ..Filter::default()
        };
        prune.db.list(&filter)?.into_iter().map(|p| p.id).collect()
    } else {
        vec![
            one_id(
                &parsed,
                "steward prune apply ID, or: steward prune apply --approved",
            )?
            .to_owned(),
        ]
    };
    let mut all = Vec::new();
    for id in &ids {
        let applied = apply_one(&mut prune, id, by)?;
        if !parsed.flag("--json") {
            print_applied(&applied)?;
        }
        all.push(applied);
    }
    if parsed.flag("--json") {
        return json(&all);
    }
    if ids.is_empty() {
        out::line("Nothing is approved.")?;
    }
    Ok(())
}

/// `steward prune undo ID`.
fn undo(args: &[String]) -> Result<()> {
    let parsed = parse(args, &["--json"], &[])?;
    let id = one_id(&parsed, "steward prune undo ID")?;
    let prune = open()?;
    let by = By {
        who: "cli",
        now: prune.now,
    };
    let undone = apply::undo(&prune.db, id, &prune.places, by)?;
    if parsed.flag("--json") {
        return json(&undone);
    }
    Ok(out::line(format_args!(
        "Put back {} items of {id} from the Trash.",
        undone.restored
    ))?)
}

/// `steward prune history [--json]`.
fn history(args: &[String]) -> Result<()> {
    let parsed = parse(args, &["--json"], &["--limit", "--offset"])?;
    no_more(&parsed, "prune history")?;
    let prune = open()?;
    let offset = number(&parsed, "--offset", 0)?;
    let decisions = prune
        .db
        .decisions(offset, number(&parsed, "--limit", 100)?)?;
    if parsed.flag("--json") {
        return json(&serde_json::json!({ "offset": offset, "decisions": decisions }));
    }
    for d in &decisions {
        out::line(format_args!(
            "{}  {:<8} by {:<6} {}  {}",
            d.at, d.decision, d.by, d.proposal, d.detail
        ))?;
    }
    Ok(())
}

/// `steward prune prefs [--reset [SOURCE]] [--json]`.
fn prefs(args: &[String]) -> Result<()> {
    let parsed = parse(args, &["--reset", "--json"], &[])?;
    let prune = open()?;
    if parsed.flag("--reset") {
        let source = parsed.positional.first().map(String::as_str);
        let reset = learn::reset(&prune.db, source, prune.now)?;
        return Ok(out::line(format_args!(
            "Forgot what {reset} sources learned; the history is kept."
        ))?);
    }
    no_more(&parsed, "prune prefs")?;
    let learned = learn::all(&prune.db)?;
    if parsed.flag("--json") {
        return json(&serde_json::json!({
            "learned": learned,
            "thresholds": prune.config.thresholds,
        }));
    }
    for l in &learned {
        let factor = format!(
            "{}.{:03}",
            l.factor_permille / 1000,
            l.factor_permille % 1000
        );
        out::line(format_args!(
            "{:<24} {:<14} x{factor}  ({} approved, {} denied of the last {})",
            l.source, l.kind, l.approvals, l.denials, l.decisions
        ))?;
    }
    if learned.is_empty() {
        out::line("Nothing learned yet: no decisions.")?;
    }
    Ok(())
}

/// `steward prune agent [--json]`.
fn agent_command(args: &[String]) -> Result<()> {
    let parsed = parse(args, &["--json"], &[])?;
    no_more(&parsed, "prune agent")?;
    let prune = open()?;
    let config = &prune.config.agent;
    let timeout = std::time::Duration::from_secs(config.timeout_seconds);
    let cap = usize::try_from(config.max_output_kb.saturating_mul(1024)).unwrap_or(usize::MAX);
    let mut runner = |argv: &[String], input: &str| agent::real_runner(argv, input, timeout, cap);
    let stored = agent::run(&prune.db, config, &mut runner, prune.now)?;
    if parsed.flag("--json") {
        return json(&stored);
    }
    Ok(out::line(format_args!(
        "{} ranked {} of {} open proposals and grouped {}. Nothing was approved.",
        stored.agent, stored.notes, stored.sent, stored.groups
    ))?)
}

/// `steward prune panel --json`: from prune.db only.
fn panel(args: &[String]) -> Result<()> {
    let parsed = parse(args, &["--json"], &[])?;
    no_more(&parsed, "prune panel")?;
    let places = Places::from_process()?;
    let path = places.prune_db();
    let panel = match Db::open_existing(&path)? {
        Some(db) => view::panel(&db, now())?,
        None => view::panel(&Db::in_memory()?, now())?,
    };
    if parsed.flag("--json") {
        return json(&panel);
    }
    out::line(format_args!(
        "{} open proposals, {} could be freed; {} approved. Details: steward prune list",
        panel.open_total,
        human(panel.counts.open_bytes),
        panel.approved.len()
    ))?;
    Ok(())
}

/// `steward prune sources [--json]`.
fn sources(args: &[String]) -> Result<()> {
    let parsed = parse(args, &["--json"], &[])?;
    no_more(&parsed, "prune sources")?;
    let prune = open()?;
    let scans = prune.db.scans()?;
    let rows: Vec<serde_json::Value> = registry::names()
        .into_iter()
        .map(|name| {
            let last = scans.iter().find(|scan| scan.source == name);
            serde_json::json!({
                "source": name,
                "enabled": prune.config.enabled(name),
                "last_scan": last.map(|scan| scan.at),
                "took_ms": last.map(|scan| scan.took_ms),
            })
        })
        .collect();
    if parsed.flag("--json") {
        return print_json(&serde_json::Value::Array(rows));
    }
    for row in &rows {
        let on = if row["enabled"] == true { "on" } else { "off" };
        out::line(format_args!(
            "{:<24} {on}",
            row["source"].as_str().unwrap_or_default()
        ))?;
    }
    Ok(())
}
