//! Spans of attention: the pure logic that turns what the sources say into
//! (app, start, end).
//!
//! A span is open while a window has focus, the person is at the machine and
//! the session is not locked. It ends when any of those stops being true, and
//! also when:
//!
//! - focus moves to another app (a new span begins at once);
//! - the machine sleeps, which shows as a jump in the wall clock between two
//!   looks at it (the span ends at the last look, since nothing is known
//!   after it);
//! - local midnight passes, so that no span crosses a day and a day's total
//!   is the sum of that day's spans.
//!
//! Nothing here reads a clock or a socket. Every call is handed the time it
//! happened at, and the logic is tested with a fake clock and a scripted list
//! of events.

use crate::source::Signal;
use crate::span::{Span, Window};
use crate::time::{Calendar, MINUTE, Millis, SECOND};

/// A day crossed by a span is split at midnight at most this many times in
/// one call. One is all a real gap needs; the bound is for the reader.
const MAX_SPLITS: usize = 4;

/// What decides how time is cut into spans.
#[derive(Clone, Debug)]
pub struct Rules {
    /// Without input for this long the person counts as away. The span they
    /// were in ends when their last input was, not when the compositor says
    /// so, since the timeout itself was spent away.
    pub idle_timeout: Millis,
    /// A wall clock that jumps by more than this between two looks means the
    /// machine slept (or the time was set).
    pub sleep_gap: Millis,
    /// A span shorter than this is passing through a window, not attention,
    /// and is not kept.
    pub min_span: Millis,
    /// Whether the title is part of what a span is of. A change of title then
    /// starts a new span. Off unless the person turned it on.
    pub track_titles: bool,
    /// Classes that never count: when one has focus it is as if nothing has.
    /// Compared without regard to case.
    pub ignored: Vec<String>,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            idle_timeout: 2 * MINUTE,
            sleep_gap: 30 * SECOND,
            min_span: SECOND,
            track_titles: false,
            ignored: Vec::new(),
        }
    }
}

/// Names one span while it is open and after it has closed, so that the
/// database row written for it part way through can be found again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SpanId(pub u64);

/// A span that has ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Closed {
    pub id: SpanId,
    pub span: Span,
    /// Whether it is worth recording. A span below [`Rules::min_span`] is
    /// reported anyway, so that a row written for it part way through can be
    /// taken back.
    pub keep: bool,
}

/// A span that is still open, as it stands now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Live {
    pub id: SpanId,
    /// The span so far: `end` is now.
    pub span: Span,
}

#[derive(Debug)]
struct Open {
    id: SpanId,
    window: Window,
    start: Millis,
}

/// The state machine. See the module documentation.
#[derive(Debug)]
pub struct Tracker {
    rules: Rules,
    calendar: Calendar,
    focus: Option<Window>,
    present: bool,
    locked: bool,
    open: Option<Open>,
    last_seen: Option<Millis>,
    next_id: u64,
}

impl Tracker {
    /// A tracker that has seen nothing yet: no window has focus, the person
    /// is taken to be present, and the session is unlocked.
    #[must_use]
    pub fn new(rules: Rules, calendar: Calendar) -> Self {
        Self {
            rules,
            calendar,
            focus: None,
            present: true,
            locked: false,
            open: None,
            last_seen: None,
            next_id: 1,
        }
    }

    /// Take in a signal that happened at `now`. Returns the spans that ended
    /// because of it, or because time passed before it.
    pub fn signal(&mut self, now: Millis, signal: Signal) -> Vec<Closed> {
        let mut out = Vec::new();
        self.advance(now, &mut out);
        match signal {
            Signal::Focus(window) => {
                self.focus = self.normalized(window);
                self.sync(now, &mut out);
            }
            Signal::Present(true) => {
                self.present = true;
                self.sync(now, &mut out);
            }
            Signal::Present(false) => self.go_idle(now, &mut out),
            Signal::Locked(locked) => {
                self.locked = locked;
                self.sync(now, &mut out);
            }
        }
        out
    }

    /// Note that time has passed with nothing else to report. Catches sleep
    /// and midnight when no signal does.
    pub fn tick(&mut self, now: Millis) -> Vec<Closed> {
        let mut out = Vec::new();
        self.advance(now, &mut out);
        out
    }

