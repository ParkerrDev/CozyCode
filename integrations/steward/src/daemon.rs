//! The daemon: the engine, driven by sources that each run on a thread of
//! their own.
//!
//! The sources never block for long, so each checks every half second
//! whether it should stop. Messages from all of them go through one bounded
//! channel to the loop that owns the engine; when nothing arrives for a few
//! seconds the loop looks at the clock anyway, which is how a sleep or a
//! midnight is noticed with no one touching anything.

use crate::config::Config;
use crate::engine::{Engine, Flow, Message, Parts};
use crate::hyprland::Hyprland;
use crate::idle::WaylandIdle;
use crate::lock::{LockError, RunLock};
use crate::names::Names;
use crate::note::{Note, Reporter};
use crate::notify::NotifySend;
use crate::paths::Paths;
use crate::source::{Item, Source, SourceError};
use crate::store::{Store, StoreError};
use crate::time::{Calendar, SystemClock};
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::thread;
use std::time::Duration;

/// How long a source may keep the thread before it is asked again, so that a
/// stop is noticed within this.
const POLL_WAIT: Duration = Duration::from_millis(500);
/// Messages waiting for the loop. Compositors say a few things a second at
/// most; this is for a loop that has stalled.
const QUEUE: usize = 256;
/// How many times a full queue is waited on before a message is dropped.
const SEND_ATTEMPTS: u32 = 100;
/// How long each of those waits is.
const SEND_WAIT: Duration = Duration::from_millis(10);

/// Why the daemon could not run.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Lock(#[from] LockError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Source(#[from] SourceError),
    #[error("cannot listen for signals: {0}")]
    Signals(io::Error),
}

/// A way to tell a running daemon to stop.
#[derive(Clone, Debug)]
pub struct Handle {
    queue: SyncSender<Message>,
}

impl Handle {
    /// Ask the daemon to stop. It finishes the span it is in and says it is
    /// not running before it does.
    pub fn stop(&self) {
        // A daemon that has already stopped has nothing left to be told.
        self.queue.send(Message::Stop).ok();
    }
}

/// Run the daemon with the real sources until it is told to stop: taking the
/// place of the one daemon, opening the database, and watching Hyprland and
/// the seat's idle state.
///
/// # Errors
///
/// When another daemon is running, the database or the signals cannot be
/// set up, or a source cannot work here at all.
pub fn run(paths: &Paths, config: &Config, reporter: &Arc<dyn Reporter>) -> Result<(), Error> {
    let _place = RunLock::acquire(&paths.lock_file())?;
    let store = Store::open(&paths.database())?;
    reporter.note(&Note::Started {
        database: paths.database(),
    });
    let engine = Engine::new(Parts {
        clock: Box::new(SystemClock),
        calendar: Calendar::system(),
        rules: config.rules(),
        store,
        status_file: Some(paths.status_file()),
        limits_file: Some(paths.limits_file()),
        notifier: Box::new(NotifySend::new()),
        names: Names::installed(),
        reporter: Arc::clone(reporter),
    })?;
    let sources: Vec<Box<dyn Source>> = vec![
        Box::new(Hyprland::from_process(config.store_titles)?),
        Box::new(WaylandIdle::new(Duration::from_millis(
            u64::try_from(config.idle_timeout()).unwrap_or(0),
        ))),
    ];
    let signals = Signals::new([SIGTERM, SIGINT, SIGHUP]).map_err(Error::Signals)?;
    drive(engine, sources, reporter.as_ref(), signals, |_| {});
    reporter.note(&Note::Stopping);
    Ok(())
}

/// Drive `engine` with `sources` until it is stopped: by one of `signals`, or
/// by the handle given to `started` (which is called once, when everything is
/// running).
pub fn drive(
    mut engine: Engine,
    sources: Vec<Box<dyn Source>>,
    reporter: &dyn Reporter,
    mut signals: Signals,
    started: impl FnOnce(Handle),
) {
    let closer = signals.handle();
    let stop = AtomicBool::new(false);
    let (queue, messages) = mpsc::sync_channel(QUEUE);
    thread::scope(|scope| {
        for source in sources {
            let queue = queue.clone();
            let stop = &stop;
            scope.spawn(move || pump(source, &queue, stop, reporter));
        }
        let handle = Handle { queue };
        let for_signals = handle.clone();
        scope.spawn(move || {
            if signals.forever().next().is_some() {
                for_signals.stop();
            }
        });
        started(handle);
        main_loop(&mut engine, &messages);
        stop.store(true, Ordering::Relaxed);
        closer.close();
    });
}

/// The loop that owns the engine. It runs until the engine says to stop; a
/// daemon has no other end.
fn main_loop(engine: &mut Engine, messages: &Receiver<Message>) {
    loop {
        let message = match messages.recv_timeout(engine.next_wake()) {
            Ok(message) => message,
            Err(RecvTimeoutError::Timeout) => Message::Tick,
            // Every source and the signal thread are gone: nothing can
            // happen any more.
            Err(RecvTimeoutError::Disconnected) => Message::Stop,
        };
        if engine.step(message) == Flow::Stop {
            return;
        }
    }
}

