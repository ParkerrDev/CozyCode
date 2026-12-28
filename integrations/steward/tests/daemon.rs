//! The real daemon, against a Hyprland that is only a pair of Unix sockets in
//! a temporary directory, fed event lines by the test.
//!
//! Each test runs the program as a person's session would: its own
//! runtime, data and settings directories, no Wayland display (so presence
//! is the fallback of counting the person as present), and a Hyprland that
//! says what the test tells it to. Afterwards it reads the database the way
//! the commands do.

#[cfg(test)]
mod support {
    use std::io::{Read as _, Write as _};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{self, Sender};
    use std::sync::{Arc, Mutex};
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

    pub const SIGNATURE: &str = "fake_1_1";

    /// A directory tree for one run of the daemon.
    pub struct Sandbox {
        pub dir: tempfile::TempDir,
    }

    impl Sandbox {
        pub fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            for name in ["run", "data", "config", "home", "bin"] {
                std::fs::create_dir_all(dir.path().join(name)).unwrap();
            }
            Self { dir }
        }

        pub fn path(&self, name: &str) -> PathBuf {
            self.dir.path().join(name)
        }

        pub fn status_file(&self) -> PathBuf {
            self.path("run/steward/status.json")
        }

        pub fn database(&self) -> PathBuf {
            self.path("data/steward/steward.db")
        }

        /// The program, with the sandbox as its whole world.
        pub fn command(&self, arguments: &[&str]) -> Command {
            let mut command = Command::new(env!("CARGO_BIN_EXE_steward"));
            command
                .args(arguments)
                .env_clear()
                .env("HOME", self.path("home"))
                .env("XDG_RUNTIME_DIR", self.path("run"))
                .env("XDG_DATA_HOME", self.path("data"))
                .env("XDG_CONFIG_HOME", self.path("config"))
                .env("HYPRLAND_INSTANCE_SIGNATURE", SIGNATURE)
                .env(
                    "PATH",
                    format!("{}:/usr/bin:/bin", self.path("bin").display()),
                )
                .stdin(Stdio::null());
            command
        }

        pub fn run(&self, arguments: &[&str]) -> (bool, String, String) {
            let output = self.command(arguments).output().unwrap();
            (
                output.status.success(),
                String::from_utf8_lossy(&output.stdout).into_owned(),
                String::from_utf8_lossy(&output.stderr).into_owned(),
            )
        }

        pub fn daemon(&self) -> Daemon {
            let log = self.path("daemon.log");
            let child = self
                .command(&["daemon"])
                .stdout(Stdio::null())
                .stderr(std::fs::File::create(&log).unwrap())
                .spawn()
                .unwrap();
            Daemon { child, log }
        }
    }

    /// A running daemon, killed if the test does not end it first.
    pub struct Daemon {
        child: Child,
        log: PathBuf,
    }

    impl Daemon {
        pub fn log(&self) -> String {
            std::fs::read_to_string(&self.log).unwrap_or_default()
        }

        /// Ask it to stop, as systemd does, and wait for it to.
        pub fn terminate(&mut self) -> bool {
            let pid = self.child.id().to_string();
            Command::new("kill").args(["-TERM", &pid]).status().unwrap();
            let deadline = after(Duration::from_secs(10));
            while Instant::now() < deadline {
                if let Some(status) = self.child.try_wait().unwrap() {
                    return status.success();
                }
                thread::sleep(Duration::from_millis(20));
            }
            false
        }

        pub fn exited(&mut self, within: Duration) -> Option<bool> {
            let deadline = after(within);
            while Instant::now() < deadline {
                if let Some(status) = self.child.try_wait().unwrap() {
                    return Some(status.success());
                }
                thread::sleep(Duration::from_millis(20));
            }
            None
        }
    }

    impl Drop for Daemon {
        fn drop(&mut self) {
            self.child.kill().ok();
            self.child.wait().ok();
        }
    }

    pub fn after(delay: Duration) -> Instant {
        let now = Instant::now();
        now.checked_add(delay).unwrap_or(now)
    }

    /// Wait up to `within` for `check` to be true.
    pub fn wait_for(within: Duration, mut check: impl FnMut() -> bool) -> bool {
        let deadline = after(within);
        while Instant::now() < deadline {
            if check() {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }
        check()
    }

    /// What the fake's event socket is told to send.
    struct Line(String);

    /// Hyprland's two sockets, served by threads.
    pub struct FakeHyprland {
        commands: Sender<Line>,
        stop: Arc<AtomicBool>,
        threads: Vec<JoinHandle<()>>,
    }

    impl FakeHyprland {
        pub fn start(runtime: &Path, active: &str) -> Self {
            let instance = runtime.join("hypr").join(SIGNATURE);
            std::fs::create_dir_all(&instance).unwrap();
            // A restarted compositor finds its old sockets still there.
            std::fs::remove_file(instance.join(".socket.sock")).ok();
            std::fs::remove_file(instance.join(".socket2.sock")).ok();
            let requests = UnixListener::bind(instance.join(".socket.sock")).unwrap();
            let events = UnixListener::bind(instance.join(".socket2.sock")).unwrap();
            requests.set_nonblocking(true).unwrap();
            events.set_nonblocking(true).unwrap();
            let active = Arc::new(Mutex::new(active.to_string()));
            let stop = Arc::new(AtomicBool::new(false));
            let (commands, receiver) = mpsc::channel::<Line>();
            let answers = active.clone();
            let flag = stop.clone();
            let request_thread = thread::spawn(move || {
                while !flag.load(Ordering::SeqCst) {
                    let Ok((mut stream, _)) = requests.accept() else {
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    };
                    stream.set_nonblocking(false).unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_secs(1)))
                        .unwrap();
                    let mut asked = [0_u8; 256];
                    let count = stream.read(&mut asked).unwrap_or(0);
                    let reply = match asked.get(..count) {
                        Some(b"j/activewindow") => answers.lock().unwrap().clone(),
                        Some(b"j/monitors") => {
                            r#"[{"solitaryBlockedBy":["WINDOWED"]}]"#.to_string()
                        }
                        _ => "unknown request".to_string(),
                    };
                    stream.write_all(reply.as_bytes()).ok();
                }
            });
            let flag = stop.clone();
            let event_thread = thread::spawn(move || {
                let mut connected: Option<UnixStream> = None;
                while !flag.load(Ordering::SeqCst) {
                    if let Ok((stream, _)) = events.accept() {
                        connected = Some(stream);
                    }
                    if let Ok(Line(line)) = receiver.recv_timeout(Duration::from_millis(2))
                        && let Some(stream) = connected.as_mut()
                    {
                        stream.write_all(line.as_bytes()).ok();
                    }
                }
            });
            Self {
                commands,
                stop,
                threads: vec![request_thread, event_thread],
            }
        }

        pub fn send(&self, line: &str) {
            self.commands.send(Line(format!("{line}\n"))).unwrap();
        }

        /// The compositor goes away: its sockets close and nothing listens.
        pub fn stop(mut self) {
            self.stop.store(true, Ordering::SeqCst);
            for thread in self.threads.drain(..) {
                thread.join().unwrap();
            }
        }
    }

    pub fn window(class: &str) -> String {
        format!(r#"{{"address":"0x1","class":"{class}","title":"a title"}}"#)
    }
}

