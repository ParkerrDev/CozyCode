//! The commands a person types.

mod look;
mod prune;
mod serve;

use crate::out;
use anyhow::{Context as _, Result, bail};
use std::collections::HashMap;
use std::sync::Arc;
use steward::config::Config;
use steward::daemon;
use steward::doctor::{self, Mark};
use steward::limits::Limits;
use steward::lock::RunLock;
use steward::names::Names;
use steward::note::{Note, Reporter};
use steward::paths::Paths;
use steward::render;
use steward::report::{self, AppsReport, DayReport, MAX_REPORT_DAYS, WeekReport};
use steward::store::DayTotal;
use steward::store::{Reader, StoreError};
use steward::time::{Calendar, Clock as _, Day, Millis, SystemClock};

const HELP: &str = "\
steward: Screen Time for Omarchy

  steward status [--json]     what is going on now
  steward today [--json]      today, by app
  steward week [--json]       the last seven days
  steward apps [--days N]     the apps over the last N days (default 7)
  steward limit APP MINUTES   say when APP passes MINUTES a day
  steward limit APP off       take that limit away
  steward limits              the limits, and today's time against them
  steward doctor              what is set up, and what works
  steward daemon              record (the systemd service runs this)

Prune: what nobody uses, offered to you; only you decide.

  steward prune scan [--source S]... [--json]   look again (every source, or these)
  steward prune list [--status S] [--kind K] [--source S] [--json]
  steward prune show ID [--json]                the evidence and every item
  steward prune approve ID [--exclude KEY]... [--yes] [--by panel]
  steward prune deny ID [--note TEXT]           not now; offered again only if it grows
  steward prune keep ID | --path GLOB           never offer it again
  steward prune exclude ID KEY                  leave one item out (include puts it back)
  steward prune note ID TEXT
  steward prune apply ID | --approved           do what you approved, checked again first
  steward prune undo ID                         put back what went to the Trash
  steward prune history [--json]                every decision
  steward prune prefs [--reset [SOURCE]]        what your decisions taught
  steward prune agent                           ask your agent to rank the open proposals
  steward prune panel --json                    everything a panel shows, from prune.db
  steward prune sources [--json]                every source, and which are on

  steward disk report [PATH] [--depth N] [--json]
  steward disk inspect PATH [--depth N] [--json]
  steward agents conversations [--tool T] [--project P] [--min-idle-days N]
                    [--min-context N] [--min-bytes N] [--sort S] [--limit N] [--json]
  steward agents clusters|workspaces|skills|mcp [--json]
  steward agents usage [--json]               MCP and skill use from every agent's transcripts
  steward agents audit [--json]               every agent harness's setup, and where they drift
  steward sessions merge CLUSTER_KEY           write a digest of similar conversations
  steward sessions forget TOOL ID [--yes]      remove a conversation's rows, with a backup
  steward memory [--json]                      RAM, swap and apps by memory
  steward memory quit UNIT [--force]
  steward memory kill PID [--force]
  steward maintain [TASK]                      the maintenance tasks, or run one
  steward mcp                                  the tools for agents, on stdio
  steward root VERB ARGS... [-- VERB ...]      what pkexec runs; nothing else is root

Every report also takes --json. See README.md for what is recorded.
";

/// Run the command line `args`.
pub fn run(args: &[String]) -> Result<()> {
    let (command, rest) = match args.split_first() {
        Some((command, rest)) => (command.as_str(), rest),
        None => ("help", [].as_slice()),
    };
    match command {
        "daemon" => daemon_command(rest),
        "status" => status(rest),
        "today" => today(rest),
        "week" => week(rest),
        "apps" => apps(rest),
        "limit" => limit(rest),
        "limits" => limits(rest),
        "doctor" => doctor_command(rest),
        "prune" => prune::run(rest),
        "disk" => look::disk(rest),
        "agents" => look::agents(rest),
        "sessions" => look::sessions(rest),
        "memory" => look::memory(rest),
        "maintain" => look::maintain(rest),
        "mcp" => serve::mcp(rest),
        "root" => serve::root(rest),
        "help" | "--help" | "-h" => Ok(out::text(HELP)?),
        "version" | "--version" | "-V" => Ok(out::line(format_args!(
            "steward {}",
            env!("CARGO_PKG_VERSION")
        ))?),
        other => bail!("unknown command {other:?}. Try: steward help"),
    }
}

