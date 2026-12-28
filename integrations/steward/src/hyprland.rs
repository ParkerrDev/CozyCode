//! Hyprland: which window has focus, and whether the session is locked.
//!
//! Hyprland keeps two sockets in `$XDG_RUNTIME_DIR/hypr/<instance>/`. The
//! event socket (`.socket2.sock`) streams lines such as
//! `activewindow>>class,title` as things happen. The request socket
//! (`.socket.sock`) answers one question per connection. This source listens
//! on the first and, once on connecting, asks the second what has focus
//! right now, since an event only says what changed.
//!
//! A compositor that stalls or restarts must not wedge the daemon. Every
//! connection is made without blocking and every read has a timeout. When the
//! connection is lost the source reports that nothing has focus (the last
//! window is not still being looked at), and tries again after a wait that
//! grows to a ceiling.
//!
//! Hyprland has no event for the session lock. Omarchy tells whether it is
//! locked from the monitor list (a lock shows as `LOCK` among the reasons a
//! monitor cannot go solitary), and so does this, a few seconds apart.

use crate::backoff::Backoff;
use crate::note::Note;
use crate::source::{Item, Signal, Source, SourceError};
use crate::span::Window;
use rustix::io::Errno;
use rustix::net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType, connect, socket_with};
use serde_json::Value;
use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{self, Read as _, Write as _};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

const NAME: &str = "hyprland";
/// How long a question to the request socket may take, connecting included.
const REQUEST_TIMEOUT: Duration = Duration::from_millis(1_500);
/// The most a reply is read up to. The monitor list is a few kilobytes.
const MAX_REPLY: u64 = 1 << 20;
/// An event line longer than this is dropped whole.
const MAX_LINE: usize = 16 * 1024;
/// How much of the event socket is read at once.
const READ_CHUNK: usize = 4_096;
/// How often to ask whether the session is locked.
const LOCK_POLL: Duration = Duration::from_secs(5);
/// How many instance directories are looked through when the one the
/// environment names does not answer.
const MAX_INSTANCES: usize = 16;

/// An event Hyprland sent, of the kinds this cares about.
#[derive(Debug, PartialEq, Eq)]
enum Event {
    /// `activewindow>>class,title`
    Active { class: String, title: String },
    /// `activewindowv2>>address`
    ActiveAddress(String),
    /// `windowtitlev2>>address,title`
    Title { address: String, title: String },
}

/// One line of the event stream, if it is one of the events that matter.
fn parse_event(line: &str) -> Option<Event> {
    let (name, data) = line.split_once(">>")?;
    match name {
        // A title may hold commas; a class does not.
        "activewindow" => {
            let (class, title) = data.split_once(',').unwrap_or((data, ""));
            Some(Event::Active {
                class: class.to_string(),
                title: title.to_string(),
            })
        }
        "activewindowv2" => Some(Event::ActiveAddress(normal_address(data))),
        "windowtitlev2" => {
            let (address, title) = data.split_once(',')?;
            Some(Event::Title {
                address: normal_address(address),
                title: title.to_string(),
            })
        }
        _ => None,
    }
}

/// A window address as events write it: lower case, without the `0x` the
/// request socket puts in front.
fn normal_address(address: &str) -> String {
    let address = address.trim();
    address
        .strip_prefix("0x")
        .unwrap_or(address)
        .to_ascii_lowercase()
}

/// Follows which window has focus as events arrive.
#[derive(Debug, Default)]
struct Focus {
    track_titles: bool,
    address: Option<String>,
    window: Option<Window>,
}

impl Focus {
    fn new(track_titles: bool) -> Self {
        Self {
            track_titles,
            ..Self::default()
        }
    }

    fn window(&self, class: &str, title: &str) -> Option<Window> {
        if class.is_empty() {
            return None;
        }
        let window = Window::new(class);
        Some(if self.track_titles {
            window.titled(title)
        } else {
            window
        })
    }

    /// Take in an event. Returns the signal it comes to, if any.
    fn apply(&mut self, event: Event) -> Option<Signal> {
        match event {
            Event::Active { class, title } => {
                self.window = self.window(&class, &title);
                Some(Signal::Focus(self.window.clone()))
            }
            Event::ActiveAddress(address) => {
                self.address = Some(address).filter(|address| !address.is_empty());
                None
            }
            Event::Title { address, title } => {
                let ours = self.address.as_deref() == Some(address.as_str());
                if !(self.track_titles && ours) {
                    return None;
                }
                let class = self.window.as_ref()?.app.clone();
                self.window = self.window(&class, &title);
                Some(Signal::Focus(self.window.clone()))
            }
        }
    }

