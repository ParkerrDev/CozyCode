//! Every scanner, by name: the crates' and the usage suggesters, built with
//! the person's settings and what their decisions taught, and run in
//! parallel, each against its time budget.

use super::config::PruneConfig;
use super::db::{Db, DbError};
use super::learn;
use super::places::{Places, context_for};
use super::usage::{self, Bar, Machine, Sources};
use reclaim::{Context, Findings, Scanner};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A scanner that may run on any thread.
pub type Source = Box<dyn Scanner + Send + Sync>;

/// The usage suggesters, with the kind each offers, its base days and
/// base size, what its suggestions are called and what it offers.
pub const USAGE: [(&str, &str, &str, &str); 6] = [
    ("usage.apps", "app", "app", "apps"),
    ("usage.games", "game", "game", "games"),
    ("usage.packages", "package", "package", "packages"),
    ("usage.screenshots", "screenshot", "screenshot", "shots"),
    ("usage.downloads", "download", "download", "downloads"),
    ("usage.files", "file", "large file", "files"),
];

/// The sources whose scanners take a number of days of their own.
pub const DAYS_SOURCES: [(&str, &str); 2] = [
    ("sessions.conversations", "conversation"),
    ("sessions.workspaces", "workspace"),
];

/// The most hash bytes `disk.duplicates` reads in one scan.
const MAX_HASH_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// Why the registry could not be built.
#[derive(Debug, thiserror::Error)]
pub enum RegistryError {
    #[error("unknown source {0:?}; `steward prune sources` lists them")]
    Unknown(String),
    #[error("{0} is turned off in [prune] sources")]
    Disabled(String),
    #[error(transparent)]
    Db(#[from] DbError),
}

/// Every source's name, in the order they run.
#[must_use]
pub fn names() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = USAGE.iter().map(|(name, ..)| *name).collect();
    out.extend(["leftovers", "caches.project", "caches.global"]);
    out.extend(sweep::MODULES.iter().map(|module| module.scanner));
    out.extend([
        "sessions.conversations",
        "sessions.similar",
        "sessions.workspaces",
        "disk.duplicates",
        "disk.backups",
        "skills.duplicates",
    ]);
    out
}

/// What building the scanners reads.
pub struct Setup<'a> {
    pub places: &'a Places,
    pub config: &'a PruneConfig,
    pub db: &'a Db,
    pub machine: Arc<Machine>,
    pub system: Arc<sweep::System>,
}

