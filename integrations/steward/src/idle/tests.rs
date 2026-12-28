//! The presence source against a compositor that is only a few objects in a
//! thread: a seat, and (unless the test leaves it out) the idle notifier,
//! which the test tells when to say "idled" and "resumed".

use super::*;
use std::io::Write as _;
use std::os::fd::AsFd as _;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use wayland_protocols::ext::idle_notify::v1::server::ext_idle_notification_v1::{
    self as server_notification, ExtIdleNotificationV1 as ServerNotification,
};
use wayland_protocols::ext::idle_notify::v1::server::ext_idle_notifier_v1::{
    self as server_notifier, ExtIdleNotifierV1 as ServerNotifier,
};
use wayland_server::protocol::wl_seat::{self, WlSeat as ServerSeat};
use wayland_server::{
    Client, DataInit, Dispatch, Display, DisplayHandle, GlobalDispatch, New, backend::ClientData,
};

/// What the test tells the fake compositor.
enum Say {
    Idled,
    Resumed,
}

#[derive(Default)]
struct Fake {
    notifications: Vec<ServerNotification>,
    timeouts: Arc<Mutex<Vec<u32>>>,
}

struct Anyone;
impl ClientData for Anyone {}

impl GlobalDispatch<ServerSeat, ()> for Fake {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        seat: New<ServerSeat>,
        (): &(),
        init: &mut DataInit<'_, Self>,
    ) {
        init.init(seat, ());
    }
}

impl Dispatch<ServerSeat, ()> for Fake {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ServerSeat,
        _: wl_seat::Request,
        (): &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}

impl GlobalDispatch<ServerNotifier, ()> for Fake {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        notifier: New<ServerNotifier>,
        (): &(),
        init: &mut DataInit<'_, Self>,
    ) {
        init.init(notifier, ());
    }
}

impl Dispatch<ServerNotifier, ()> for Fake {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ServerNotifier,
        request: server_notifier::Request,
        (): &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        if let server_notifier::Request::GetIdleNotification { id, timeout, .. } = request {
            state.notifications.push(init.init(id, ()));
            state.timeouts.lock().unwrap().push(timeout);
        }
    }
}

impl Dispatch<ServerNotification, ()> for Fake {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ServerNotification,
        _: server_notification::Request,
        (): &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}

