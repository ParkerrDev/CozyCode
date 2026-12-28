use super::*;
use std::os::unix::net::UnixListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

/// What the fake compositor's event socket is told to do.
enum Cmd {
    Line(String),
    Close,
}

/// A stand-in for Hyprland: two sockets in a temporary runtime directory.
/// The request socket answers `j/activewindow` and `j/monitors` from
/// replies the test can change; the event socket sends the lines it is given.
struct Fake {
    runtime: tempfile::TempDir,
    active: Arc<Mutex<String>>,
    monitors: Arc<Mutex<String>>,
    commands: Sender<Cmd>,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

const SIGNATURE: &str = "test_1_1";
const KITTY: &str = r#"{"address":"0xAB12","class":"kitty","title":"~/work, here"}"#;
const UNLOCKED: &str = r#"[{"name":"eDP-2","solitaryBlockedBy":["WINDOWED","CANDIDATE"]}]"#;
const LOCKED: &str = r#"[{"name":"eDP-2","solitaryBlockedBy":["LOCK"]}]"#;

impl Fake {
    fn start() -> Self {
        let runtime = tempfile::tempdir().unwrap();
        let instance = runtime.path().join("hypr").join(SIGNATURE);
        std::fs::create_dir_all(&instance).unwrap();
        let requests = UnixListener::bind(instance.join(".socket.sock")).unwrap();
        let events = UnixListener::bind(instance.join(".socket2.sock")).unwrap();
        requests.set_nonblocking(true).unwrap();
        events.set_nonblocking(true).unwrap();
        let active = Arc::new(Mutex::new(KITTY.to_string()));
        let monitors = Arc::new(Mutex::new(UNLOCKED.to_string()));
        let stop = Arc::new(AtomicBool::new(false));
        let (commands, receiver) = mpsc::channel();
        let threads = vec![
            serve_requests(requests, active.clone(), monitors.clone(), stop.clone()),
            serve_events(events, receiver, stop.clone()),
        ];
        Self {
            runtime,
            active,
            monitors,
            commands,
            stop,
            threads,
        }
    }

    fn source(&self, track_titles: bool) -> Hyprland {
        let locator = Locator::new(self.runtime.path().to_path_buf(), Some(SIGNATURE.into()));
        Hyprland::new(locator, track_titles).with_timing(
            Backoff::new(Duration::from_millis(10), Duration::from_millis(40)),
            Duration::from_millis(20),
        )
    }

    fn send(&self, line: &str) {
        self.commands.send(Cmd::Line(format!("{line}\n"))).unwrap();
    }

    fn close_events(&self) {
        self.commands.send(Cmd::Close).unwrap();
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        for thread in self.threads.drain(..) {
            thread.join().unwrap();
        }
    }
}

fn serve_requests(
    listener: UnixListener,
    active: Arc<Mutex<String>>,
    monitors: Arc<Mutex<String>>,
    stop: Arc<AtomicBool>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        while !stop.load(Ordering::SeqCst) {
            let Ok((mut stream, _)) = listener.accept() else {
                thread::sleep(Duration::from_millis(2));
                continue;
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(1)))
                .unwrap();
            let mut asked = [0_u8; 256];
            let count = stream.read(&mut asked).unwrap_or(0);
            let reply = match &asked[..count] {
                b"j/activewindow" => active.lock().unwrap().clone(),
                b"j/monitors" => monitors.lock().unwrap().clone(),
                _ => "unknown request".to_string(),
            };
            stream.write_all(reply.as_bytes()).unwrap();
        }
    })
}

fn serve_events(
    listener: UnixListener,
    commands: Receiver<Cmd>,
    stop: Arc<AtomicBool>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let mut connected: Option<UnixStream> = None;
        while !stop.load(Ordering::SeqCst) {
            if let Ok((stream, _)) = listener.accept() {
                connected = Some(stream);
            }
            match commands.recv_timeout(Duration::from_millis(2)) {
                Ok(Cmd::Line(line)) => {
                    if let Some(stream) = connected.as_mut() {
                        stream.write_all(line.as_bytes()).ok();
                    }
                }
                Ok(Cmd::Close) => connected = None,
                Err(_) => {}
            }
        }
    })
}

/// Poll the source until `done` has what it wants from what was reported, or
/// two seconds have gone by.
fn collect(source: &mut Hyprland, done: impl Fn(&[Item]) -> bool) -> Vec<Item> {
    let deadline = after(Duration::from_secs(2));
    let mut items = Vec::new();
    while Instant::now() < deadline && !done(&items) {
        if let Some(item) = source.poll(Duration::from_millis(20)).unwrap() {
            items.push(item);
        }
    }
    items
}

fn focus_of(app: &str) -> Item {
    Item::Signal(Signal::Focus(Some(Window::new(app))))
}