impl Setup<'_> {
    /// The machine as the suggesters read it, for `places`.
    #[must_use]
    pub fn machine_for(places: &Places) -> Arc<Machine> {
        Arc::new(Machine::new(Sources::system(
            &places.data_home,
            &places.steward_db(),
        )))
    }

    fn bar(&self, name: &str) -> Result<Bar, DbError> {
        let t = &self.config.thresholds;
        let (days, min_bytes) = match name {
            "usage.apps" => (t.apps_days, 0),
            "usage.games" => (t.games_days, 0),
            "usage.packages" => (t.packages_days, 0),
            "usage.screenshots" => (t.screenshots_days, 0),
            "usage.downloads" => (t.downloads_days, 0),
            _ => (t.files_days, t.files_min_mb.saturating_mul(1024 * 1024)),
        };
        let Some((_, kind, label, things)) = USAGE.iter().find(|(n, ..)| *n == name) else {
            return Ok(Bar::new(days, min_bytes));
        };
        Ok(learn::learned(self.db, name, kind)?.bar((days, min_bytes), label, things))
    }

    /// The learned days of a source that takes days, from its `base`.
    fn days(&self, name: &str, base: i64) -> Result<i64, DbError> {
        let Some((_, kind)) = DAYS_SOURCES.iter().find(|(n, _)| *n == name) else {
            return Ok(base);
        };
        let learned = learn::learned(self.db, name, kind)?;
        let base = u64::try_from(base).unwrap_or(0);
        Ok(i64::try_from(learn::scaled(base, learned.factor_permille)).unwrap_or(i64::MAX))
    }

    fn sessions_options(&self) -> Result<sessions::Options, DbError> {
        let base = sessions::Options::default();
        Ok(sessions::Options {
            stale_days: self.days("sessions.conversations", base.stale_days)?,
            workspace_idle_days: self.days("sessions.workspaces", base.workspace_idle_days)?,
            state_dir: Some(self.places.state_dir()),
            ..base
        })
    }

    fn usage(&self, name: &str) -> Result<Option<Source>, DbError> {
        let machine = Arc::clone(&self.machine);
        let bar = self.bar(name)?;
        let source: Source = match name {
            "usage.apps" => Box::new(usage::apps::Apps { machine, bar }),
            "usage.games" => Box::new(usage::games::Games { machine, bar }),
            "usage.packages" => Box::new(usage::packages::Packages {
                machine,
                bar,
                installed_days: self.config.thresholds.packages_installed_days,
            }),
            "usage.screenshots" => Box::new(usage::screenshots::Screenshots { machine, bar }),
            "usage.downloads" => Box::new(usage::downloads::Downloads { machine, bar }),
            "usage.files" => Box::new(usage::files::Files { machine, bar }),
            _ => return Ok(None),
        };
        Ok(Some(source))
    }

    fn crate_source(&self, name: &str) -> Result<Option<Result<Source, String>>, DbError> {
        let rules =
            || caches::Rules::load(&self.places.cache_rules()).map_err(|why| why.to_string());
        let roots = || {
            if self.config.project_roots.is_empty() {
                caches::ProjectScanner::default_roots(&self.places.home)
            } else {
                self.config.project_roots.clone()
            }
        };
        let source: Result<Source, String> = match name {
            "leftovers" => Ok(Box::new(leftovers::Leftovers::new())),
            "caches.project" => {
                rules().map(|r| -> Source { Box::new(caches::ProjectScanner::new(r, roots())) })
            }
            "caches.global" => {
                rules().map(|r| -> Source { Box::new(caches::GlobalScanner::new(r)) })
            }
            "sessions.conversations" => Ok(Box::new(sessions::scanners::Conversations {
                options: self.sessions_options()?,
            })),
            "sessions.similar" => Ok(Box::new(sessions::scanners::Similar {
                options: self.sessions_options()?,
            })),
            "sessions.workspaces" => Ok(Box::new(sessions::scanners::Workspaces {
                options: self.sessions_options()?,
            })),
            "disk.duplicates" => Ok(Box::new(disk::Duplicates::new(self.duplicates()?))),
            "disk.backups" => Ok(Box::new(disk::Backups::new(disk::BackupsConfig {
                roots: self.config.duplicate_roots.clone(),
                ..disk::BackupsConfig::default()
            }))),
            "skills.duplicates" => Ok(Box::new(skills::Duplicates::default())),
            other => {
                match sweep::ModuleScanner::new(other, sweep::SweepConfig::default(), &self.system)
                {
                    Some(scanner)
                        if sweep::module_info(other).is_some_and(|m| m.scanner == other) =>
                    {
                        Ok(Box::new(scanner))
                    }
                    _ => return Ok(None),
                }
            }
        };
        Ok(Some(source))
    }

    /// `disk.duplicates`' settings, with the copies the person chose to keep.
    fn duplicates(&self) -> Result<disk::DuplicatesConfig, DbError> {
        let keep: Vec<std::path::PathBuf> = self
            .db
            .setting("disk.duplicates", "keep")?
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        Ok(disk::DuplicatesConfig {
            roots: self.config.duplicate_roots.clone(),
            min_bytes: self.config.duplicate_min_mb.saturating_mul(1024 * 1024),
            state_dir: Some(self.places.state_dir()),
            keep,
            max_hash_bytes: MAX_HASH_BYTES,
            ..disk::DuplicatesConfig::default()
        })
    }

    /// The scanner named `name`, or why it cannot be had.
    ///
    /// # Errors
    /// When the name is unknown or the database cannot be read.
    pub fn source(&self, name: &str) -> Result<Result<Source, String>, RegistryError> {
        if let Some(source) = self.usage(name)? {
            return Ok(Ok(source));
        }
        self.crate_source(name)?
            .ok_or_else(|| RegistryError::Unknown(name.to_owned()))
    }

    /// The scanners `wanted` names, or every one that is on when it names
    /// none. A source named that is turned off is an error.
    ///
    /// # Errors
    /// When a name is unknown or off, or the database cannot be read.
    pub fn build(&self, wanted: &[String]) -> Result<Vec<Job>, RegistryError> {
        let all = names();
        let chosen: Vec<String> = if wanted.is_empty() {
            all.iter()
                .filter(|name| self.config.enabled(name))
                .map(|name| (*name).to_owned())
                .collect()
        } else {
            for name in wanted {
                if !all.contains(&name.as_str()) {
                    return Err(RegistryError::Unknown(name.clone()));
                }
                if !self.config.enabled(name) {
                    return Err(RegistryError::Disabled(name.clone()));
                }
            }
            wanted.to_vec()
        };
        chosen
            .into_iter()
            .map(|name| Ok(Job::Scan(name.clone(), self.source(&name)?)))
            .collect()
    }
}

/// One piece of work for the pool.
pub enum Job {
    /// A scanner, or why there is none.
    Scan(String, Result<Source, String>),
    /// A summary for the panel, made by a function of the context.
    Summary(String, SummaryFn),
}

/// What makes a summary.
pub type SummaryFn = Box<dyn Fn(&Context) -> Result<serde_json::Value, String> + Send + Sync>;