/// A running fake compositor and the client's end of its socket.
struct Compositor {
    client: Option<UnixStream>,
    say: Sender<Say>,
    timeouts: Arc<Mutex<Vec<u32>>>,
    stop: Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl Compositor {
    fn start(offers_idle_notify: bool) -> Self {
        let (client, server) = UnixStream::pair().unwrap();
        let (say, told) = mpsc::channel();
        let (stop, stopped) = mpsc::channel();
        let state = Fake::default();
        let timeouts = state.timeouts.clone();
        let thread =
            thread::spawn(move || serve(server, state, offers_idle_notify, &told, &stopped));
        Self {
            client: Some(client),
            say,
            timeouts,
            stop,
            thread: Some(thread),
        }
    }

    /// A connector that hands the client its end of the socket, once.
    fn connector(&mut self) -> Connector {
        let mut end = self.client.take();
        Box::new(move || {
            let stream = end
                .take()
                .ok_or_else(|| Failure::Unreachable("no compositor".to_string()))?;
            Connection::from_socket(stream).map_err(|why| Failure::Unreachable(format!("{why}")))
        })
    }
}

impl Drop for Compositor {
    fn drop(&mut self) {
        self.stop.send(()).ok();
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
    }
}

fn serve(
    stream: UnixStream,
    mut state: Fake,
    offers_idle_notify: bool,
    told: &Receiver<Say>,
    stopped: &Receiver<()>,
) {
    let mut display = Display::<Fake>::new().unwrap();
    let mut handle = display.handle();
    handle.create_global::<Fake, ServerSeat, ()>(1, ());
    if offers_idle_notify {
        handle.create_global::<Fake, ServerNotifier, ()>(1, ());
    }
    handle.insert_client(stream, Arc::new(Anyone)).unwrap();
    while stopped.try_recv().is_err() {
        display.dispatch_clients(&mut state).unwrap();
        if let Ok(word) = told.try_recv() {
            for notification in &state.notifications {
                match word {
                    Say::Idled => notification.idled(),
                    Say::Resumed => notification.resumed(),
                }
            }
        }
        display.flush_clients().unwrap();
        thread::sleep(Duration::from_millis(2));
    }
}

/// Poll the source until it has handed back `count` items, or two seconds go by.
fn items(source: &mut WaylandIdle, count: usize) -> Vec<Item> {
    let deadline = Instant::now().checked_add(Duration::from_secs(2)).unwrap();
    let mut got = Vec::new();
    while got.len() < count && Instant::now() < deadline {
        if let Some(item) = source.poll(Duration::from_millis(20)).unwrap() {
            got.push(item);
        }
    }
    got
}

#[test]
fn a_socket_is_readable_only_once_something_has_been_written() {
    let (mut sender, receiver) = UnixStream::pair().unwrap();
    let waited = Instant::now();
    assert!(!readable(receiver.as_fd(), Duration::from_millis(20)).unwrap());
    assert!(waited.elapsed() >= Duration::from_millis(15));
    sender.write_all(b"x").unwrap();
    assert!(readable(receiver.as_fd(), Duration::from_secs(2)).unwrap());
}

#[test]
fn the_compositor_is_asked_to_say_when_the_seat_has_been_idle_for_the_timeout() {
    let mut compositor = Compositor::start(true);
    let mut source = WaylandIdle::with_connector(Duration::from_secs(120), compositor.connector());
    let first = items(&mut source, 2);
    assert!(
        matches!(first[0], Item::Note(Note::Connected { .. })),
        "{first:?}"
    );
    assert_eq!(first[1], Item::Signal(Signal::Present(true)));
    assert_eq!(*compositor.timeouts.lock().unwrap(), vec![120_000]);
}

#[test]
fn going_idle_and_coming_back_are_reported_in_turn() {
    let mut compositor = Compositor::start(true);
    let mut source = WaylandIdle::with_connector(Duration::from_secs(60), compositor.connector());
    items(&mut source, 2);
    compositor.say.send(Say::Idled).unwrap();
    assert_eq!(
        items(&mut source, 1),
        vec![Item::Signal(Signal::Present(false))]
    );
    compositor.say.send(Say::Resumed).unwrap();
    assert_eq!(
        items(&mut source, 1),
        vec![Item::Signal(Signal::Present(true))]
    );
    compositor.say.send(Say::Idled).unwrap();
    assert_eq!(
        items(&mut source, 1),
        vec![Item::Signal(Signal::Present(false))]
    );
}

#[test]
fn a_compositor_without_the_protocol_is_said_once_and_the_source_gives_up() {
    let mut compositor = Compositor::start(false);
    let mut source = WaylandIdle::with_connector(Duration::from_secs(120), compositor.connector());
    let error = (0..50)
        .find_map(|_| source.poll(Duration::from_millis(20)).err())
        .expect("the source should say it cannot work");
    let SourceError::Unavailable { why, instead } = error;
    assert!(why.contains("ext-idle-notify-v1"), "{why}");
    assert!(instead.contains("counted as present"), "{instead}");
}

#[test]
fn a_compositor_that_goes_away_is_said_to_be_lost_and_not_silently_trusted() {
    let mut compositor = Compositor::start(true);
    let mut source = WaylandIdle::with_connector(Duration::from_secs(120), compositor.connector());
    items(&mut source, 2);
    source.backoff = Backoff::new(Duration::from_millis(5), Duration::from_millis(10));
    drop(compositor);
    let lost = items(&mut source, 1);
    assert!(matches!(lost[0], Item::Note(Note::Lost { .. })), "{lost:?}");
}

#[test]
fn without_a_display_the_source_says_so_once_and_keeps_trying() {
    let mut source = WaylandIdle::with_connector(
        Duration::from_secs(120),
        Box::new(|| Err(Failure::Unreachable("no display".to_string()))),
    );
    source.backoff = Backoff::new(Duration::from_millis(5), Duration::from_millis(10));
    let mut notes = Vec::new();
    for _ in 0..20 {
        if let Some(Item::Note(note)) = source.poll(Duration::from_millis(5)).unwrap() {
            notes.push(note);
        }
    }
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(matches!(notes[0], Note::Unavailable { .. }), "{notes:?}");
    assert!(
        notes[0].to_string().contains("counted as present"),
        "{notes:?}"
    );
}