/// What the command line had after the command's name.
#[derive(Debug, Default)]
struct Parsed {
    flags: Vec<String>,
    /// The last value of each option.
    options: HashMap<String, String>,
    /// Every value of every option, in order, for options given more than once.
    values: Vec<(String, String)>,
    positional: Vec<String>,
}

impl Parsed {
    fn flag(&self, name: &str) -> bool {
        self.flags.iter().any(|flag| flag == name)
    }

    /// The value of the option `name`.
    fn option(&self, name: &str) -> Option<&str> {
        self.options.get(name).map(String::as_str)
    }

    /// Every value given to the option `name`.
    fn all(&self, name: &str) -> Vec<String> {
        self.values
            .iter()
            .filter(|(option, _)| option == name)
            .map(|(_, value)| value.clone())
            .collect()
    }
}

/// Sort `args` into flags, options that take a value, and the rest; anything
/// starting with `--` that is not allowed is an error, so a typo is not
/// silently ignored.
fn parse(args: &[String], flags: &[&str], options: &[&str]) -> Result<Parsed> {
    let mut parsed = Parsed::default();
    let mut wanting: Option<&str> = None;
    for arg in args {
        if let Some(name) = wanting.take() {
            parsed.options.insert(name.to_string(), arg.clone());
            parsed.values.push((name.to_string(), arg.clone()));
        } else if let Some(name) = options.iter().find(|name| **name == arg) {
            wanting = Some(name);
        } else if flags.contains(&arg.as_str()) {
            parsed.flags.push(arg.clone());
        } else if arg.starts_with("--") {
            bail!("unknown option {arg}. Try: steward help");
        } else {
            parsed.positional.push(arg.clone());
        }
    }
    if let Some(name) = wanting {
        bail!("{name} needs a value");
    }
    Ok(parsed)
}

fn no_more(parsed: &Parsed, command: &str) -> Result<()> {
    if parsed.positional.is_empty() {
        Ok(())
    } else {
        bail!("{command} takes no arguments, not {:?}", parsed.positional)
    }
}

/// Where things are, and when it is.
struct Context {
    paths: Paths,
    calendar: Calendar,
    now: Millis,
}

fn context() -> Result<Context> {
    Ok(Context {
        paths: Paths::from_process()?,
        calendar: Calendar::system(),
        now: SystemClock.now(),
    })
}

/// The database, or none if the daemon has not made one yet.
fn reader(context: &Context) -> Result<Option<Reader>> {
    match Reader::open(&context.paths.database()) {
        Ok(reader) => Ok(Some(reader)),
        Err(StoreError::Missing(_)) => Ok(None),
        Err(other) => Err(other.into()),
    }
}

/// Tell a person who has nothing to see yet why, and what to do.
fn hint_if_empty(context: &Context, missing: bool) -> Result<()> {
    if missing && !RunLock::is_held(&context.paths.lock_file()) {
        out::note(
            "steward: nothing is recorded yet, and the daemon is not running. Start it with: systemctl --user enable --now steward",
        )?;
    }
    Ok(())
}

fn print_json(value: &serde_json::Value) -> Result<()> {
    Ok(out::line(serde_json::to_string(value)?)?)
}

/// Where the daemon's notes go: standard error, which is the journal when
/// systemd runs it.
struct Journal;

impl Reporter for Journal {
    fn note(&self, note: &Note) {
        // Nowhere else to say it if this cannot be.
        let _ = out::note(format_args!("steward: {note}"));
    }
}

