//! Presence: whether the person is at the machine.
//!
//! The Wayland protocol `ext-idle-notify-v1` has the compositor tell a client
//! when the seat has had no input for a given time, and again when input
//! returns. That is all this needs: two minutes without input, by default,
//! counts as away. The compositor knows about idle inhibitors too, so a
//! video playing full screen keeps the person present however long they
//! watch without touching anything.
//!
//! A compositor that does not offer the protocol is said so once, and the
//! person is counted as present whenever a window has focus.

use crate::backoff::Backoff;
use crate::note::Note;
use crate::source::{Item, Signal, Source, SourceError};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use std::collections::VecDeque;
use std::io;
use std::os::fd::BorrowedFd;
use std::time::{Duration, Instant};
use wayland_client::backend::WaylandError;
use wayland_client::globals::{BindError, GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle};
use wayland_protocols::ext::idle_notify::v1::client::ext_idle_notification_v1::{
    self, ExtIdleNotificationV1,
};
use wayland_protocols::ext::idle_notify::v1::client::ext_idle_notifier_v1::ExtIdleNotifierV1;

const NAME: &str = "presence";
/// What the daemon does when presence cannot be known.
const INSTEAD: &str = "you are counted as present whenever a window has focus";

/// What the compositor has told us since we last looked.
#[derive(Debug, Default)]
struct State {
    /// `false` for each time the seat went idle, `true` for each return.
    reports: VecDeque<bool>,
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as wayland_client::Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlSeat,
        _: <WlSeat as wayland_client::Proxy>::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtIdleNotifierV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ExtIdleNotifierV1,
        _: <ExtIdleNotifierV1 as wayland_client::Proxy>::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtIdleNotificationV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_idle_notification_v1::Event::Idled => state.reports.push_back(false),
            ext_idle_notification_v1::Event::Resumed => state.reports.push_back(true),
            _ => {}
        }
    }
}

/// Why presence could not be connected to.
enum Failure {
    /// The compositor will never offer it.
    Unsupported(String),
    /// It may work later.
    Unreachable(String),
}

/// A live connection with a notification registered.
struct Session {
    connection: Connection,
    events: EventQueue<State>,
    state: State,
    /// Kept so the registration lasts as long as the connection.
    _notification: ExtIdleNotificationV1,
}

fn unreachable(what: &str) -> impl Fn(&dyn std::fmt::Display) -> Failure + '_ {
    move |why| Failure::Unreachable(format!("{what}: {why}"))
}

impl Session {
    fn open(connection: Connection, timeout: Duration) -> Result<Self, Failure> {
        let (globals, mut events) = registry_queue_init::<State>(&connection)
            .map_err(|why| unreachable("cannot read the compositor's globals")(&why))?;
        let queue = events.handle();
        let seat: WlSeat = globals
            .bind(&queue, 1..=1, ())
            .map_err(|why| unreachable("the compositor has no seat")(&why))?;
        let notifier: ExtIdleNotifierV1 =
            globals.bind(&queue, 1..=1, ()).map_err(|why| match why {
                BindError::NotPresent | BindError::UnsupportedVersion => Failure::Unsupported(
                    "the compositor does not offer ext-idle-notify-v1".to_string(),
                ),
            })?;
        let millis = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
        let notification = notifier.get_idle_notification(millis, &seat, &queue, ());
        let mut state = State::default();
        events
            .roundtrip(&mut state)
            .map_err(|why| unreachable("the compositor stopped answering")(&why))?;
        Ok(Self {
            connection,
            events,
            state,
            _notification: notification,
        })
    }

    /// Wait up to `wait` for the compositor to say something.
    fn pump(&mut self, wait: Duration) -> Result<(), String> {
        let fail = |why: &dyn std::fmt::Display| why.to_string();
        self.events
            .dispatch_pending(&mut self.state)
            .map_err(|why| fail(&why))?;
        if !self.state.reports.is_empty() {
            return Ok(());
        }
        self.connection.flush().map_err(|why| fail(&why))?;
        if let Some(guard) = self.connection.prepare_read()
            && readable(guard.connection_fd(), wait).map_err(|why| fail(&why))?
        {
            match guard.read() {
                Ok(_) => {}
                Err(WaylandError::Io(why)) if why.kind() == io::ErrorKind::WouldBlock => {}
                Err(why) => return Err(fail(&why)),
            }
        }
        self.events
            .dispatch_pending(&mut self.state)
            .map_err(|why| fail(&why))?;
        Ok(())
    }
}