    /// The person is finished for now (the daemon is stopping): end the open
    /// span at `now`.
    pub fn finish(&mut self, now: Millis) -> Vec<Closed> {
        let mut out = Vec::new();
        self.advance(now, &mut out);
        self.close(now, &mut out);
        out
    }

    /// The span that is open, as it stands at `now`.
    #[must_use]
    pub fn live(&self, now: Millis) -> Option<Live> {
        let open = self.open.as_ref()?;
        Some(Live {
            id: open.id,
            span: Span {
                app: open.window.app.clone(),
                title: open.window.title.clone(),
                start: open.start,
                end: now.max(open.start),
            },
        })
    }

    /// Whether the person is at the machine: not idle, and not locked out.
    #[must_use]
    pub fn is_present(&self) -> bool {
        self.present && !self.locked
    }

    /// The app that has focus, whether or not the person is there to use it.
    #[must_use]
    pub fn app(&self) -> Option<&str> {
        self.focus.as_ref().map(|window| window.app.as_str())
    }

    /// Let time pass up to `now`: notice a sleep or a clock set back, and
    /// split an open span at any midnight that has gone by.
    fn advance(&mut self, now: Millis, out: &mut Vec<Closed>) {
        let Some(last) = self.last_seen.replace(now) else {
            return;
        };
        if now < last || now.saturating_sub(last) > self.rules.sleep_gap {
            // What was seen up to `last` is real, and nothing is known of what
            // came after it, so the span ends there and starts over now.
            self.close(last, out);
            self.sync(now, out);
        } else {
            self.split_at_midnights(now, out);
        }
    }

    fn split_at_midnights(&mut self, now: Millis, out: &mut Vec<Closed>) {
        for _ in 0..MAX_SPLITS {
            let Some(open) = &self.open else { return };
            let midnight = self.calendar.next_midnight(open.start);
            if midnight > now {
                return;
            }
            let window = open.window.clone();
            self.close(midnight, out);
            self.begin(window, midnight);
        }
    }

    /// The person went idle at `now`, having last done something one idle
    /// timeout ago.
    fn go_idle(&mut self, now: Millis, out: &mut Vec<Closed>) {
        if !self.present {
            return;
        }
        self.present = false;
        self.close(now.saturating_sub(self.rules.idle_timeout), out);
    }

    /// The window a span should be open for right now, if any.
    fn wanted(&self) -> Option<Window> {
        if self.present && !self.locked {
            self.focus.clone()
        } else {
            None
        }
    }

    /// Make the open span match what should be open at `now`.
    fn sync(&mut self, now: Millis, out: &mut Vec<Closed>) {
        let wanted = self.wanted();
        let unchanged = match (&self.open, &wanted) {
            (Some(open), Some(window)) => open.window == *window,
            (None, None) => true,
            _ => false,
        };
        if unchanged {
            return;
        }
        self.close(now, out);
        if let Some(window) = wanted {
            self.begin(window, now);
        }
    }

    fn begin(&mut self, window: Window, at: Millis) {
        let id = SpanId(self.next_id);
        self.next_id = self.next_id.saturating_add(1);
        self.open = Some(Open {
            id,
            window,
            start: at,
        });
    }

    /// End the open span, if there is one, at `end` (never before it began).
    fn close(&mut self, end: Millis, out: &mut Vec<Closed>) {
        let Some(open) = self.open.take() else { return };
        let span = Span {
            app: open.window.app,
            title: open.window.title,
            start: open.start,
            end: end.max(open.start),
        };
        let keep = span.millis() >= self.rules.min_span;
        out.push(Closed {
            id: open.id,
            span,
            keep,
        });
    }

    /// What the rules make of a window a source reported.
    fn normalized(&self, window: Option<Window>) -> Option<Window> {
        let mut window = window?;
        if window.app.is_empty() || self.is_ignored(&window.app) {
            return None;
        }
        if !self.rules.track_titles {
            window.title = None;
        }
        Some(window)
    }