    /// Take in the answer to "what has focus now?", which has no window in it
    /// when nothing has focus.
    fn take_reply(&mut self, reply: &str) -> Result<Signal, String> {
        let reply = reply.trim();
        if reply.is_empty() || reply == "{}" || reply.eq_ignore_ascii_case("invalid") {
            self.window = None;
            self.address = None;
            return Ok(Signal::Focus(None));
        }
        let value: Value = serde_json::from_str(reply)
            .map_err(|why| format!("could not read the active window: {why}"))?;
        let text = |key: &str| value.get(key).and_then(Value::as_str).unwrap_or("");
        self.window = self.window(text("class"), text("title"));
        self.address = Some(normal_address(text("address"))).filter(|a| !a.is_empty());
        Ok(Signal::Focus(self.window.clone()))
    }
}

/// Whether a monitor list shows the session locked, or none if it is not a
/// monitor list.
fn parse_locked(reply: &str) -> Option<bool> {
    let monitors: Value = serde_json::from_str(reply).ok()?;
    let locked = monitors.as_array()?.iter().any(|monitor| {
        monitor
            .get("solitaryBlockedBy")
            .and_then(Value::as_array)
            .is_some_and(|reasons| reasons.iter().any(|reason| reason.as_str() == Some("LOCK")))
    });
    Some(locked)
}

/// Splits a stream into lines, dropping any that is too long.
#[derive(Debug, Default)]
struct Lines {
    pending: Vec<u8>,
    dropping: bool,
}

impl Lines {
    fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        let mut lines = Vec::new();
        for &byte in bytes {
            if byte == b'\n' {
                if !self.dropping && !self.pending.is_empty() {
                    lines.push(String::from_utf8_lossy(&self.pending).into_owned());
                }
                self.pending.clear();
                self.dropping = false;
            } else if self.pending.len() < MAX_LINE {
                self.pending.push(byte);
            } else {
                self.dropping = true;
                self.pending.clear();
            }
        }
        lines
    }
}

/// Finds Hyprland's socket directories.
#[derive(Clone, Debug)]
pub struct Locator {
    runtime: PathBuf,
    signature: Option<String>,
}

impl Locator {
    /// A locator that looks in `runtime/hypr`, preferring the instance named
    /// `signature` (what `HYPRLAND_INSTANCE_SIGNATURE` holds).
    #[must_use]
    pub fn new(runtime: PathBuf, signature: Option<String>) -> Self {
        Self { runtime, signature }
    }

    /// The locator for this process's environment, or none if there is no
    /// runtime directory to look in.
    #[must_use]
    pub fn from_process() -> Option<Self> {
        let runtime = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
        let signature = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok();
        Some(Self::new(runtime, signature))
    }

    /// The instance directories to try, in order: the one the environment
    /// names, then any others with an event socket, the newest first. The
    /// environment can be out of date after the compositor restarts.
    #[must_use]
    pub fn candidates(&self) -> Vec<PathBuf> {
        let base = self.runtime.join("hypr");
        let mut found = Vec::new();
        let named = self
            .signature
            .as_deref()
            .filter(|s| !s.is_empty() && !s.contains('/'));
        if let Some(signature) = named {
            found.push(base.join(signature));
        }
        let Ok(entries) = std::fs::read_dir(&base) else {
            return found;
        };
        let mut others: Vec<(SystemTime, PathBuf)> = entries
            .filter_map(Result::ok)
            .take(MAX_INSTANCES)
            .map(|entry| entry.path())
            .filter(|dir| dir.join(".socket2.sock").exists() && !found.contains(dir))
            .map(|dir| {
                let made = std::fs::metadata(&dir).and_then(|m| m.modified());
                (made.unwrap_or(SystemTime::UNIX_EPOCH), dir)
            })
            .collect();
        others.sort_by_key(|(made, _)| std::cmp::Reverse(*made));
        found.extend(others.into_iter().map(|(_, dir)| dir));
        found
    }
}

/// Connect to a Unix socket without ever waiting on it. A compositor whose
/// socket is not being served has a full queue of connections, and an
/// ordinary connect would wait for room in it for as long as that lasted.
fn connect_unix(path: &Path) -> io::Result<UnixStream> {
    let address = SocketAddrUnix::new(path).map_err(io::Error::from)?;
    let socket = socket_with(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
        None,
    )
    .map_err(io::Error::from)?;
    match connect(&socket, &address) {
        Ok(()) => {}
        Err(Errno::AGAIN | Errno::INPROGRESS) => {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the socket is not accepting connections",
            ));
        }
        Err(errno) => return Err(io::Error::from(errno)),
    }
    let stream = UnixStream::from(socket);
    stream.set_nonblocking(false)?;
    Ok(stream)
}