impl Job {
    /// Its name: the source, or `summary.<name>`.
    #[must_use]
    pub fn name(&self) -> String {
        match self {
            Self::Scan(name, _) => name.clone(),
            Self::Summary(name, _) => format!("summary.{name}"),
        }
    }
}

/// What one job gave, and how long it took.
#[derive(Debug)]
pub struct Ran {
    pub name: String,
    pub output: Output,
    pub took_ms: u64,
    pub budget_ms: u64,
    pub over_budget: bool,
}

/// What a job hands back.
#[derive(Debug)]
pub enum Output {
    Findings(Findings),
    Summary(serde_json::Value),
    Failed(String),
}

fn run_one(job: &Job, base: &Context) -> Output {
    match job {
        Job::Scan(name, Ok(source)) => Output::Findings(source.scan(&context_for(name, base))),
        Job::Scan(_, Err(why)) => Output::Failed(why.clone()),
        Job::Summary(_, make) => match make(base) {
            Ok(value) => Output::Summary(value),
            Err(why) => Output::Failed(why),
        },
    }
}

/// Runs every job on at most `workers` threads, each against `budget`. A
/// job that runs over still finishes; its result says it ran over. The
/// results are in the jobs' order.
#[must_use]
pub fn run(jobs: &[Job], base: &Context, workers: usize, budget: Duration) -> Vec<Ran> {
    let next = AtomicUsize::new(0);
    let done: Mutex<Vec<(usize, Ran)>> = Mutex::new(Vec::with_capacity(jobs.len()));
    let budget_ms = u64::try_from(budget.as_millis()).unwrap_or(u64::MAX);
    std::thread::scope(|scope| {
        for _ in 0..workers.clamp(1, super::config::MAX_WORKERS).min(jobs.len()) {
            scope.spawn(|| {
                for _ in 0..jobs.len() {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = jobs.get(index) else {
                        break;
                    };
                    let started = Instant::now();
                    let output = run_one(job, base);
                    let took = started.elapsed();
                    let ran = Ran {
                        name: job.name(),
                        output,
                        took_ms: u64::try_from(took.as_millis()).unwrap_or(u64::MAX),
                        budget_ms,
                        over_budget: took > budget,
                    };
                    if let Ok(mut done) = done.lock() {
                        done.push((index, ran));
                    }
                }
            });
        }
    });
    let mut done = done.into_inner().unwrap_or_default();
    done.sort_by_key(|(index, _)| *index);
    done.into_iter().map(|(_, ran)| ran).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Slow(&'static str, u64);

    impl Scanner for Slow {
        fn name(&self) -> &'static str {
            self.0
        }
        fn scan(&self, _: &Context) -> Findings {
            std::thread::sleep(Duration::from_millis(self.1));
            Findings {
                notes: vec![self.0.to_owned()],
                ..Findings::default()
            }
        }
    }

    #[test]
    fn every_source_has_a_name_and_the_names_are_unique() {
        let all = names();
        assert_eq!(all.len(), 6 + 3 + sweep::MODULES.len() + 6);
        let mut sorted = all.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), all.len());
        assert!(all.contains(&"sweep.user-cache"));
    }

    #[test]
    fn jobs_run_in_parallel_in_order_and_over_budget_is_said() {
        let dir = tempfile::tempdir().unwrap();
        let context = Context::under(dir.path(), 0).unwrap();
        let jobs = vec![
            Job::Scan("a".into(), Ok(Box::new(Slow("a", 60)))),
            Job::Scan("b".into(), Ok(Box::new(Slow("b", 1)))),
            Job::Scan("c".into(), Err("no rules".into())),
            Job::Summary("x".into(), Box::new(|_| Ok(serde_json::json!(1)))),
        ];
        let ran = run(&jobs, &context, 4, Duration::from_millis(30));
        let names: Vec<&str> = ran.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["a", "b", "c", "summary.x"]);
        assert!(ran[0].over_budget);
        assert!(!ran[1].over_budget);
        assert!(matches!(ran[2].output, Output::Failed(_)));
        assert!(matches!(ran[3].output, Output::Summary(_)));
    }

    #[test]
    fn a_named_source_is_built_and_an_unknown_one_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let places = Places::under(dir.path());
        let db = Db::in_memory().unwrap();
        let config = PruneConfig::default();
        let setup = Setup {
            places: &places,
            config: &config,
            db: &db,
            machine: Setup::machine_for(&places),
            system: Arc::new(sweep::System::real()),
        };
        for name in names() {
            assert!(setup.source(name).is_ok(), "{name}");
        }
        assert!(setup.build(&["nope".into()]).is_err());
        assert_eq!(setup.build(&["usage.files".into()]).unwrap().len(), 1);
    }
}