/// `steward daemon`.
fn daemon_command(args: &[String]) -> Result<()> {
    no_more(&parse(args, &[], &[])?, "daemon")?;
    let paths = Paths::from_process()?;
    let config = Config::load(&paths.config_file())?;
    let reporter: Arc<dyn Reporter> = Arc::new(Journal);
    Ok(daemon::run(&paths, &config, &reporter)?)
}

/// `steward status`.
fn status(args: &[String]) -> Result<()> {
    let parsed = parse(args, &["--json"], &[])?;
    no_more(&parsed, "status")?;
    let context = context()?;
    let status = report::current_status(
        &context.paths,
        &context.calendar,
        context.now,
        Names::installed,
    )?;
    if parsed.flag("--json") {
        return Ok(out::line(status.to_json())?);
    }
    Ok(out::text(&render::status(&status, &Names::installed()))?)
}

/// `steward today`.
fn today(args: &[String]) -> Result<()> {
    let parsed = parse(args, &["--json"], &[])?;
    no_more(&parsed, "today")?;
    let context = context()?;
    let reader = reader(&context)?;
    let report = match &reader {
        Some(reader) => report::today(reader, &context.calendar, context.now)?,
        None => DayReport {
            day: context.calendar.day_of(context.now),
            millis: 0,
            apps: Vec::new(),
        },
    };
    let names = Names::installed();
    if parsed.flag("--json") {
        return print_json(&report.to_json(&names));
    }
    out::text(&render::today(&report, &names))?;
    hint_if_empty(&context, reader.is_none())
}

/// `steward week`.
fn week(args: &[String]) -> Result<()> {
    let parsed = parse(args, &["--json"], &[])?;
    no_more(&parsed, "week")?;
    let context = context()?;
    let reader = reader(&context)?;
    let report = match &reader {
        Some(reader) => report::week(reader, &context.calendar, context.now)?,
        None => empty_week(&context),
    };
    if parsed.flag("--json") {
        return print_json(&report.to_json());
    }
    let today = context.calendar.day_of(context.now);
    out::text(&render::week(&report, today))?;
    hint_if_empty(&context, reader.is_none())
}

fn empty_week(context: &Context) -> WeekReport {
    let last: Day = context.calendar.day_of(context.now);
    let days = (0..report::WEEK_DAYS)
        .rev()
        .map(|back| DayTotal {
            day: last.minus_days(back),
            millis: 0,
        })
        .collect();
    WeekReport { days }
}

/// `steward apps`.
fn apps(args: &[String]) -> Result<()> {
    let parsed = parse(args, &["--json"], &["--days"])?;
    no_more(&parsed, "apps")?;
    let days: u32 = match parsed.options.get("--days") {
        Some(text) => text
            .parse()
            .ok()
            .filter(|days| (1..=MAX_REPORT_DAYS).contains(days))
            .with_context(|| {
                format!("--days wants a number from 1 to {MAX_REPORT_DAYS}, not {text:?}")
            })?,
        None => 7,
    };
    let context = context()?;
    let reader = reader(&context)?;
    let report = apps_report(reader.as_ref(), &context, days)?;
    let names = Names::installed();
    if parsed.flag("--json") {
        return print_json(&report.to_json(&names));
    }
    out::text(&render::apps(&report, &names))?;
    hint_if_empty(&context, reader.is_none())
}

/// The apps over `days` days, or an empty report if nothing is recorded yet.
fn apps_report(reader: Option<&Reader>, context: &Context, days: u32) -> Result<AppsReport> {
    if let Some(reader) = reader {
        return Ok(report::apps(reader, &context.calendar, context.now, days)?);
    }
    let to = context.calendar.day_of(context.now);
    Ok(AppsReport {
        from: to.minus_days(days.saturating_sub(1)),
        to,
        days,
        millis: 0,
        apps: Vec::new(),
    })
}