/// Ask the request socket in `instance` one question and return its answer.
fn request(instance: &Path, command: &str) -> io::Result<String> {
    let mut stream = connect_unix(&instance.join(".socket.sock"))?;
    stream.set_read_timeout(Some(REQUEST_TIMEOUT))?;
    stream.set_write_timeout(Some(REQUEST_TIMEOUT))?;
    stream.write_all(command.as_bytes())?;
    let mut reply = Vec::new();
    stream.take(MAX_REPLY).read_to_end(&mut reply)?;
    Ok(String::from_utf8_lossy(&reply).into_owned())
}

/// Whether the session in the Hyprland instance at `instance` is locked, as
/// the compositor says. For `steward doctor`.
///
/// # Errors
///
/// When the compositor cannot be asked, or does not answer with a monitor list.
pub fn session_locked(instance: &Path) -> Result<bool, String> {
    let reply = request(instance, "j/monitors").map_err(|why| why.to_string())?;
    parse_locked(&reply).ok_or_else(|| "the monitor list was not understood".to_string())
}

fn after(delay: Duration) -> Instant {
    let now = Instant::now();
    now.checked_add(delay).unwrap_or(now)
}

/// A live connection to one Hyprland instance.
#[derive(Debug)]
struct Session {
    instance: PathBuf,
    events: UnixStream,
    lines: Lines,
    focus: Focus,
    locked: bool,
    next_lock_check: Instant,
}

impl Session {
    /// Connect to the instance, then ask what has focus and whether the
    /// session is locked. The events are subscribed to first, so nothing
    /// that happens during the questions is missed.
    fn open(
        instance: &Path,
        track_titles: bool,
        lock_poll: Duration,
    ) -> Result<(Self, Vec<Signal>), String> {
        let events = connect_unix(&instance.join(".socket2.sock"))
            .map_err(|why| format!("cannot connect to the event socket: {why}"))?;
        let mut focus = Focus::new(track_titles);
        let reply = request(instance, "j/activewindow")
            .map_err(|why| format!("cannot ask what has focus: {why}"))?;
        let mut signals = vec![focus.take_reply(&reply)?];
        let locked = request(instance, "j/monitors")
            .ok()
            .and_then(|reply| parse_locked(&reply))
            .unwrap_or(false);
        if locked {
            signals.push(Signal::Locked(true));
        }
        let session = Self {
            instance: instance.to_path_buf(),
            events,
            lines: Lines::default(),
            focus,
            locked,
            next_lock_check: after(lock_poll),
        };
        Ok((session, signals))
    }

    /// Wait up to `wait` for events and report what they come to.
    fn read(&mut self, wait: Duration, lock_poll: Duration) -> Result<Vec<Signal>, String> {
        let until_lock = self
            .next_lock_check
            .saturating_duration_since(Instant::now());
        let timeout = wait.min(until_lock).max(Duration::from_millis(1));
        self.events
            .set_read_timeout(Some(timeout))
            .map_err(|why| why.to_string())?;
        let mut chunk = [0_u8; READ_CHUNK];
        let mut signals = Vec::new();
        match self.events.read(&mut chunk) {
            Ok(0) => return Err("the event socket closed".to_string()),
            Ok(count) => {
                let bytes = chunk.get(..count).unwrap_or_default();
                for line in self.lines.push(bytes) {
                    let signal = parse_event(&line).and_then(|event| self.focus.apply(event));
                    signals.extend(signal);
                }
            }
            Err(why)
                if matches!(
                    why.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(why) => return Err(why.to_string()),
        }
        self.check_lock(lock_poll, &mut signals);
        Ok(signals)
    }

    fn check_lock(&mut self, lock_poll: Duration, signals: &mut Vec<Signal>) {
        if Instant::now() < self.next_lock_check {
            return;
        }
        self.next_lock_check = after(lock_poll);
        let locked = request(&self.instance, "j/monitors")
            .ok()
            .and_then(|reply| parse_locked(&reply));
        if let Some(locked) = locked.filter(|locked| *locked != self.locked) {
            self.locked = locked;
            signals.push(Signal::Locked(locked));
        }
    }
}

enum Link {
    Down { retry_at: Instant },
    Up(Box<Session>),
}

/// The Hyprland source.
pub struct Hyprland {
    locator: Locator,
    track_titles: bool,
    backoff: Backoff,
    lock_poll: Duration,
    link: Link,
    queue: VecDeque<Item>,
    said_down: bool,
}

impl Hyprland {
    /// A source that looks for Hyprland with `locator`. It has not connected
    /// yet; the first [`Source::poll`] does.
    #[must_use]
    pub fn new(locator: Locator, track_titles: bool) -> Self {
        Self {
            locator,
            track_titles,
            backoff: Backoff::standard(),
            lock_poll: LOCK_POLL,
            link: Link::Down {
                retry_at: Instant::now(),
            },
            queue: VecDeque::new(),
            said_down: false,
        }
    }