#[cfg(test)]
mod tests {
    use super::support::{FakeHyprland, Sandbox, wait_for, window};
    use std::thread;
    use std::time::Duration;
    use steward::status;
    use steward::store::Reader;
    use steward::time::Day;

    const LONG: Duration = Duration::from_secs(10);

    fn app_is(sandbox: &Sandbox, wanted: Option<&str>) -> bool {
        status::read(&sandbox.status_file())
            .ok()
            .flatten()
            .is_some_and(|status| status.running && status.app.as_deref() == wanted)
    }

    #[test]
    fn a_session_is_recorded_and_the_commands_read_it_back() {
        let sandbox = Sandbox::new();
        let hyprland = FakeHyprland::start(&sandbox.path("run"), &window("kitty"));
        let mut daemon = sandbox.daemon();
        assert!(
            wait_for(LONG, || app_is(&sandbox, Some("kitty"))),
            "{}",
            daemon.log()
        );

        thread::sleep(Duration::from_millis(1_500));
        hyprland.send("activewindow>>firefox,A page, with a comma");
        assert!(
            wait_for(LONG, || app_is(&sandbox, Some("firefox"))),
            "{}",
            daemon.log()
        );
        thread::sleep(Duration::from_millis(1_500));
        hyprland.send("activewindow>>,");
        assert!(
            wait_for(LONG, || app_is(&sandbox, None)),
            "{}",
            daemon.log()
        );

        check_live_status(&sandbox);
        assert!(
            daemon.terminate(),
            "it should stop cleanly: {}",
            daemon.log()
        );
        let stopped = status::read(&sandbox.status_file()).unwrap().unwrap();
        assert!(!stopped.running, "the last word is that it stopped");
        check_database(&sandbox, &stopped.date);
        check_commands_after(&sandbox);
        hyprland.stop();
    }

