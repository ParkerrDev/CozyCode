use super::*;
use crate::note::Collected;
use crate::notify::Recorded;
use crate::span::Window;
use crate::store::Reader;
use crate::time::FakeClock;

/// 2026-10-10 12:00:00 UTC, a Saturday. Tests count from here.
const NOON: Millis = 1_791_633_600_000;
/// Local midnight (UTC) that follows: twelve hours later.
const MIDNIGHT: i64 = 12 * 3_600;

struct Harness {
    dir: tempfile::TempDir,
    clock: FakeClock,
    engine: Engine,
    reporter: Arc<Collected>,
    notifier: Arc<Recorded>,
    now: i64,
}

impl Harness {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let clock = FakeClock::new(NOON);
        let reporter = Arc::new(Collected::default());
        let notifier = Arc::new(Recorded::default());
        let engine = Self::engine(&dir, &clock, &reporter, &notifier, Rules::default());
        Self {
            dir,
            clock,
            engine,
            reporter,
            notifier,
            now: 0,
        }
    }

    fn engine(
        dir: &tempfile::TempDir,
        clock: &FakeClock,
        reporter: &Arc<Collected>,
        notifier: &Arc<Recorded>,
        rules: Rules,
    ) -> Engine {
        Engine::new(Parts {
            clock: Box::new(clock.clone()),
            calendar: Calendar::fixed(0),
            rules,
            store: Store::open(&dir.path().join("data/steward.db")).unwrap(),
            status_file: Some(dir.path().join("run/status.json")),
            limits_file: Some(dir.path().join("config/limits.toml")),
            notifier: Box::new(notifier.clone()),
            names: Names::none(),
            reporter: reporter.clone(),
        })
        .unwrap()
    }

    /// Restart the daemon: a new engine over the same files, at the same time.
    fn restart(&mut self) {
        self.engine = Self::engine(
            &self.dir,
            &self.clock,
            &self.reporter,
            &self.notifier,
            Rules::default(),
        );
    }

    /// Let the daemon run until `seconds` after noon, ticking every five.
    fn run_to(&mut self, seconds: i64) {
        while self.now.saturating_add(5) <= seconds {
            self.now = self.now.saturating_add(5);
            self.clock
                .set(NOON.saturating_add(self.now.saturating_mul(SECOND)));
            self.engine.step(Message::Tick);
        }
    }

    fn signal(&mut self, seconds: i64, signal: Signal) {
        self.run_to(seconds);
        self.now = seconds;
        self.clock
            .set(NOON.saturating_add(seconds.saturating_mul(SECOND)));
        self.engine.step(Message::Signal(signal));
    }

    fn focus(&mut self, seconds: i64, app: &str) {
        self.signal(seconds, Signal::Focus(Some(Window::new(app))));
    }

    fn stop(&mut self, seconds: i64) {
        self.run_to(seconds);
        self.clock
            .set(NOON.saturating_add(seconds.saturating_mul(SECOND)));
        assert_eq!(self.engine.step(Message::Stop), Flow::Stop);
    }

    fn reader(&self) -> Reader {
        Reader::open(&self.dir.path().join("data/steward.db")).unwrap()
    }

    fn written(&self) -> Status {
        status::read(&self.dir.path().join("run/status.json"))
            .unwrap()
            .unwrap()
    }

    fn day_total(&self, day: &str) -> Vec<(String, i64)> {
        let day = Day::parse(day).unwrap();
        self.reader()
            .totals_by_app(day, day)
            .unwrap()
            .into_iter()
            .map(|total| (total.app, total.millis / SECOND))
            .collect()
    }

    fn set_limits(&self, text: &str, stamp: u64) {
        let path = self.dir.path().join("config/limits.toml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(
            SystemTime::UNIX_EPOCH
                .checked_add(Duration::from_secs(stamp))
                .unwrap(),
        )
        .unwrap();
    }
}

fn pair(app: &str, seconds: i64) -> (String, i64) {
    (app.to_string(), seconds)
}

