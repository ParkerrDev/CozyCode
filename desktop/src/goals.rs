//! A thread's goal: the strip over the prompt, and sending the thread on.
use crate::{
    Action, PaneAction, Studio, Target,
    controls::{CAPTION, Icon, LABEL, button, small},
    layout::Pane,
    settings::switch,
    worker::{Change, Submission},
};
use omarchycode::goal::{GO_ON, Goal, Rules, State, asked};
use rune::{Align, El, Side, Tx, col, el, row, text};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How long to leave a goal alone after its turn could not be claimed.
const LATER: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug)]
pub enum Input {
    /// What may stop a thread's goal, or the next one's.
    Rules(Option<i64>, Rules),
    Editing(i64, i64, bool),
    Pause(i64),
    Resume(i64),
    End(i64),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Menu {
    Draft(Target),
    Current(i64, i64),
}

impl Input {
    pub fn apply(self, store: &omarchycode::Store) -> omarchycode::Result<()> {
        match self {
            Self::Rules(thread, rules) => store.set_goal_rules(thread, rules),
            Self::Editing(id, begun, allow) => store.allow_goal_edits(id, begun, allow),
            Self::Pause(id) => store.pause_goal(id),
            Self::Resume(id) => store.resume_goal(id),
            Self::End(id) => store.end_goal(id),
        }
    }
}

fn unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or_default()
}

/// `42s`, `12m`, `3h 5m`.
fn lasted(seconds: i64) -> String {
    let seconds = seconds.max(0);
    let (hours, minutes) = (seconds / 3600, seconds % 3600 / 60);
    match (hours, minutes) {
        (0, 0) => format!("{seconds}s"),
        (0, _) => format!("{minutes}m"),
        (_, 0) => format!("{hours}h"),
        _ => format!("{hours}h {minutes}m"),
    }
}

fn turns(count: u32) -> String {
    match count {
        1 => "1 turn".into(),
        _ => format!("{count} turns"),
    }
}

impl Studio {
    /// Starts the next turn of every goal that is due.
    pub fn drive_goals(&mut self, tx: &mut Tx) -> bool {
        if self.worker.is_none()
            || self.pending.quit
            || self.jobs.len() >= 16
            || self.data.goals.is_empty()
        {
            return false;
        }
        let now = unix();
        let mut due = Vec::new();
        let mut waiting = false;
        for goal in self.data.goals.values() {
            let idle = goal.state == State::Active && !self.jobs.contains_key(&goal.thread);
            if !idle
                || self.switching_account(goal.thread)
                || self
                    .thread(goal.thread)
                    .is_none_or(|t| t.status == "running")
            {
                continue;
            }
            waiting = true;
            if goal.due <= now {
                due.push(goal.thread);
            }
        }
        if waiting {
            tx.wake_after(Duration::from_secs(1));
        }
        if self.goals_wait.is_some_and(|until| until > Instant::now()) {
            return waiting;
        }
        for id in due.into_iter().take(16) {
            self.next_goal_turn(id);
        }
        waiting
    }

    fn next_goal_turn(&mut self, id: i64) {
        let (Some(store), Some(worker)) = (&self.store, &self.worker) else {
            return;
        };
        let started = || -> omarchycode::Result<Option<crate::worker::Job>> {
            let Some(goal) = store.goal(id)?.filter(|g| g.state == State::Active) else {
                return Ok(None);
            };
            let provider = store.thread_by_id(id)?.provider;
            let target = store.delivery_target(id, &provider)?;
            if !store.claim_goal(id)? {
                return Ok(None);
            }
            let mut job = worker.run(id, Submission::plain(goal.next_prompt(), target))?;
            job.dispatch();
            Ok(Some(job))
        };
        match started() {
            Ok(Some(job)) => {
                self.jobs.insert(id, job);
                self.find.invalidate(id);
            }
            Ok(None) => self.goals_wait = Instant::now().checked_add(LATER),
            Err(error) => {
                self.note = Some(format!("The goal waits. {error}"));
                self.goals_wait = Instant::now().checked_add(LATER.saturating_mul(15));
            }
        }
    }

    /// Reads how a goal stands after a turn, and tells about it once it is
    /// over. None is a thread without one: its turn is told about as always.
    pub fn goal_after_turn(&mut self, id: i64) -> Option<State> {
        let goal = self.store.as_ref()?.goal(id).ok()??;
        // One that was over before this turn has nothing to say about it.
        if self
            .data
            .goals
            .get(&id)
            .is_some_and(|old| old.state != State::Active)
        {
            return None;
        }
        let state = goal.state;
        let (kind, body) = match state {
            State::Active => (None, String::new()),
            State::Paused if goal.stopped() => (None, String::new()),
            State::Reached => (
                Some(omarchycode::notices::Kind::Finished),
                format!("Goal reached after {}.", turns(goal.turns)),
            ),
            State::Paused | State::Blocked => (
                Some(omarchycode::notices::Kind::Failed),
                format!("The goal stands still. {}", goal.note),
            ),
        };
        self.data.goals.insert(id, goal);
        if let Some(kind) = kind {
            let title = self.thread_title(id);
            self.announce(kind, id);
            self.post_thread(kind, id, title, body);
        }
        Some(state)
    }