    fn is_ignored(&self, app: &str) -> bool {
        self.rules
            .ignored
            .iter()
            .any(|ignored| ignored.eq_ignore_ascii_case(app))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::{DAY, Day, HOUR};
    use jiff::Timestamp;

    /// 2026-10-10 12:00:00 UTC, a Saturday. Tests count from here.
    const NOON: Millis = 1_791_633_600_000;
    /// Local midnight in a zone eight hours behind UTC: 08:00 UTC, which is
    /// twenty hours after noon.
    const MIDNIGHT_BEHIND_8: i64 = 20 * 3_600;
    /// Local midnight in UTC: twelve hours after noon.
    const MIDNIGHT_UTC: i64 = 12 * 3_600;
    /// Twenty seconds before each of those midnights.
    const BEFORE_8: i64 = MIDNIGHT_BEHIND_8 - 20;
    const BEFORE_UTC: i64 = MIDNIGHT_UTC - 20;
    /// A wake after eight hours of sleep, and after one.
    const WOKE_AFTER_8H: i64 = 10 + 8 * 3_600;
    const WOKE_AFTER_1H: i64 = 5 + 3_600;

    type Kept = Vec<(String, i64, i64)>;

    /// How often the daemon looks at the clock when nothing else happens.
    const TICK_MS: i64 = 5_000;

    /// A tracker and the spans it has closed, driven by a script the way the
    /// daemon drives it: with a tick every five seconds between events, unless
    /// the script says the machine slept. Times are seconds after noon unless
    /// the name says milliseconds.
    struct Run {
        tracker: Tracker,
        closed: Vec<Closed>,
        at: Option<i64>,
    }

    impl Run {
        fn with(rules: Rules, calendar: Calendar) -> Self {
            Self {
                tracker: Tracker::new(rules, calendar),
                closed: Vec::new(),
                at: None,
            }
        }

        fn new() -> Self {
            Self::with(Rules::default(), Calendar::fixed(0))
        }

        /// Tick every five seconds from the last time up to `ms`.
        fn catch_up(&mut self, ms: i64) {
            while let Some(at) = self.at.filter(|at| at.saturating_add(TICK_MS) <= ms) {
                let next = at.saturating_add(TICK_MS);
                self.look_ms(next);
            }
        }

        /// One look at the clock, with nothing in between.
        fn look_ms(&mut self, ms: i64) -> &mut Self {
            let closed = self.tracker.tick(NOON.saturating_add(ms));
            self.closed.extend(closed);
            self.at = Some(ms);
            self
        }

        fn feed_ms(&mut self, ms: i64, signal: Signal) -> &mut Self {
            self.catch_up(ms);
            let closed = self.tracker.signal(NOON.saturating_add(ms), signal);
            self.closed.extend(closed);
            self.at = Some(ms);
            self
        }

        fn feed(&mut self, seconds: i64, signal: Signal) -> &mut Self {
            self.feed_ms(seconds.saturating_mul(SECOND), signal)
        }

        fn focus(&mut self, seconds: i64, app: &str) -> &mut Self {
            self.feed(seconds, Signal::Focus(Some(Window::new(app))))
        }

        /// Let time pass to `seconds`, ticking as the daemon does.
        fn tick(&mut self, seconds: i64) -> &mut Self {
            let ms = seconds.saturating_mul(SECOND);
            self.catch_up(ms);
            self.look_ms(ms)
        }

        /// One look at the clock at `seconds`, with no ticks before it.
        fn look(&mut self, seconds: i64) -> &mut Self {
            self.look_ms(seconds.saturating_mul(SECOND))
        }

        /// The machine sleeps until `seconds`: no ticks happen on the way.
        fn sleep_until(&mut self, seconds: i64) -> &mut Self {
            self.at = Some(seconds.saturating_mul(SECOND));
            self
        }

        fn live(&self, seconds: i64) -> Option<Live> {
            self.tracker
                .live(NOON.saturating_add(seconds.saturating_mul(SECOND)))
        }

        /// The spans worth recording as (app, start, end) in whole seconds
        /// after noon.
        fn kept(&self) -> Vec<(String, i64, i64)> {
            self.closed
                .iter()
                .filter(|c| c.keep)
                .map(|c| {
                    (
                        c.span.app.clone(),
                        c.span.start.saturating_sub(NOON) / SECOND,
                        c.span.end.saturating_sub(NOON) / SECOND,
                    )
                })
                .collect()
        }
    }

    fn span(app: &str, start: i64, end: i64) -> (String, i64, i64) {
        (app.to_string(), start, end)
    }

    #[test]
    fn noon_is_noon() {
        let noon = "2026-10-10T12:00:00Z".parse::<Timestamp>().unwrap();
        assert_eq!(noon.as_millisecond(), NOON);
    }

    #[test]
    fn a_change_of_focus_ends_one_span_and_begins_the_next() {
        let mut run = Run::new();
        run.focus(0, "kitty")
            .focus(60, "firefox")
            .focus(100, "kitty");
        assert_eq!(
            run.kept(),
            vec![span("kitty", 0, 60), span("firefox", 60, 100)]
        );
        let live = run.live(130).unwrap();
        assert_eq!(live.span.app, "kitty");
        assert_eq!(live.span.start, NOON.saturating_add(100 * SECOND));
        assert_eq!(live.span.end, NOON.saturating_add(130 * SECOND));
    }

    #[test]
    fn focus_on_the_same_app_again_changes_nothing() {
        let mut run = Run::new();
        run.focus(0, "kitty").focus(30, "kitty").tick(40);
        assert_eq!(run.closed, Vec::new());
        assert_eq!(run.live(40).unwrap().span.start, NOON);
    }

    #[test]
    fn no_focus_is_no_attention() {
        let mut run = Run::new();
        run.focus(0, "kitty")
            .feed(50, Signal::Focus(None))
            .focus(80, "kitty");
        assert_eq!(run.kept(), vec![span("kitty", 0, 50)]);
        assert!(run.live(90).is_some());
        assert_eq!(run.tracker.app(), Some("kitty"));
    }

    #[test]
    fn going_idle_ends_the_span_when_the_last_input_was() {
        let mut run = Run::new();
        // The compositor says "idle" two minutes after the last input, so the
        // span ends two minutes before it says so.
        run.focus(0, "kitty").feed(600, Signal::Present(false));
        assert_eq!(run.kept(), vec![span("kitty", 0, 480)]);
        assert!(run.live(600).is_none());
        assert!(!run.tracker.is_present());
    }

    #[test]
    fn going_idle_soon_after_a_span_began_leaves_nothing_of_it() {
        let mut run = Run::new();
        // Focus changed by itself at 100 s, long after the last input (at
        // 0 s): idle is reported at 120 s, which puts the last input at 0.
        run.feed(0, Signal::Focus(None))
            .focus(100, "kitty")
            .feed(120, Signal::Present(false));
        assert_eq!(run.kept(), Kept::new());
        assert_eq!(run.closed.len(), 1);
        assert!(!run.closed[0].keep);
    }

    #[test]
    fn coming_back_begins_a_span_in_whatever_has_focus_then() {
        let mut run = Run::new();
        run.focus(0, "kitty").feed(600, Signal::Present(false));
        // A window took focus while the person was away: nothing counts.
        run.focus(900, "firefox");
        assert!(run.live(900).is_none());
        run.feed(1_000, Signal::Present(true)).focus(1_060, "kitty");
        assert_eq!(
            run.kept(),
            vec![span("kitty", 0, 480), span("firefox", 1_000, 1_060)]
        );
        assert!(run.tracker.is_present());
    }

    #[test]
    fn being_idle_twice_does_not_end_anything_twice() {
        let mut run = Run::new();
        run.focus(0, "kitty")
            .feed(600, Signal::Present(false))
            .feed(700, Signal::Present(false));
        assert_eq!(run.closed.len(), 1);
    }

    #[test]
    fn a_lock_ends_the_span_and_an_unlock_begins_one() {
        let mut run = Run::new();
        run.focus(0, "kitty").feed(100, Signal::Locked(true));
        // Focus moving while locked is not attention.
        run.focus(150, "firefox");
        assert!(run.live(150).is_none());
        assert!(!run.tracker.is_present());
        run.feed(200, Signal::Locked(false)).tick(230);
        assert_eq!(run.kept(), vec![span("kitty", 0, 100)]);
        let live = run.live(230).unwrap();
        assert_eq!(live.span.app, "firefox");
        assert_eq!(live.span.start, NOON.saturating_add(200 * SECOND));
    }

    #[test]
    fn a_jump_in_the_clock_means_the_machine_slept() {
        let mut run = Run::new();
        // Looked at every five seconds, then not looked at for eight hours.
        run.focus(0, "kitty").tick(10);
        run.sleep_until(WOKE_AFTER_8H)
            .look(WOKE_AFTER_8H)
            .tick(WOKE_AFTER_8H.saturating_add(5));
        // Attention is counted up to the last look before the sleep, and a
        // new span begins at the wake (it is trimmed if no one is there).
        assert_eq!(run.kept(), vec![span("kitty", 0, 10)]);
        let live = run.live(WOKE_AFTER_8H.saturating_add(5)).unwrap();
        assert_eq!(live.span.start, NOON.saturating_add(WOKE_AFTER_8H * SECOND));
    }

    #[test]
    fn waking_to_an_event_is_noticed_before_the_event_is_applied() {
        let mut run = Run::new();
        run.focus(0, "kitty").tick(5);
        run.sleep_until(WOKE_AFTER_1H)
            .focus(WOKE_AFTER_1H, "firefox");
        assert_eq!(run.kept(), vec![span("kitty", 0, 5)]);
        assert_eq!(run.live(WOKE_AFTER_1H).unwrap().span.app, "firefox");
    }

    #[test]
    fn a_wake_with_no_one_there_leaves_nothing_once_idle_is_reported() {
        let mut run = Run::new();
        run.focus(0, "kitty").tick(5);
        run.sleep_until(WOKE_AFTER_1H).look(WOKE_AFTER_1H);
        // Looked at every five seconds, as the daemon does, until the
        // compositor reports idle two minutes after the wake.
        run.feed(WOKE_AFTER_1H.saturating_add(120), Signal::Present(false));
        assert_eq!(run.kept(), vec![span("kitty", 0, 5)]);
    }

    #[test]
    fn a_short_pause_between_looks_is_not_a_sleep() {
        let mut run = Run::new();
        run.focus(0, "kitty").look(25).look(50);
        assert_eq!(run.closed, Vec::new());
    }

    #[test]
    fn a_clock_set_back_closes_what_was_seen_and_starts_over() {
        let mut run = Run::new();
        run.focus(100, "kitty").look(110).look(40);
        assert_eq!(run.kept(), vec![span("kitty", 100, 110)]);
        assert_eq!(
            run.live(40).unwrap().span.start,
            NOON.saturating_add(40 * SECOND)
        );
    }

    #[test]
    fn a_span_across_midnight_is_split_at_midnight() {
        let mut run = Run::with(Rules::default(), Calendar::fixed(-8 * 3_600));
        run.focus(BEFORE_8, "kitty")
            .tick(MIDNIGHT_BEHIND_8.saturating_add(5));
        assert_eq!(run.kept(), vec![span("kitty", BEFORE_8, MIDNIGHT_BEHIND_8)]);
        let live = run.live(MIDNIGHT_BEHIND_8.saturating_add(5)).unwrap();
        assert_eq!(
            live.span.start,
            NOON.saturating_add(MIDNIGHT_BEHIND_8 * SECOND)
        );
        assert_eq!(live.span.app, "kitty");
    }

    #[test]
    fn an_event_after_midnight_still_splits_the_old_span_at_midnight() {
        let mut run = Run::new();
        run.focus(BEFORE_UTC, "kitty")
            .look(BEFORE_UTC.saturating_add(10))
            .focus(MIDNIGHT_UTC.saturating_add(8), "firefox");
        assert_eq!(
            run.kept(),
            vec![
                span("kitty", BEFORE_UTC, MIDNIGHT_UTC),
                span("kitty", MIDNIGHT_UTC, MIDNIGHT_UTC.saturating_add(8)),
            ]
        );
    }

    #[test]
    fn the_day_with_an_extra_hour_is_split_at_its_own_midnight() {
        let Some(calendar) = Calendar::named("America/Los_Angeles") else {
            return;
        };
        // 1 Nov 2026 has 25 hours in Los Angeles.
        let start = calendar.start_of(Day::parse("2026-11-01").unwrap());
        let end_of_day = start.saturating_add(DAY).saturating_add(HOUR);
        let mut tracker = Tracker::new(Rules::default(), calendar);
        let mut closed = tracker.signal(
            end_of_day.saturating_sub(12 * SECOND),
            Signal::Focus(Some(Window::new("kitty"))),
        );
        closed.extend(tracker.tick(end_of_day.saturating_sub(6 * SECOND)));
        closed.extend(tracker.tick(end_of_day.saturating_add(SECOND)));
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0].span.end, end_of_day);
    }

    #[test]
    fn passing_through_a_window_is_not_attention() {
        let mut run = Run::new();
        for (step, app) in ["a", "b", "c", "kitty"].into_iter().enumerate() {
            let ms = i64::try_from(step).unwrap().saturating_mul(400);
            run.feed_ms(ms, Signal::Focus(Some(Window::new(app))));
        }
        // Kitty gets exactly one second, which is enough.
        run.feed_ms(1_200 + 1_000, Signal::Focus(Some(Window::new("firefox"))));
        // The three quick ones are reported but not worth keeping.
        assert_eq!(run.closed.len(), 4);
        assert_eq!(run.kept().len(), 1);
        assert_eq!(run.kept()[0].0, "kitty");
    }

    #[test]
    fn finishing_ends_the_open_span_at_once_and_only_that() {
        let mut run = Run::new();
        run.focus(0, "kitty").tick(40);
        let closed = run.tracker.finish(NOON.saturating_add(42 * SECOND));
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0].span.end, NOON.saturating_add(42 * SECOND));
        assert!(closed[0].keep);
        assert!(run.tracker.live(NOON.saturating_add(50 * SECOND)).is_none());
        assert_eq!(run.tracker.finish(NOON.saturating_add(60 * SECOND)), vec![]);
    }

    #[test]
    fn titles_are_dropped_unless_they_are_asked_for() {
        let mut run = Run::new();
        run.feed(
            0,
            Signal::Focus(Some(Window::new("kitty").titled("secret"))),
        )
        .focus(60, "firefox");
        assert_eq!(run.closed[0].span.title, None);
    }

    #[test]
    fn with_titles_a_change_of_title_begins_a_new_span() {
        let rules = Rules {
            track_titles: true,
            ..Rules::default()
        };
        let mut run = Run::with(rules, Calendar::fixed(0));
        run.feed(0, Signal::Focus(Some(Window::new("firefox").titled("a"))))
            .feed(60, Signal::Focus(Some(Window::new("firefox").titled("b"))))
            .feed(90, Signal::Focus(None));
        assert_eq!(run.closed.len(), 2);
        assert_eq!(run.closed[0].span.title.as_deref(), Some("a"));
        assert_eq!(run.closed[1].span.title.as_deref(), Some("b"));
    }

    #[test]
    fn ignored_apps_and_windows_without_a_class_never_count() {
        let rules = Rules {
            ignored: vec!["Org.Omarchy.Screensaver".into()],
            ..Rules::default()
        };
        let mut run = Run::with(rules, Calendar::fixed(0));
        run.focus(0, "kitty")
            .focus(60, "org.omarchy.screensaver")
            .focus(120, "")
            .focus(180, "kitty");
        assert_eq!(run.kept(), vec![span("kitty", 0, 60)]);
        assert_eq!(run.tracker.app(), Some("kitty"));
    }

    /// A small deterministic generator, so a failure can be replayed.
    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self, below: u64) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 33).checked_rem(below).unwrap_or(0)
        }
    }

    #[test]
    fn whatever_happens_spans_are_well_formed_in_order_and_within_a_day() {
        let calendar = Calendar::fixed(-7 * 3_600);
        let mut run = Run::with(Rules::default(), calendar.clone());
        let mut random = Lcg(7);
        let mut ms: i64 = 5 * HOUR;
        for _ in 0..20_000 {
            let step = match random.next(10) {
                0 => random.next(9 * 3_600_000), // up to 9 hours
                1..=3 => random.next(40_000),
                _ => random.next(4_000),
            };
            ms = ms.saturating_add(i64::try_from(step).unwrap());
            if step > MINUTE.unsigned_abs() {
                // Too long a gap to have been spent awake: the machine slept.
                run.sleep_until(ms / SECOND);
            }
            match random.next(8) {
                0 => run.feed_ms(ms, Signal::Present(false)),
                1 => run.feed_ms(ms, Signal::Present(true)),
                2 => run.feed_ms(ms, Signal::Locked(random.next(2) == 0)),
                3 => run.feed_ms(ms, Signal::Focus(None)),
                4 => run.feed_ms(ms, Signal::Focus(Some(Window::new("tick")))),
                n => run.feed_ms(ms, Signal::Focus(Some(Window::new(format!("app{n}"))))),
            };
        }
        let kept: Vec<_> = run.closed.iter().filter(|c| c.keep).collect();
        assert!(kept.len() > 500, "the script should make many spans");
        let mut previous_end = Millis::MIN;
        for closed in kept {
            let span = &closed.span;
            assert!(span.start < span.end, "{span:?}");
            assert!(span.start >= previous_end, "overlap at {span:?}");
            previous_end = span.end;
            // Within one local day: the end is at most the next midnight.
            assert!(span.end <= calendar.next_midnight(span.start), "{span:?}");
        }
    }
}
