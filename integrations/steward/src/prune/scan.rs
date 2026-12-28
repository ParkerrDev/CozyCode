//! A scan: every chosen source run in parallel, what it found filtered by
//! what the person's decisions taught, and stored as proposals.

use super::PruneError;
use super::config::PruneConfig;
use super::db::{Db, ScanRecord, Upserted};
use super::learn;
use super::places::Places;
use super::registry::{self, DAYS_SOURCES, Job, Output, Ran, Setup, USAGE};
use super::summary;
use reclaim::{Context, Evidence, Findings};
use serde::Serialize;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The most refusals kept per source in a report.
const MAX_REFUSED: usize = 50;

/// What one source did in a scan.
#[derive(Debug, Clone, Serialize)]
pub struct SourceReport {
    pub source: String,
    pub took_ms: u64,
    pub budget_ms: u64,
    pub over_budget: bool,
    pub candidates: u64,
    pub items: u64,
    pub bytes: u64,
    /// Candidates under the size bar the person's decisions set.
    pub below_bar: u64,
    pub refused: u64,
    /// The first refusals, with why.
    pub refused_sample: Vec<reclaim::Refused>,
    pub notes: Vec<String>,
    pub error: Option<String>,
    pub stored: Upserted,
}

/// What making one summary did.
#[derive(Debug, Clone, Serialize)]
pub struct SummaryReport {
    /// `disk`, `agents`, `skills` or `memory`.
    pub name: String,
    pub took_ms: u64,
    pub over_budget: bool,
    pub error: Option<String>,
}

/// What a scan did.
#[derive(Debug, Clone, Serialize)]
pub struct ScanReport {
    pub at: i64,
    pub took_ms: u64,
    pub sources: Vec<SourceReport>,
    /// The panel's summaries, made beside the sources.
    pub summaries: Vec<SummaryReport>,
    pub open_bytes_before: u64,
    pub open_bytes_after: u64,
}

/// The context every scanner is handed: the real folders, and a guard with
/// Omarchy Cleaner's protections and the person's keep rules.
///
/// # Errors
/// When the database cannot be read or the home cannot be guarded.
pub fn context(places: &Places, db: &Db, now: i64) -> Result<Context, PruneError> {
    let (_, paths) = db.keep_patterns()?;
    Ok(places.context(now, &paths)?)
}

/// Takes out what is under the learned size bar of `source`, and says on
/// the rest which bar applied. Returns how many were taken out.
fn apply_learned(db: &Db, source: &str, findings: &mut Findings) -> Result<u64, PruneError> {
    if USAGE.iter().any(|(name, ..)| *name == source) {
        return Ok(0);
    }
    let days = DAYS_SOURCES.iter().any(|(name, _)| *name == source);
    let mut below = 0_u64;
    let mut kept = Vec::with_capacity(findings.candidates.len());
    for mut candidate in std::mem::take(&mut findings.candidates) {
        let learned = learn::learned(db, source, candidate.kind.as_str())?;
        if days && learned.moved() {
            let offered = "only ones idle for longer than before";
            candidate
                .evidence
                .push(Evidence::fact(learned.sentence(source, offered)));
        } else if let Some((min_bytes, sentence)) = learned.min_bytes() {
            if candidate.bytes < min_bytes {
                below = below.saturating_add(1);
                continue;
            }
            candidate.evidence.push(Evidence::fact(sentence));
        }
        kept.push(candidate);
    }
    findings.candidates = kept;
    Ok(below)
}

fn summary_jobs(places: &Places, config: &PruneConfig) -> Vec<Job> {
    let state = places.state_dir();
    let harness = summary::harness_options(places);
    let budget = config.budget_seconds;
    vec![
        Job::Summary(
            "memory".into(),
            Box::new(|context: &Context| summary::memory(context.now)),
        ),
        Job::Summary(
            "skills".into(),
            Box::new(|context: &Context| Ok(summary::skills(context))),
        ),
        Job::Summary(
            "agents".into(),
            Box::new(move |context: &Context| {
                let options = sessions::Options {
                    state_dir: Some(state.clone()),
                    ..sessions::Options::default()
                };
                Ok(summary::agents_with_harness(context, &options, &harness))
            }),
        ),
        Job::Summary(
            "disk".into(),
            Box::new(move |context: &Context| summary::disk(&context.home, budget)),
        ),
    ]
}

