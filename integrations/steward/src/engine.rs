//! The daemon without its threads: what to do with each message.
//!
//! The engine is handed signals, ticks and a stop, one at a time, and asks a
//! clock what time it is. It feeds the tracker, writes the spans that end to
//! the database, keeps today's totals, writes the status file and watches the
//! daily limits. It never waits, so a test drives it with a fake clock and a
//! list of messages, and the real daemon drives it from a loop.

use crate::limits::{Exceeded, Limits};
use crate::names::Names;
use crate::note::{Note, Reporter};
use crate::notify::Notifier;
use crate::recorder::Recorder;
use crate::render::duration;
use crate::source::Signal;
use crate::status::{self, REFRESH, Status, Today};
use crate::store::{Store, StoreError};
use crate::tally::Tally;
use crate::time::{Calendar, Clock, Day, Millis, SECOND};
use crate::tracker::{Closed, Rules, Tracker};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

/// How often the clock is looked at when nothing else happens. It is also the
/// finest the machine's sleeping can be told apart by.
pub const TICK: Duration = Duration::from_secs(5);
/// The soonest the status file is written again after a change.
const STATUS_SOON: Millis = 250;
/// How often the limits are checked against the day's time.
const LIMITS_EVERY: Millis = 5 * SECOND;
/// The same failure is not reported again for this long.
const REPEAT_TROUBLE: Millis = 10 * 60 * SECOND;

/// What the engine is handed.
#[derive(Debug)]
pub enum Message {
    /// A source reported something.
    Signal(Signal),
    /// Nothing happened for a while; look at the clock.
    Tick,
    /// The daemon is stopping.
    Stop,
}

/// Whether to go on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Continue,
    Stop,
}

/// Everything an engine is made of.
pub struct Parts {
    pub clock: Box<dyn Clock>,
    pub calendar: Calendar,
    pub rules: Rules,
    pub store: Store,
    /// Where the status is kept, if it is kept.
    pub status_file: Option<PathBuf>,
    /// Where the limits are, if they are watched.
    pub limits_file: Option<PathBuf>,
    pub notifier: Box<dyn Notifier>,
    pub names: Names,
    pub reporter: Arc<dyn Reporter>,
}

/// The daily limits, and what has been said about them today.
struct Watch {
    path: PathBuf,
    modified: Option<SystemTime>,
    limits: Limits,
    announced: HashSet<String>,
    notifier: Box<dyn Notifier>,
    checked: Millis,
}

/// Failures worth saying, said once and not on every tick.
#[derive(Default)]
struct Trouble {
    last: Option<(String, Millis)>,
}

impl Trouble {
    fn report(&mut self, reporter: &dyn Reporter, what: String, now: Millis) {
        let repeat = self
            .last
            .as_ref()
            .is_some_and(|(last, at)| *last == what && now.saturating_sub(*at) < REPEAT_TROUBLE);
        if !repeat {
            reporter.note(&Note::Trouble { what: what.clone() });
            self.last = Some((what, now));
        }
    }
}

/// The engine. See the module documentation.
pub struct Engine {
    clock: Box<dyn Clock>,
    tracker: Tracker,
    recorder: Recorder,
    tally: Tally,
    names: Names,
    status_file: Option<PathBuf>,
    last_status: Option<Millis>,
    status_wanted: bool,
    watch: Option<Watch>,
    reporter: Arc<dyn Reporter>,
    trouble: Trouble,
}

impl Engine {
    /// An engine made of `parts`, with today's totals read from the database.
    ///
    /// # Errors
    ///
    /// When the database cannot be read.
    pub fn new(parts: Parts) -> Result<Self, StoreError> {
        let now = parts.clock.now();
        let today = parts.calendar.day_of(now);
        let tally = Tally::with(today, parts.store.totals_for_day(today)?);
        let announced = parts.store.announced(today)?.into_iter().collect();
        let watch = parts.limits_file.map(|path| Watch {
            path,
            modified: None,
            limits: Limits::default(),
            announced,
            notifier: parts.notifier,
            checked: Millis::MIN,
        });
        let min_span = parts.rules.min_span;
        Ok(Self {
            clock: parts.clock,
            tracker: Tracker::new(parts.rules, parts.calendar.clone()),
            recorder: Recorder::new(parts.store, parts.calendar, min_span),
            tally,
            names: parts.names,
            status_file: parts.status_file,
            last_status: None,
            status_wanted: false,
            watch,
            reporter: parts.reporter,
            trouble: Trouble::default(),
        })
    }

    /// How long the loop may wait for the next message before it must send a
    /// tick: sooner if a status change is waiting its turn to be written.
    #[must_use]
    pub fn next_wake(&self) -> Duration {
        let now = self.clock.now();
        match (self.status_wanted, self.last_status) {
            (true, Some(last)) => {
                let due = last.saturating_add(STATUS_SOON).saturating_sub(now);
                TICK.min(
                    Duration::from_millis(u64::try_from(due).unwrap_or(0))
                        .max(Duration::from_millis(1)),
                )
            }
            _ => TICK,
        }
    }

    /// Handle one message.
    pub fn step(&mut self, message: Message) -> Flow {
        let now = self.clock.now();
        match message {
            Message::Signal(signal) => {
                let closed = self.tracker.signal(now, signal);
                self.apply(&closed, now);
                self.status_wanted = true;
            }
            Message::Tick => {
                let closed = self.tracker.tick(now);
                self.apply(&closed, now);
            }
            Message::Stop => {
                let closed = self.tracker.finish(now);
                self.apply(&closed, now);
                self.roll_day(now);
                self.write_status(now, false);
                return Flow::Stop;
            }
        }
        self.housekeeping(now);
        Flow::Continue
    }