/// Ask one source for what it has, over and over, and pass it on.
fn pump(
    mut source: Box<dyn Source>,
    queue: &SyncSender<Message>,
    stop: &AtomicBool,
    reporter: &dyn Reporter,
) {
    while !stop.load(Ordering::Relaxed) {
        match source.poll(POLL_WAIT) {
            Ok(Some(Item::Signal(signal))) => {
                if !deliver(queue, Message::Signal(signal), stop) {
                    return;
                }
            }
            Ok(Some(Item::Note(note))) => reporter.note(&note),
            Ok(None) => {}
            Err(SourceError::Unavailable { why, instead }) => {
                reporter.note(&Note::Unavailable {
                    source: source.name(),
                    why,
                    instead,
                });
                return;
            }
        }
    }
}

/// Put a message in the queue, waiting a little if it is full. Returns
/// whether to go on: not if the daemon is stopping.
fn deliver(queue: &SyncSender<Message>, message: Message, stop: &AtomicBool) -> bool {
    let mut message = message;
    for _ in 0..SEND_ATTEMPTS {
        match queue.try_send(message) {
            Ok(()) => return true,
            Err(TrySendError::Full(back)) => {
                if stop.load(Ordering::Relaxed) {
                    return false;
                }
                message = back;
                thread::sleep(SEND_WAIT);
            }
            Err(TrySendError::Disconnected(_)) => return false,
        }
    }
    // The loop has not taken a message in a second: this one is lost.
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::note::Collected;
    use crate::notify::Recorded;
    use crate::source::{Scripted, Signal};
    use crate::span::Window;
    use crate::status;
    use crate::time::Day;
    use crate::tracker::Rules;

    fn engine(dir: &std::path::Path, reporter: &Arc<Collected>) -> Engine {
        Engine::new(Parts {
            clock: Box::new(SystemClock),
            calendar: Calendar::system(),
            rules: Rules::default(),
            store: Store::open(&dir.join("steward.db")).unwrap(),
            status_file: Some(dir.join("status.json")),
            limits_file: None,
            notifier: Box::new(Recorded::default()),
            names: Names::none(),
            reporter: reporter.clone(),
        })
        .unwrap()
    }

    #[test]
    fn sources_feed_the_engine_until_the_handle_stops_it() {
        let dir = tempfile::tempdir().unwrap();
        let reporter = Arc::new(Collected::default());
        let sources: Vec<Box<dyn Source>> = vec![
            Box::new(Scripted::new(
                "one",
                [
                    Item::Signal(Signal::Focus(Some(Window::new("kitty")))),
                    Item::Note(Note::Stopping),
                ],
            )),
            Box::new(Scripted::new("two", [Item::Signal(Signal::Present(true))])),
        ];
        let signals = Signals::new([SIGHUP]).unwrap();
        let stopper = dir.path().join("status.json");
        drive(
            engine(dir.path(), &reporter),
            sources,
            reporter.as_ref(),
            signals,
            |handle| {
                // Stop it once it has been seen to be running and focused.
                thread::spawn(move || {
                    for _ in 0..500 {
                        let seen = status::read(&stopper).ok().flatten();
                        if seen.is_some_and(|s| s.app.as_deref() == Some("kitty")) {
                            break;
                        }
                        thread::sleep(Duration::from_millis(10));
                    }
                    handle.stop();
                });
            },
        );
        let last = status::read(&dir.path().join("status.json"))
            .unwrap()
            .unwrap();
        assert!(!last.running, "the last word is that it stopped");
        assert!(reporter.notes().contains(&Note::Stopping));
        let day = Day::parse(&last.date).unwrap();
        // The span was under a second, so it was not kept.
        let reader = crate::store::Reader::open(&dir.path().join("steward.db")).unwrap();
        assert_eq!(reader.totals_by_app(day, day).unwrap(), vec![]);
    }

    #[test]
    fn a_source_that_cannot_work_is_said_once_and_the_daemon_carries_on() {
        struct Never;
        impl Source for Never {
            fn name(&self) -> &'static str {
                "never"
            }
            fn poll(&mut self, _: Duration) -> Result<Option<Item>, SourceError> {
                Err(SourceError::Unavailable {
                    why: "no such thing".into(),
                    instead: "life goes on",
                })
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let reporter = Arc::new(Collected::default());
        let signals = Signals::new([SIGHUP]).unwrap();
        drive(
            engine(dir.path(), &reporter),
            vec![Box::new(Never)],
            reporter.as_ref(),
            signals,
            |handle| {
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(100));
                    handle.stop();
                });
            },
        );
        let notes = reporter.notes();
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert_eq!(notes[0].to_string(), "never: no such thing; life goes on");
    }

    #[test]
    fn a_full_queue_drops_a_message_instead_of_hanging() {
        let (queue, _messages) = mpsc::sync_channel(1);
        let stop = AtomicBool::new(false);
        assert!(deliver(&queue, Message::Tick, &stop));
        let started = std::time::Instant::now();
        // Nobody reads: the second waits its turn a second, then is let go.
        assert!(deliver(&queue, Message::Tick, &stop));
        assert!(started.elapsed() < Duration::from_secs(5));
        // A stopping daemon does not wait at all.
        stop.store(true, Ordering::Relaxed);
        assert!(!deliver(&queue, Message::Tick, &stop));
    }
}