#[test]
fn spans_reach_the_database_and_the_status_follows_the_session() {
    let mut h = Harness::new();
    h.focus(0, "kitty");
    h.focus(100, "firefox");
    h.run_to(160);
    h.focus(160, "kitty");
    h.run_to(200);
    let status = h.written();
    assert!(status.running && status.present);
    assert_eq!(status.app.as_deref(), Some("kitty"));
    assert_eq!(status.date, "2026-10-10");
    assert_eq!(status.today_seconds, 200);
    assert_eq!(status.top_apps[0].app, "kitty");
    assert_eq!(status.top_apps[0].seconds, 140);
    assert_eq!(status.top_apps[1].app, "firefox");
    assert_eq!(status.top_apps[1].seconds, 60);
    // What has ended is in the database; what is open has a row that is
    // never more than half a minute old.
    let totals = h.day_total("2026-10-10");
    assert_eq!(totals[1], pair("firefox", 60));
    assert!(totals[0].1 >= 100 && totals[0].1 <= 140, "{totals:?}");
    assert_eq!(h.engine.status(true).today_seconds, 200);
}

#[test]
fn going_idle_trims_the_span_and_the_status_says_the_person_is_away() {
    let mut h = Harness::new();
    h.focus(0, "kitty");
    // The compositor says idle at 400 s: the last input was at 280.
    h.signal(400, Signal::Present(false));
    assert_eq!(h.day_total("2026-10-10"), vec![pair("kitty", 280)]);
    h.run_to(410);
    let status = h.written();
    assert!(!status.present);
    assert_eq!(status.app.as_deref(), Some("kitty"));
    assert_eq!(status.today_seconds, 280);
    h.signal(500, Signal::Present(true));
    h.run_to(520);
    assert!(h.written().present);
    assert_eq!(h.written().today_seconds, 300);
}

#[test]
fn a_long_span_is_in_the_database_before_it_ends() {
    let mut h = Harness::new();
    h.focus(0, "kitty");
    // The first look after it has lasted a second writes it, and after that
    // its row is brought up to date every half minute.
    h.run_to(20);
    assert_eq!(h.day_total("2026-10-10"), vec![pair("kitty", 5)]);
    h.run_to(70);
    assert_eq!(h.day_total("2026-10-10"), vec![pair("kitty", 65)]);
}

#[test]
fn stopping_closes_the_span_and_says_the_daemon_is_not_running() {
    let mut h = Harness::new();
    h.focus(0, "kitty");
    h.stop(95);
    assert_eq!(h.day_total("2026-10-10"), vec![pair("kitty", 95)]);
    let status = h.written();
    assert!(!status.running);
    assert_eq!(status.today_seconds, 95);
}

#[test]
fn a_restart_picks_the_day_up_where_it_was() {
    let mut h = Harness::new();
    h.focus(0, "kitty");
    h.focus(100, "firefox");
    h.stop(160);
    h.restart();
    h.run_to(165);
    let status = h.engine.status(true);
    assert_eq!(status.today_seconds, 160);
    assert_eq!(status.top_apps[0].app, "kitty");
}

#[test]
fn midnight_splits_the_span_and_starts_a_new_day_of_totals() {
    let mut h = Harness::new();
    let before = MIDNIGHT - 60;
    h.focus(before, "kitty");
    h.run_to(MIDNIGHT + 30);
    // One span on each side of midnight, and the status is of the new day.
    assert_eq!(h.day_total("2026-10-10"), vec![pair("kitty", 60)]);
    assert_eq!(h.day_total("2026-10-11").len(), 1);
    let status = h.written();
    assert_eq!(status.date, "2026-10-11");
    assert_eq!(status.today_seconds, 30);
    h.stop(MIDNIGHT + 40);
    assert_eq!(h.day_total("2026-10-11"), vec![pair("kitty", 40)]);
}

#[test]
fn a_limit_is_announced_once_when_it_is_reached_and_not_before() {
    let mut h = Harness::new();
    h.set_limits("[limits]\nkitty = 1\n", 1);
    h.focus(0, "kitty");
    h.run_to(50);
    assert_eq!(h.notifier.sent(), vec![]);
    h.run_to(70);
    let sent = h.notifier.sent();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].0, "Screen time limit: kitty");
    assert_eq!(sent[0].1, "1m today in kitty. Your limit is 1m.");
    assert!(
        h.reporter
            .notes()
            .iter()
            .any(|n| matches!(n, Note::LimitPassed { .. }))
    );
    // Not again, however long it goes on, and not after a restart.
    h.run_to(300);
    h.restart();
    h.run_to(310);
    assert_eq!(h.notifier.sent().len(), 1);
}