    pub fn goal_input(&mut self, input: Input) {
        if matches!(input, Input::End(_)) {
            self.goal_menu = None;
        }
        self.write(Change::Goal(input));
    }

    /// What a pane's thread works toward, or would once its draft is sent.
    pub fn goal_strip(&self, pane: &Pane, card: El) -> El {
        let goal = pane.target.thread.and_then(|id| self.data.goals.get(&id));
        if let Some(goal) = goal {
            return card.child(self.goal_row(pane.number, goal));
        }
        if asked(&pane.draft.text).is_none() {
            return card;
        }
        let c = self.data.colors;
        let words = "Keep going until the goal is reached";
        card.child(
            Self::strip(pane.number)
                .child(Icon::Goal.draw(15., c.signal))
                .child(
                    text(words)
                        .font(LABEL)
                        .color(c.muted)
                        .truncate()
                        .grow(1.)
                        .shrink()
                        .min_w(0.),
                )
                .child(self.goal_button(pane.number)),
        )
    }

    fn strip(n: u8) -> El {
        row()
            .key(format!("pane-{n}/goal"))
            .w_full()
            .h(28.)
            .px(4.)
            .gap(8.)
            .center_y()
    }

    fn goal_text(&self, n: u8, goal: &Goal) -> El {
        let c = self.data.colors;
        let mut help = goal.wanted.clone();
        if !goal.note.is_empty() {
            help.push_str("\n\n");
            help.push_str(&goal.note);
        }
        row()
            .center_y()
            .key(format!("pane-{n}/goal-text"))
            .grow(1.)
            .shrink()
            .min_w(0.)
            .gap(8.)
            .help(help)
            .child(
                text(goal.wanted.lines().next().unwrap_or_default().to_owned())
                    .font(LABEL)
                    .color(c.text)
                    .grow(1.)
                    .min_w(0.)
                    .shrink()
                    .truncate(),
            )
            .child(
                text(self.goal_standing(goal))
                    .max_w(if self.places.fits(n, 480.) {
                        200.
                    } else {
                        106.
                    })
                    .font(CAPTION)
                    .color(c.muted)
                    .truncate(),
            )
    }

    fn goal_row(&self, n: u8, goal: &Goal) -> El {
        let c = self.data.colors;
        let id = goal.thread;
        let ink = match goal.state {
            State::Active | State::Reached => c.signal,
            State::Paused => c.muted,
            State::Blocked => c.error,
        };
        let mark = if goal.state == State::Reached {
            Icon::Check
        } else {
            Icon::Goal
        };
        let mut strip = Self::strip(n)
            .child(mark.draw(15., ink))
            .child(self.goal_text(n, goal));
        if goal.state == State::Reached {
            return strip.child(small(
                format!("goal-end-{id}"),
                "Put away",
                Icon::X,
                c,
                Action::Goal(Input::End(id)),
            ));
        }
        let act = |input| Action::Goal(input);
        if goal.state == State::Active && goal.rules.can_pause {
            let key = format!("goal-pause-{id}");
            strip = strip.child(small(key, "Pause", Icon::Pause, c, act(Input::Pause(id))));
        }
        if matches!(goal.state, State::Paused | State::Blocked)
            && !(goal.stopped() && self.thread_running(id))
        {
            let key = format!("goal-resume-{id}");
            strip = strip.child(small(
                key,
                "Resume goal",
                Icon::Play,
                c,
                act(Input::Resume(id)),
            ));
        }
        strip.child(self.goal_button(n))
    }

    fn goal_button(&self, n: u8) -> El {
        small(
            format!("pane-{n}/goal-options"),
            "Goal options",
            Icon::Sliders,
            self.data.colors,
            Action::InPane(n, PaneAction::GoalOptions),
        )
    }

    fn menu_target(&self) -> Option<Menu> {
        let pane = &self.active;
        if let Some(goal) = pane.target.thread.and_then(|id| self.data.goals.get(&id)) {
            return (goal.state != State::Reached)
                .then_some(Menu::Current(goal.thread, goal.begun));
        }
        asked(&pane.draft.text).map(|_| Menu::Draft(pane.target))
    }

    pub fn open_goal_menu(&mut self) {
        self.close_menus();
        self.goal_menu = self.menu_target();
    }

    pub fn sync_goal_menu(&mut self) {
        if self.goal_menu.is_some() && self.goal_menu != self.menu_target() {
            self.goal_menu = None;
        }
    }