/// Whether `fd` has something to read within `wait`.
fn readable(fd: BorrowedFd<'_>, wait: Duration) -> io::Result<bool> {
    let timeout = Timespec {
        tv_sec: i64::try_from(wait.as_secs()).unwrap_or(i64::MAX),
        tv_nsec: i64::from(wait.subsec_nanos()),
    };
    let mut fds = [PollFd::new(&fd, PollFlags::IN)];
    match poll(&mut fds, Some(&timeout)) {
        Ok(ready) => Ok(ready > 0),
        Err(Errno::INTR) => Ok(false),
        Err(errno) => Err(io::Error::from(errno)),
    }
}

/// Try to set presence up once and let it go again, for `steward doctor`.
///
/// # Errors
///
/// Why presence cannot be had: no display to reach, or no
/// `ext-idle-notify-v1` offered.
pub fn probe(timeout: Duration) -> Result<(), String> {
    match connect_to_env().and_then(|connection| Session::open(connection, timeout)) {
        Ok(_) => Ok(()),
        Err(Failure::Unsupported(why) | Failure::Unreachable(why)) => Err(why),
    }
}

/// Makes a connection to the compositor: the one the environment names, or in
/// a test another.
type Connector = Box<dyn FnMut() -> Result<Connection, Failure> + Send>;

fn connect_to_env() -> Result<Connection, Failure> {
    Connection::connect_to_env()
        .map_err(|why| unreachable("cannot reach the Wayland display")(&why))
}

enum Link {
    Down { retry_at: Instant },
    Up(Box<Session>),
}

/// The presence source.
pub struct WaylandIdle {
    connect: Connector,
    timeout: Duration,
    backoff: Backoff,
    link: Link,
    queue: VecDeque<Item>,
    ever_connected: bool,
    said_down: bool,
}

impl WaylandIdle {
    /// A source that counts the person as away after `timeout` without
    /// input. It has not connected yet; the first [`Source::poll`] does.
    #[must_use]
    pub fn new(timeout: Duration) -> Self {
        Self::with_connector(timeout, Box::new(connect_to_env))
    }

    fn with_connector(timeout: Duration, connect: Connector) -> Self {
        Self {
            connect,
            timeout,
            backoff: Backoff::standard(),
            link: Link::Down {
                retry_at: Instant::now(),
            },
            queue: VecDeque::new(),
            ever_connected: false,
            said_down: false,
        }
    }

    fn try_connect(&mut self) -> Result<(), SourceError> {
        let timeout = self.timeout;
        match (self.connect)().and_then(|connection| Session::open(connection, timeout)) {
            Ok(session) => {
                self.backoff.reset();
                self.ever_connected = true;
                self.said_down = false;
                self.queue.push_back(Item::Note(Note::Connected {
                    source: NAME,
                    detail: format!("away after {} s without input", self.timeout.as_secs()),
                }));
                // A new connection starts with the person at the machine.
                self.queue.push_back(Item::Signal(Signal::Present(true)));
                self.link = Link::Up(Box::new(session));
                Ok(())
            }
            Err(Failure::Unsupported(why)) => Err(SourceError::Unavailable {
                why,
                instead: INSTEAD,
            }),
            Err(Failure::Unreachable(why)) => {
                self.go_down(&why);
                Ok(())
            }
        }
    }

    fn go_down(&mut self, why: &str) {
        let delay = self.backoff.failed();
        if !self.said_down {
            self.said_down = true;
            self.queue.push_back(Item::Note(if self.ever_connected {
                Note::Lost {
                    source: NAME,
                    why: why.to_string(),
                    retry_in: delay,
                }
            } else {
                Note::Unavailable {
                    source: NAME,
                    why: why.to_string(),
                    instead: INSTEAD,
                }
            }));
        }
        let now = Instant::now();
        self.link = Link::Down {
            retry_at: now.checked_add(delay).unwrap_or(now),
        };
    }

    fn read(&mut self, wait: Duration) {
        let Link::Up(session) = &mut self.link else {
            return;
        };
        match session.pump(wait) {
            Ok(()) => {
                let reports = std::mem::take(&mut session.state.reports);
                self.queue.extend(
                    reports
                        .into_iter()
                        .map(|present| Item::Signal(Signal::Present(present))),
                );
            }
            Err(why) => self.go_down(&why),
        }
    }
}

impl Source for WaylandIdle {
    fn name(&self) -> &'static str {
        NAME
    }

    fn poll(&mut self, wait: Duration) -> Result<Option<Item>, SourceError> {
        if let Some(item) = self.queue.pop_front() {
            return Ok(Some(item));
        }
        let retry_at = match &self.link {
            Link::Down { retry_at } => Some(*retry_at),
            Link::Up(_) => None,
        };
        match retry_at {
            Some(at) if Instant::now() >= at => self.try_connect()?,
            Some(at) => std::thread::sleep(wait.min(at.saturating_duration_since(Instant::now()))),
            None => self.read(wait),
        }
        Ok(self.queue.pop_front())
    }
}

#[cfg(test)]
mod tests;