#[test]
fn a_limit_is_announced_again_the_next_day() {
    let mut h = Harness::new();
    h.set_limits("[limits]\nkitty = 1\n", 1);
    h.focus(MIDNIGHT - 120, "kitty");
    h.run_to(MIDNIGHT - 30);
    assert_eq!(h.notifier.sent().len(), 1);
    h.run_to(MIDNIGHT + 90);
    assert_eq!(h.notifier.sent().len(), 2);
}

#[test]
fn limits_changed_in_the_file_are_picked_up_without_a_restart() {
    let mut h = Harness::new();
    h.focus(0, "kitty");
    h.run_to(130);
    assert_eq!(h.notifier.sent(), vec![]);
    h.set_limits("[limits]\nkitty = 2\n", 2);
    h.run_to(140);
    assert_eq!(h.notifier.sent().len(), 1);
    // A file that cannot be read leaves the limits as they were, and says so.
    h.set_limits("[limits\nkitty =", 3);
    h.run_to(150);
    let notes = h.reporter.notes();
    assert!(
        notes
            .iter()
            .any(|n| n.to_string().contains("limits.toml is not valid")),
        "{notes:?}"
    );
}

#[test]
fn a_notification_that_cannot_be_sent_is_said_once_and_does_not_stop_anything() {
    struct Broken;
    impl Notifier for Broken {
        fn notify(&self, _: &str, _: &str) -> Result<(), String> {
            Err("cannot run notify-send: not found".into())
        }
    }
    let mut h = Harness::new();
    h.set_limits("[limits]\nkitty = 1\nfirefox = 1\n", 1);
    let mut parts_engine =
        Harness::engine(&h.dir, &h.clock, &h.reporter, &h.notifier, Rules::default());
    parts_engine.watch.as_mut().unwrap().notifier = Box::new(Broken);
    h.engine = parts_engine;
    h.focus(0, "kitty");
    h.focus(100, "firefox");
    h.run_to(250);
    let troubles: Vec<_> = h
        .reporter
        .notes()
        .into_iter()
        .filter(|n| matches!(n, Note::Trouble { .. }))
        .collect();
    assert_eq!(troubles.len(), 1, "{troubles:?}");
}

#[test]
fn a_status_change_is_written_soon_and_otherwise_every_five_seconds() {
    let mut h = Harness::new();
    h.run_to(10);
    let first = h.written().updated;
    h.run_to(20);
    assert!(h.written().updated > first);
    // A change while one has just been written waits its turn.
    h.signal(21, Signal::Focus(Some(Window::new("kitty"))));
    assert!(h.engine.next_wake() <= TICK);
    assert!(h.engine.next_wake() >= Duration::from_millis(1));
    assert_eq!(h.engine.status(true).app.as_deref(), Some("kitty"));
}

#[test]
fn the_machine_sleeping_ends_the_span_at_the_last_look() {
    let mut h = Harness::new();
    h.focus(0, "kitty");
    h.run_to(60);
    // Eight hours pass with no ticks, then the daemon looks at the clock.
    h.now = 60 + 8 * 3_600;
    h.clock.set(NOON + h.now * SECOND);
    h.engine.step(Message::Tick);
    assert_eq!(h.day_total("2026-10-10")[0], pair("kitty", 60));
}

#[test]
fn titles_reach_the_database_only_when_the_rules_say_so() {
    let dir = tempfile::tempdir().unwrap();
    let clock = FakeClock::new(NOON);
    let reporter = Arc::new(Collected::default());
    let notifier = Arc::new(Recorded::default());
    let rules = Rules {
        track_titles: true,
        ..Rules::default()
    };
    let mut engine = Harness::engine(&dir, &clock, &reporter, &notifier, rules);
    engine.step(Message::Signal(Signal::Focus(Some(
        Window::new("firefox").titled("a page"),
    ))));
    clock.advance(10 * SECOND);
    engine.step(Message::Signal(Signal::Focus(None)));
    let conn = rusqlite::Connection::open(dir.path().join("data/steward.db")).unwrap();
    let title: Option<String> = conn
        .query_row("SELECT title FROM span", [], |row| row.get(0))
        .unwrap();
    assert_eq!(title.as_deref(), Some("a page"));
}