fn signals(items: &[Item]) -> Vec<Signal> {
    items
        .iter()
        .filter_map(|item| match item {
            Item::Signal(signal) => Some(signal.clone()),
            Item::Note(_) => None,
        })
        .collect()
}

#[test]
fn an_event_line_is_read_whole_with_commas_in_the_title() {
    assert_eq!(
        parse_event("activewindow>>firefox,A, B and C"),
        Some(Event::Active {
            class: "firefox".into(),
            title: "A, B and C".into()
        })
    );
    assert_eq!(
        parse_event("activewindow>>,"),
        Some(Event::Active {
            class: String::new(),
            title: String::new()
        })
    );
    assert_eq!(
        parse_event("activewindowv2>>80E6D5F0"),
        Some(Event::ActiveAddress("80e6d5f0".into()))
    );
    assert_eq!(
        parse_event("windowtitlev2>>0x80e6d5f0,New, title"),
        Some(Event::Title {
            address: "80e6d5f0".into(),
            title: "New, title".into()
        })
    );
    assert_eq!(parse_event("workspace>>2"), None);
    assert_eq!(parse_event("no separator here"), None);
}

#[test]
fn lines_are_split_out_of_chunks_and_a_runaway_line_is_dropped() {
    let mut lines = Lines::default();
    assert_eq!(lines.push(b"one>>1\ntw"), vec!["one>>1"]);
    assert_eq!(
        lines.push(b"o>>2\n\nthree>>3\n"),
        vec!["two>>2", "three>>3"]
    );
    let long = vec![b'x'; MAX_LINE * 3];
    assert_eq!(lines.push(&long), Vec::<String>::new());
    assert_eq!(lines.push(b"\nfour>>4\n"), vec!["four>>4"]);
}

#[test]
fn a_reply_with_no_window_means_nothing_has_focus() {
    let mut focus = Focus::new(false);
    for reply in ["{}", "", "Invalid", "{\"class\":\"\"}"] {
        assert_eq!(focus.take_reply(reply), Ok(Signal::Focus(None)), "{reply}");
    }
    assert!(focus.take_reply("not json").is_err());
}

#[test]
fn titles_are_kept_only_when_asked_for_and_only_for_the_focused_window() {
    let mut off = Focus::new(false);
    off.take_reply(KITTY).unwrap();
    assert_eq!(
        off.apply(Event::Active {
            class: "kitty".into(),
            title: "secret".into()
        }),
        Some(Signal::Focus(Some(Window::new("kitty"))))
    );
    let mut on = Focus::new(true);
    assert_eq!(
        on.take_reply(KITTY),
        Ok(Signal::Focus(Some(
            Window::new("kitty").titled("~/work, here")
        )))
    );
    // A title change for another window is not ours.
    assert_eq!(
        on.apply(Event::Title {
            address: "ffff".into(),
            title: "x".into()
        }),
        None
    );
    assert_eq!(
        on.apply(Event::Title {
            address: "ab12".into(),
            title: "new".into()
        }),
        Some(Signal::Focus(Some(Window::new("kitty").titled("new"))))
    );
}

#[test]
fn what_has_focus_is_asked_once_then_followed_from_the_events() {
    let fake = Fake::start();
    let mut source = fake.source(false);
    let items = collect(&mut source, |items| !signals(items).is_empty());
    assert!(
        matches!(items[0], Item::Note(Note::Connected { .. })),
        "{items:?}"
    );
    assert_eq!(
        signals(&items),
        vec![Signal::Focus(Some(Window::new("kitty")))]
    );

    fake.send("workspace>>3");
    fake.send("activewindow>>firefox,Some page, with a comma");
    fake.send("activewindowv2>>1234");
    fake.send("activewindow>>,");
    let items = collect(&mut source, |items| signals(items).len() >= 2);
    assert_eq!(
        signals(&items),
        vec![
            Signal::Focus(Some(Window::new("firefox"))),
            Signal::Focus(None)
        ]
    );
    assert_eq!(source.name(), "hyprland");
}

#[test]
fn with_titles_on_a_change_of_title_is_a_change_of_focus() {
    let fake = Fake::start();
    let mut source = fake.source(true);
    collect(&mut source, |items| !signals(items).is_empty());
    fake.send("activewindow>>firefox,first");
    fake.send("activewindowv2>>00AA");
    fake.send("windowtitlev2>>00bb,somewhere else");
    fake.send("windowtitlev2>>00aa,second");
    let items = collect(&mut source, |items| signals(items).len() >= 2);
    assert_eq!(
        signals(&items),
        vec![
            Signal::Focus(Some(Window::new("firefox").titled("first"))),
            Signal::Focus(Some(Window::new("firefox").titled("second"))),
        ]
    );
}