/// Stores what one source found.
fn store(db: &mut Db, ran: Ran, now: i64) -> Result<SourceReport, PruneError> {
    let (mut findings, error) = match ran.output {
        Output::Findings(findings) => (findings, None),
        Output::Failed(why) => (Findings::default(), Some(why)),
        Output::Summary(_) => (Findings::default(), None),
    };
    let below_bar = apply_learned(db, &ran.name, &mut findings)?;
    let bytes = findings
        .candidates
        .iter()
        .fold(0_u64, |sum, c| sum.saturating_add(c.bytes));
    let items = findings
        .candidates
        .iter()
        .map(|c| c.items.len())
        .sum::<usize>();
    let report = SourceReport {
        source: ran.name.clone(),
        took_ms: ran.took_ms,
        budget_ms: ran.budget_ms,
        over_budget: ran.over_budget,
        candidates: u64::try_from(findings.candidates.len()).unwrap_or(u64::MAX),
        items: u64::try_from(items).unwrap_or(u64::MAX),
        bytes,
        below_bar,
        refused: u64::try_from(findings.refused.len()).unwrap_or(u64::MAX),
        refused_sample: findings.refused.iter().take(MAX_REFUSED).cloned().collect(),
        notes: findings.notes.clone(),
        error: error.clone(),
        stored: Upserted::default(),
    };
    db.record_scan(&ScanRecord {
        source: ran.name.clone(),
        at: now,
        took_ms: ran.took_ms,
        budget_ms: ran.budget_ms,
        over_budget: ran.over_budget,
        candidates: report.candidates,
        bytes,
        refused: report.refused,
        notes: findings.notes,
        error: error.clone(),
    })?;
    if error.is_some() {
        return Ok(report);
    }
    let stored = db.upsert(&ran.name, findings.candidates, now)?;
    Ok(SourceReport { stored, ..report })
}

/// Scans the sources `wanted` names (every source that is on, and the
/// summaries, when it names none) and stores what they found.
///
/// # Errors
/// When a source is unknown or off, or the database cannot be used.
pub fn scan(
    places: &Places,
    config: &PruneConfig,
    db: &mut Db,
    wanted: &[String],
    now: i64,
) -> Result<ScanReport, PruneError> {
    let started = Instant::now();
    let open_bytes_before = db.open_bytes()?;
    let base = context(places, db, now)?;
    let setup = Setup {
        places,
        config,
        db,
        machine: Setup::machine_for(places),
        system: Arc::new(sweep::System::real()),
    };
    let mut jobs = setup.build(wanted)?;
    if wanted.is_empty() {
        jobs.extend(summary_jobs(places, config));
    }
    let budget = Duration::from_secs(config.budget_seconds);
    let ran = registry::run(&jobs, &base, config.workers, budget);
    let mut sources = Vec::new();
    let mut summaries = Vec::new();
    for ran in ran {
        let Some(name) = ran.name.strip_prefix("summary.").map(str::to_owned) else {
            sources.push(store(db, ran, now)?);
            continue;
        };
        let error = match &ran.output {
            Output::Summary(value) => {
                db.set_summary(&name, value, now)?;
                None
            }
            Output::Failed(why) => Some(why.clone()),
            Output::Findings(_) => None,
        };
        summaries.push(SummaryReport {
            name,
            took_ms: ran.took_ms,
            over_budget: ran.over_budget,
            error,
        });
    }
    Ok(ScanReport {
        at: now,
        took_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        sources,
        summaries,
        open_bytes_before,
        open_bytes_after: db.open_bytes()?,
    })
}

/// What `source` finds now, filtered as a scan would, without storing it:
/// what the executor checks an approval against.
///
/// # Errors
/// When the source is unknown or the database cannot be read.
pub fn fresh(
    places: &Places,
    config: &PruneConfig,
    db: &Db,
    source: &str,
    now: i64,
) -> Result<Findings, PruneError> {
    let base = context(places, db, now)?;
    let setup = Setup {
        places,
        config,
        db,
        machine: Setup::machine_for(places),
        system: Arc::new(sweep::System::real()),
    };
    let job = Job::Scan(source.to_owned(), setup.source(source)?);
    let budget = Duration::from_secs(config.budget_seconds);
    let mut ran = registry::run(std::slice::from_ref(&job), &base, 1, budget);
    match ran.pop().map(|ran| ran.output) {
        Some(Output::Findings(findings)) => Ok(findings),
        Some(Output::Failed(why)) => Err(PruneError::Refused(why)),
        _ => Ok(Findings::default()),
    }
}