    /// The same source with its own waits between tries and between looks at
    /// the lock, for tests that cannot spare seconds.
    #[must_use]
    pub fn with_timing(mut self, backoff: Backoff, lock_poll: Duration) -> Self {
        self.backoff = backoff;
        self.lock_poll = lock_poll;
        self
    }

    /// The source for this process's environment.
    ///
    /// # Errors
    ///
    /// When there is no runtime directory to look for Hyprland in.
    pub fn from_process(track_titles: bool) -> Result<Self, SourceError> {
        let locator = Locator::from_process().ok_or_else(|| SourceError::Unavailable {
            why: "XDG_RUNTIME_DIR is not set, so Hyprland cannot be found".into(),
            instead: "nothing can be recorded",
        })?;
        Ok(Self::new(locator, track_titles))
    }

    fn connect(&self) -> Result<(Session, Vec<Signal>), String> {
        let mut last = "no Hyprland instance was found".to_string();
        for instance in self.locator.candidates() {
            match Session::open(&instance, self.track_titles, self.lock_poll) {
                Ok(opened) => return Ok(opened),
                Err(why) => last = format!("{}: {why}", instance.display()),
            }
        }
        Err(last)
    }

    fn try_connect(&mut self) {
        match self.connect() {
            Ok((session, signals)) => {
                self.backoff.reset();
                self.said_down = false;
                self.queue.push_back(Item::Note(Note::Connected {
                    source: NAME,
                    detail: session.instance.display().to_string(),
                }));
                self.queue.extend(signals.into_iter().map(Item::Signal));
                self.link = Link::Up(Box::new(session));
            }
            Err(why) => self.go_down(&why),
        }
    }

    /// The connection is gone, or never was. Nothing has focus that anyone
    /// can know of, and the lock is not known to be on.
    fn go_down(&mut self, why: &str) {
        let delay = self.backoff.failed();
        if let Link::Up(session) = &self.link {
            self.queue.push_back(Item::Signal(Signal::Focus(None)));
            if session.locked {
                self.queue.push_back(Item::Signal(Signal::Locked(false)));
            }
        }
        if !self.said_down {
            self.said_down = true;
            self.queue.push_back(Item::Note(Note::Lost {
                source: NAME,
                why: why.to_string(),
                retry_in: delay,
            }));
        }
        self.link = Link::Down {
            retry_at: after(delay),
        };
    }

    fn read(&mut self, wait: Duration) {
        let Link::Up(session) = &mut self.link else {
            return;
        };
        match session.read(wait, self.lock_poll) {
            Ok(signals) => self.queue.extend(signals.into_iter().map(Item::Signal)),
            Err(why) => self.go_down(&why),
        }
    }
}

impl Source for Hyprland {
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
            Some(at) if Instant::now() >= at => self.try_connect(),
            Some(at) => std::thread::sleep(wait.min(at.saturating_duration_since(Instant::now()))),
            None => self.read(wait),
        }
        Ok(self.queue.pop_front())
    }
}

/// What a try at reaching Hyprland found, for `steward doctor`.
#[derive(Debug)]
pub struct Probe {
    /// The instance that answered.
    pub instance: PathBuf,
    /// The class of the window that has focus, if one does.
    pub focused: Option<String>,
    /// Whether the session is locked, or why that could not be told.
    pub lock: Result<bool, String>,
}

/// Reach Hyprland once, the way the source does, and report what it said.
///
/// # Errors
///
/// When no instance answers, with what went wrong with the last one tried.
pub fn probe(locator: &Locator) -> Result<Probe, String> {
    let mut last = "no Hyprland instance was found".to_string();
    for instance in locator.candidates() {
        match Session::open(&instance, false, LOCK_POLL) {
            Ok((_, signals)) => {
                let focused = signals.iter().find_map(|signal| match signal {
                    Signal::Focus(Some(window)) => Some(window.app.clone()),
                    _ => None,
                });
                let lock = session_locked(&instance);
                return Ok(Probe {
                    instance,
                    focused,
                    lock,
                });
            }
            Err(why) => last = format!("{}: {why}", instance.display()),
        }
    }
    Err(last)
}

/// What a person is told about where Hyprland was looked for, for
/// `steward doctor`.
#[must_use]
pub fn describe(locator: &Locator) -> OsString {
    let candidates = locator.candidates();
    if candidates.is_empty() {
        return OsString::from("no Hyprland instance found");
    }
    let mut text = OsString::new();
    for (index, dir) in candidates.iter().enumerate() {
        if index > 0 {
            text.push(", ");
        }
        text.push(dir.as_os_str());
    }
    text
}

#[cfg(test)]
mod tests;