#[test]
fn a_lost_compositor_ends_focus_and_a_returning_one_is_found_again() {
    let fake = Fake::start();
    let mut source = fake.source(false);
    collect(&mut source, |items| !signals(items).is_empty());
    // The compositor goes away and comes back with something else focused.
    *fake.active.lock().unwrap() = r#"{"class":"code","title":"x","address":"0x1"}"#.to_string();
    fake.close_events();
    let items = collect(&mut source, |items| {
        signals(items).contains(&Signal::Focus(Some(Window::new("code"))))
    });
    // Nothing has focus once the connection is gone, and the person is told;
    // then the source reconnects by itself and asks again.
    assert_eq!(
        signals(&items).first(),
        Some(&Signal::Focus(None)),
        "{items:?}"
    );
    assert!(
        items
            .iter()
            .any(|item| matches!(item, Item::Note(Note::Lost { .. }))),
        "{items:?}"
    );
    assert!(
        items
            .iter()
            .any(|item| matches!(item, Item::Note(Note::Connected { .. }))),
        "{items:?}"
    );
    assert!(items.contains(&focus_of("code")));
}

#[test]
fn no_compositor_at_all_is_said_once_and_retried_without_error() {
    let runtime = tempfile::tempdir().unwrap();
    let locator = Locator::new(runtime.path().to_path_buf(), Some("none".into()));
    let mut source = Hyprland::new(locator, false).with_timing(
        Backoff::new(Duration::from_millis(5), Duration::from_millis(10)),
        LOCK_POLL,
    );
    let mut notes = 0;
    for _ in 0..20 {
        if let Some(Item::Note(Note::Lost { .. })) = source.poll(Duration::from_millis(5)).unwrap()
        {
            notes += 1;
        }
    }
    assert_eq!(notes, 1);
}

#[test]
fn a_locked_session_is_noticed_and_so_is_the_unlock() {
    let fake = Fake::start();
    let mut source = fake.source(false);
    collect(&mut source, |items| !signals(items).is_empty());
    *fake.monitors.lock().unwrap() = LOCKED.to_string();
    let items = collect(&mut source, |items| {
        signals(items).contains(&Signal::Locked(true))
    });
    assert!(signals(&items).contains(&Signal::Locked(true)), "{items:?}");
    *fake.monitors.lock().unwrap() = UNLOCKED.to_string();
    let items = collect(&mut source, |items| {
        signals(items).contains(&Signal::Locked(false))
    });
    assert!(
        signals(&items).contains(&Signal::Locked(false)),
        "{items:?}"
    );
}

#[test]
fn a_session_already_locked_when_connecting_is_said_at_once() {
    let fake = Fake::start();
    *fake.monitors.lock().unwrap() = LOCKED.to_string();
    let mut source = fake.source(false);
    let items = collect(&mut source, |items| signals(items).len() >= 2);
    assert_eq!(
        signals(&items),
        vec![
            Signal::Focus(Some(Window::new("kitty"))),
            Signal::Locked(true)
        ]
    );
    assert_eq!(
        session_locked(&fake.runtime.path().join("hypr").join(SIGNATURE)),
        Ok(true)
    );
}

#[test]
fn the_instance_the_environment_names_is_tried_first_then_the_newest_other() {
    let runtime = tempfile::tempdir().unwrap();
    let hypr = runtime.path().join("hypr");
    for name in ["old", "new", "named", "no-sockets"] {
        std::fs::create_dir_all(hypr.join(name)).unwrap();
    }
    for name in ["old", "new"] {
        UnixListener::bind(hypr.join(name).join(".socket2.sock")).unwrap();
        thread::sleep(Duration::from_millis(15));
    }
    let locator = Locator::new(runtime.path().to_path_buf(), Some("named".into()));
    let names: Vec<_> = locator
        .candidates()
        .into_iter()
        .map(|dir| dir.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["named", "new", "old"]);
    assert!(describe(&locator).to_string_lossy().contains("named"));
    let nobody = Locator::new(runtime.path().join("elsewhere"), None);
    assert_eq!(nobody.candidates(), Vec::<PathBuf>::new());
    assert_eq!(
        describe(&nobody),
        OsString::from("no Hyprland instance found")
    );
}

#[test]
fn a_socket_nobody_serves_fails_at_once_instead_of_waiting() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.sock");
    // A listener that holds almost nothing and never accepts: once its queue
    // is full, connecting must come back with an error and not wait for room.
    let listener = socket_with(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::CLOEXEC,
        None,
    )
    .unwrap();
    rustix::net::bind(&listener, &SocketAddrUnix::new(&path).unwrap()).unwrap();
    rustix::net::listen(&listener, 0).unwrap();
    let started = Instant::now();
    let mut held = Vec::new();
    let mut error = None;
    for _ in 0..8 {
        match connect_unix(&path) {
            Ok(stream) => held.push(stream),
            Err(why) => {
                error = Some(why);
                break;
            }
        }
    }
    let error = error.expect("the queue should fill");
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert!(started.elapsed() < Duration::from_secs(1));
}