/// `steward limit APP MINUTES` and `steward limit APP off`.
fn limit(args: &[String]) -> Result<()> {
    let parsed = parse(args, &[], &[])?;
    let [app, value] = parsed.positional.as_slice() else {
        bail!("usage: steward limit APP MINUTES, or: steward limit APP off");
    };
    let context = context()?;
    let path = context.paths.limits_file();
    let mut limits = Limits::load(&path)?;
    if value == "off" {
        if limits.remove(app) {
            limits.save(&path)?;
            out::line(format_args!("No limit for {app} any more."))?;
        } else {
            out::line(format_args!("{app} had no limit."))?;
        }
        return Ok(());
    }
    let minutes: u32 = value
        .parse()
        .with_context(|| format!("{value:?} is not a number of minutes"))?;
    limits.set(app, minutes)?;
    limits.save(&path)?;
    let allowed = render::duration(u64::from(minutes).saturating_mul(60));
    out::line(format_args!("Limit for {app}: {allowed} a day."))?;
    if !RunLock::is_held(&context.paths.lock_file()) {
        out::note(
            "steward: the daemon is not running, so no limit is announced until it is. Start it with: systemctl --user enable --now steward",
        )?;
    }
    Ok(())
}

/// `steward limits`.
fn limits(args: &[String]) -> Result<()> {
    no_more(&parse(args, &[], &[])?, "limits")?;
    let context = context()?;
    let limits = Limits::load(&context.paths.limits_file())?;
    let today = match reader(&context)? {
        Some(reader) => report::today(&reader, &context.calendar, context.now)?.apps,
        None => Vec::new(),
    };
    Ok(out::text(&render::limits(
        &limits,
        &today,
        &Names::installed(),
    ))?)
}

/// `steward doctor`.
fn doctor_command(args: &[String]) -> Result<()> {
    no_more(&parse(args, &[], &[])?, "doctor")?;
    let context = context()?;
    let checks = doctor::diagnose(&context.paths, context.now);
    for check in &checks {
        let mark = match check.mark {
            Mark::Good => "x",
            Mark::Problem => " ",
            Mark::Optional => "-",
        };
        out::line(format_args!("[{mark}] {}", check.text))?;
    }
    let problems = checks
        .iter()
        .filter(|check| check.mark == Mark::Problem)
        .count();
    if problems > 0 {
        bail!("{problems} thing(s) to fix");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_string()).collect()
    }

    #[test]
    fn flags_options_and_the_rest_are_told_apart() {
        let parsed = parse(
            &args(&["--json", "x", "--days", "30", "y"]),
            &["--json"],
            &["--days"],
        )
        .unwrap();
        assert!(parsed.flag("--json"));
        assert!(!parsed.flag("--days"));
        assert_eq!(parsed.options.get("--days").map(String::as_str), Some("30"));
        assert_eq!(parsed.positional, ["x", "y"]);
    }

    #[test]
    fn an_option_given_more_than_once_keeps_every_value() {
        let parsed = parse(
            &args(&["--exclude", "a", "x", "--exclude", "b"]),
            &[],
            &["--exclude"],
        )
        .unwrap();
        assert_eq!(parsed.all("--exclude"), ["a", "b"]);
        assert_eq!(parsed.option("--exclude"), Some("b"));
        assert_eq!(parsed.positional, ["x"]);
    }

    #[test]
    fn a_misspelt_option_is_an_error_and_so_is_one_with_no_value() {
        let error = parse(&args(&["--jsno"]), &["--json"], &[]).unwrap_err();
        assert!(
            error.to_string().contains("unknown option --jsno"),
            "{error}"
        );
        let error = parse(&args(&["--days"]), &[], &["--days"]).unwrap_err();
        assert_eq!(error.to_string(), "--days needs a value");
    }

    #[test]
    fn a_command_that_takes_no_arguments_says_so() {
        let parsed = parse(&args(&["extra"]), &[], &[]).unwrap();
        let error = no_more(&parsed, "today").unwrap_err();
        assert!(
            error.to_string().contains("today takes no arguments"),
            "{error}"
        );
        no_more(&Parsed::default(), "today").unwrap();
    }

    #[test]
    fn an_unknown_command_points_at_the_help() {
        let error = run(&args(&["frobnicate"])).unwrap_err();
        assert!(error.to_string().contains("Try: steward help"), "{error}");
    }
}