    /// While the daemon runs, the status command gives its own answer.
    fn check_live_status(sandbox: &Sandbox) {
        let (ok, json, _) = sandbox.run(&["status", "--json"]);
        assert!(ok, "{json}");
        let status: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(status["schema"], 1);
        assert_eq!(status["running"], true);
        // No Wayland display, so no one is ever away.
        assert_eq!(status["present"], true);
        assert_eq!(status["app"], serde_json::Value::Null);
        assert!(status["today_seconds"].as_u64().unwrap() >= 2, "{json}");
        let tops: Vec<_> = status["top_apps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|app| app["app"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(tops.len(), 2, "{json}");
        assert!(tops.contains(&"kitty".to_string()) && tops.contains(&"firefox".to_string()));
    }

    /// The database holds both spans, with no title among them.
    fn check_database(sandbox: &Sandbox, date: &str) {
        let reader = Reader::open(&sandbox.database()).unwrap();
        let today = Day::parse(date).unwrap();
        let totals = reader.totals_by_app(today, today).unwrap();
        let seconds = |app: &str| {
            totals
                .iter()
                .find(|total| total.app == app)
                .map(|total| total.millis / 1_000)
        };
        assert!((1..=6).contains(&seconds("kitty").unwrap()), "{totals:?}");
        assert!((1..=6).contains(&seconds("firefox").unwrap()), "{totals:?}");
        let conn = rusqlite::Connection::open(sandbox.database()).unwrap();
        let titled: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM span WHERE title IS NOT NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(titled, 0, "titles are not stored unless asked for");
    }

    /// With the daemon stopped, the commands still show what it recorded.
    fn check_commands_after(sandbox: &Sandbox) {
        let (ok, text, _) = sandbox.run(&["today"]);
        assert!(ok);
        assert!(text.contains("kitty") && text.contains("firefox"), "{text}");
        let (_, json, _) = sandbox.run(&["status", "--json"]);
        let status: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(status["running"], false);
        assert!(status["today_seconds"].as_u64().unwrap() >= 2, "{json}");
    }

    #[test]
    fn a_second_daemon_is_turned_away() {
        let sandbox = Sandbox::new();
        let hyprland = FakeHyprland::start(&sandbox.path("run"), &window("kitty"));
        let mut first = sandbox.daemon();
        assert!(
            wait_for(LONG, || app_is(&sandbox, Some("kitty"))),
            "{}",
            first.log()
        );
        let mut second = sandbox.daemon();
        assert_eq!(second.exited(LONG), Some(false), "{}", second.log());
        assert!(second.log().contains("already running"), "{}", second.log());
        assert!(first.terminate());
        hyprland.stop();
    }

    #[test]
    fn a_compositor_that_goes_away_and_comes_back_is_found_again() {
        let sandbox = Sandbox::new();
        let hyprland = FakeHyprland::start(&sandbox.path("run"), &window("kitty"));
        let mut daemon = sandbox.daemon();
        assert!(
            wait_for(LONG, || app_is(&sandbox, Some("kitty"))),
            "{}",
            daemon.log()
        );

        // It goes away: nothing is focused any more, and the daemon says so.
        hyprland.stop();
        assert!(
            wait_for(LONG, || app_is(&sandbox, None)),
            "{}",
            daemon.log()
        );
        assert!(
            wait_for(LONG, || daemon.log().contains("hyprland: not reachable")),
            "{}",
            daemon.log()
        );

        // It comes back with something else focused.
        let back = FakeHyprland::start(&sandbox.path("run"), &window("code"));
        assert!(
            wait_for(Duration::from_secs(20), || app_is(&sandbox, Some("code"))),
            "{}",
            daemon.log()
        );
        assert!(
            daemon.log().contains("hyprland: connected"),
            "{}",
            daemon.log()
        );
        assert!(daemon.terminate(), "{}", daemon.log());
        back.stop();
    }

    #[test]
    fn a_limit_is_announced_once_through_notify_send() {
        use std::os::unix::fs::PermissionsExt as _;
        use steward::span::Span;
        use steward::store::Store;
        use steward::time::{Calendar, Clock as _, SystemClock};
        let sandbox = Sandbox::new();
        let log = sandbox.path("notifications");
        let program = sandbox.path("bin/notify-send");
        std::fs::write(
            &program,
            format!(
                "#!/bin/sh\nprintf '%s|%s\\n' \"$4\" \"$5\" >> '{}'\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (ok, _, _) = sandbox.run(&["limit", "kitty", "1"]);
        assert!(ok);
        // Today already holds 57 seconds of kitty, so a few more reach the minute.
        let now = SystemClock.now();
        let store = Store::open(&sandbox.database()).unwrap();
        let earlier = Span {
            app: "kitty".into(),
            title: None,
            start: now - 3_600_000,
            end: now - 3_600_000 + 57_000,
        };
        store
            .insert(&earlier, Calendar::system().day_of(now))
            .unwrap();
        drop(store);
        let hyprland = FakeHyprland::start(&sandbox.path("run"), &window("kitty"));
        let mut daemon = sandbox.daemon();
        assert!(
            wait_for(Duration::from_secs(40), || {
                std::fs::read_to_string(&log).is_ok_and(|text| text.contains("kitty"))
            }),
            "{}",
            daemon.log()
        );
        // However long it goes on, it is said once.
        thread::sleep(Duration::from_secs(11));
        let sent = std::fs::read_to_string(&log).unwrap();
        assert_eq!(sent.lines().count(), 1, "{sent}");
        assert!(sent.starts_with("Screen time limit: kitty|"), "{sent}");
        assert!(
            daemon.log().contains("kitty passed its limit of 1 min"),
            "{}",
            daemon.log()
        );
        assert!(daemon.terminate());
        hyprland.stop();
    }
}