    /// The status as it stands now, whether or not it has been written.
    #[must_use]
    pub fn status(&self, running: bool) -> Status {
        self.status_at(self.clock.now(), running)
    }

    fn status_at(&self, now: Millis, running: bool) -> Status {
        let live = self.tracker.live(now).map(|live| live.span);
        let today = Today {
            day: self.tally.day(),
            now,
            totals: self.tally.totals(live.as_ref()),
        };
        Status::new(
            running,
            self.tracker.is_present(),
            self.tracker.app(),
            &today,
            &self.names,
        )
    }

    /// Record spans that ended, and add them to today's totals.
    fn apply(&mut self, closed: &[Closed], now: Millis) {
        for closed in closed {
            if let Err(why) = self.recorder.closed(closed) {
                self.trouble
                    .report(&*self.reporter, format!("cannot record a span: {why}"), now);
            }
            let day = self.recorder.calendar().day_of(closed.span.start);
            if closed.keep && day == self.tally.day() {
                self.tally.add(&closed.span.app, closed.span.millis());
            }
        }
        if !closed.is_empty() {
            self.status_wanted = true;
        }
    }

    fn housekeeping(&mut self, now: Millis) {
        self.roll_day(now);
        if let Some(live) = self.tracker.live(now)
            && let Err(why) = self.recorder.checkpoint(&live, now)
        {
            self.trouble
                .report(&*self.reporter, format!("cannot record a span: {why}"), now);
        }
        self.check_limits(now);
        self.maybe_write_status(now);
    }

    /// When the day turns, today's totals start again from what the database
    /// holds for the new day, and what was said about limits is forgotten.
    fn roll_day(&mut self, now: Millis) {
        let today = self.recorder.calendar().day_of(now);
        if today == self.tally.day() {
            return;
        }
        let store = self.recorder.store();
        match store.totals_for_day(today) {
            Ok(recorded) => self.tally = Tally::with(today, recorded),
            Err(why) => {
                self.tally = Tally::new(today);
                self.trouble.report(
                    &*self.reporter,
                    format!("cannot read the new day: {why}"),
                    now,
                );
            }
        }
        if let Some(watch) = &mut self.watch {
            watch.announced = store
                .announced(today)
                .unwrap_or_default()
                .into_iter()
                .collect();
        }
        self.status_wanted = true;
    }

    fn maybe_write_status(&mut self, now: Millis) {
        let due = match self.last_status {
            None => true,
            Some(last) => {
                let since = now.saturating_sub(last);
                since >= REFRESH || (self.status_wanted && since >= STATUS_SOON)
            }
        };
        if due {
            self.write_status(now, true);
        }
    }

    fn write_status(&mut self, now: Millis, running: bool) {
        self.last_status = Some(now);
        self.status_wanted = false;
        let Some(path) = &self.status_file else {
            return;
        };
        let status = self.status_at(now, running);
        if let Err(why) = status::write(path, &status) {
            self.trouble.report(&*self.reporter, why.to_string(), now);
        }
    }

    fn check_limits(&mut self, now: Millis) {
        let Some(watch) = &mut self.watch else {
            return;
        };
        if now.saturating_sub(watch.checked) < LIMITS_EVERY {
            return;
        }
        watch.checked = now;
        if let Some(why) = watch.refresh() {
            self.trouble.report(&*self.reporter, why, now);
        }
        if watch.limits.is_empty() {
            return;
        }
        let live = self.tracker.live(now).map(|live| live.span);
        let totals = self.tally.totals(live.as_ref());
        let day = self.tally.day();
        for hit in watch.limits.exceeded(&totals) {
            if !watch.announced.insert(hit.key.clone()) {
                continue;
            }
            let failures = announce(&hit, day, &self.recorder, &*watch.notifier, &self.names);
            for why in failures {
                self.trouble.report(&*self.reporter, why, now);
            }
            self.reporter.note(&Note::LimitPassed {
                app: hit.app.clone(),
                used_seconds: u64::try_from(hit.used / SECOND).unwrap_or(0),
                limit_minutes: hit.minutes,
            });
        }
    }
}

impl Watch {
    /// Read the limits again if their file changed. Returns what went wrong,
    /// if anything did; the limits already held stay in force.
    fn refresh(&mut self) -> Option<String> {
        let modified = std::fs::metadata(&self.path)
            .and_then(|meta| meta.modified())
            .ok();
        if modified == self.modified {
            return None;
        }
        self.modified = modified;
        match Limits::load(&self.path) {
            Ok(limits) => {
                self.limits = limits;
                None
            }
            Err(why) => Some(format!("{why}; the limits it had before still apply")),
        }
    }
}

/// Tell the person a limit was passed, and remember it was said. Returns what
/// went wrong, if anything did.
fn announce(
    hit: &Exceeded,
    day: Day,
    recorder: &Recorder,
    notifier: &dyn Notifier,
    names: &Names,
) -> Vec<String> {
    let mut failures = Vec::new();
    if let Err(why) = recorder.store().announce(day, &hit.key) {
        failures.push(format!("cannot remember that a limit was announced: {why}"));
    }
    let used = u64::try_from(hit.used / SECOND).unwrap_or(0);
    let allowed = u64::from(hit.minutes).saturating_mul(60);
    let name = names.display(&hit.app);
    let title = format!("Screen time limit: {name}");
    let body = format!(
        "{} today in {name}. Your limit is {}.",
        duration(used),
        duration(allowed)
    );
    if let Err(why) = notifier.notify(&title, &body) {
        failures.push(why);
    }
    failures
}

#[cfg(test)]
mod tests;