    fn dismiss_goal_options(&mut self, tx: &mut Tx) {
        self.goal_menu = None;
        self.focus_editor(tx);
    }

    pub fn goal_options(&self) -> Option<El> {
        let target = self.goal_menu?;
        if self.panel.is_some() || Some(target) != self.menu_target() {
            return None;
        }
        let c = self.data.colors;
        let mut menu = c
            .popover(col().key("goal-menu").w(204.).padding(5.))
            .role("dialog")
            .label("Goal options")
            // Consume Escape before the window can interpret it as Stop.
            .on_escape(Self::dismiss_goal_options)
            .modal_tx(true, Self::dismiss_goal_options);
        menu = match target {
            Menu::Draft(_) => {
                menu.child(self.goal_switches(self.active.target.thread, self.data.goal_rules))
            }
            Menu::Current(id, begun) => {
                let goal = self.data.goals.get(&id)?;
                let edit = self.goal_switch(
                    format!("goal-edit-{id}"),
                    (
                        "Can edit goal",
                        "Let the agent revise this goal. Editing starts off for each new goal.",
                    ),
                    goal.can_edit,
                    Input::Editing(id, begun, !goal.can_edit),
                );
                let end = button(
                    format!("goal-end-{id}"),
                    "End goal",
                    c,
                    Action::Goal(Input::End(id)),
                )
                .w_full()
                .help("Stop future turns for this goal")
                .child(text("End goal").font(LABEL).color(c.text).grow(1.))
                .child(Icon::X.draw(15., c.muted));
                menu.child(self.goal_switches(Some(id), goal.rules))
                    .child(edit)
                    .child(el().w_full().h(1.).fill(c.line))
                    .child(end)
            }
        };
        Some(self.attach(
            menu,
            format!("pane-{}/goal-options", self.active.number),
            (Side::Top, Align::Center, 6.),
        ))
    }

    fn goal_switch(
        &self,
        key: String,
        (label, help): (&'static str, &'static str),
        on: bool,
        input: Input,
    ) -> El {
        let c = self.data.colors;
        button(
            key,
            format!("{label}, {}", if on { "on" } else { "off" }),
            c,
            Action::Goal(input),
        )
        .role("switch")
        .w_full()
        .disabled(self.pending.write)
        .help(help)
        .child(text(label).font(LABEL).color(c.text).grow(1.))
        .child(switch(c, on))
    }

    /// Where a goal stands, in a few words.
    fn goal_standing(&self, goal: &Goal) -> String {
        let now = unix();
        let so_far = lasted(goal.ended.unwrap_or(now).saturating_sub(goal.begun));
        let done = turns(goal.turns);
        match goal.state {
            State::Active if self.jobs.contains_key(&goal.thread) => {
                format!("Turn {} · {so_far}", goal.turns.saturating_add(1))
            }
            State::Active if goal.due > now => {
                let left = lasted(goal.due.saturating_sub(now));
                format!("Goes on in {left} · {done}")
            }
            State::Active => format!("{done} · {so_far}"),
            State::Paused if goal.note.is_empty() || goal.stopped() => format!("Paused · {done}"),
            State::Paused => format!("Paused · {}", goal.note),
            State::Blocked => format!("Gave up · {}", goal.note),
            State::Reached => format!("Reached · {done} · {so_far}"),
        }
    }

    /// The two things that may stop a goal before it is reached.
    fn goal_switches(&self, thread: Option<i64>, rules: Rules) -> El {
        let id = thread.unwrap_or_default();
        col()
            .w_full()
            .child(self.goal_switch(
                format!("goal-pausing-{id}"),
                (
                    "Can pause",
                    "When off, the goal retries after errors and limits. Stop always pauses it.",
                ),
                rules.can_pause,
                Input::Rules(
                    thread,
                    Rules {
                        can_pause: !rules.can_pause,
                        ..rules
                    },
                ),
            ))
            .child(self.goal_switch(
                format!("goal-giving-up-{id}"),
                (
                    "Can give up",
                    "When off, the agent keeps trying even if it believes the goal is unreachable.",
                ),
                rules.can_give_up,
                Input::Rules(
                    thread,
                    Rules {
                        can_give_up: !rules.can_give_up,
                        ..rules
                    },
                ),
            ))
    }

    /// The message that sends a thread on, as a mark in its conversation.
    pub fn goal_mark(&self, message: &omarchycode::Message) -> Option<El> {
        if message.role != "user" || message.body != GO_ON {
            return None;
        }
        let c = self.data.colors;
        Some(
            row()
                .key(format!("message-{}", message.id))
                .max_w(self.column_width())
                .w_full()
                .h(26.)
                .gap(7.)
                .center_y()
                .child(Icon::Goal.draw(14., c.signal))
                .child(text("Sent on toward the goal").font(LABEL).color(c.muted)),
        )
    }
}

#[cfg(test)]
#[path = "goals/tests.rs"]
pub(crate) mod tests;
