use super::Part;
use crate::{
    Action, Job, Pane, Studio,
    controls::{CAPTION, LABEL, button, turning},
    threads::clock,
};
use omarchycode::Message;
use rune::{El, col, row, text};

pub(super) fn time(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3600, seconds / 60 % 60),
    }
}

fn work_label(stopped: bool, duration: u64) -> String {
    match (stopped, duration) {
        (true, 0) => "You stopped this response".into(),
        (true, _) => format!("You stopped after {}", time(duration)),
        (false, 0) => "Worked for under a second".into(),
        (false, _) => format!("Worked for {}", time(duration)),
    }
}

fn working_status(job: &Job) -> String {
    if job.stopping() {
        "Stopping…".to_owned()
    } else if job
        .permission
        .as_ref()
        .is_some_and(omarchycode::Permission::is_question)
    {
        "Waiting for your answer".to_owned()
    } else if job.permission.is_some() {
        "Waiting for approval".to_owned()
    } else {
        format!("Working for {}", time(job.live.seconds))
    }
}

/// How long a turn took, over a hairline as in T3 Code.
fn turn_head(head: El, c: crate::theme::Colors) -> El {
    head.w_full()
        .min_h(37.)
        .pt(4.)
        .pb(8.)
        .border_sides([0., 0., 1., 0.], c.text.alpha(0.06))
}

impl Studio {
    /// When a message was written here, revealed with its actions.
    pub fn written_at(&self, pane: &Pane, message: i64) -> Option<El> {
        let history = self.data.histories.get(&pane.target.thread?)?;
        let at = *history.times.get(&message)?;
        let stamp = clock::stamp(self.now(), at, self.data.sidebar.offset);
        let c = self.data.colors;
        Some(
            row()
                .key(format!("written-{message}"))
                .px(6.)
                .child(text(stamp).font(CAPTION).color(c.muted)),
        )
    }

    fn header(&self, id: i64, job: &Job) -> El {
        let c = self.data.colors;
        let status = text(working_status(job)).font(LABEL).color(c.muted);
        let status = status.min_w(0.).shrink().truncate();
        let header = row().key(format!("working-{id}")).center_y();
        turn_head(header.child(status), c)
    }

    /// The tool calls of a turn another process runs in this thread, newest last.
    pub fn outside_work(&self, id: i64) -> Option<El> {
        let outside = self.work.outside.as_ref().filter(|o| o.thread == id)?;
        let c = self.data.colors;
        let issues = outside.tools.iter().filter(|t| t.state.problem()).count();
        let issues = u32::try_from(issues).unwrap_or(u32::MAX);
        let header = row().key(format!("outside-working-{id}")).center_y().child(
            text("Working")
                .font(LABEL)
                .color(c.muted)
                .min_w(0.)
                .shrink()
                .truncate(),
        );
        let mut block = col()
            .key(format!("outside-work-{id}"))
            .max_w(self.column_width())
            .w_full()
            .gap(6.)
            .child(turn_head(header, c));
        if !outside.tools.is_empty() {
            let key = format!("outside-tools-{id}");
            block = block.child(self.sequence(id, &key, &outside.tools, self.shows_calls(issues)));
        }
        Some(block)
    }

    /// The key of one message of a running turn. The one it writes now has a
    /// name of its own, because it can be quoted.
    pub fn said_key(&self, id: i64, at: usize) -> String {
        if self.jobs.get(&id).is_some_and(|job| job.live.writes(at)) {
            format!("live-reply-{id}")
        } else {
            format!("live-said-{id}-{at}")
        }
    }

    pub fn working(&self, pane: &Pane, id: i64, job: &Job) -> El {
        let block = col()
            .key(format!("live-work-{id}"))
            .max_w(self.column_width())
            .w_full()
            .gap(10.)
            .child(self.header(id, job));
        self.stream_parts(block, (pane, id), &job.live, Some(job))
            .children(self.activity_line(id, job))
    }

    pub fn finishing_work(&self, pane: &Pane, id: i64) -> Option<El> {
        let live = self.work.finishing.get(&id)?;
        let history = self.data.histories.get(&id)?;
        if history.messages.iter().any(|m| {
            m.work
                .as_ref()
                .is_some_and(|w| Some(&w.turn) == live.turn.as_ref())
        }) {
            return None;
        }
        let block = col()
            .key(format!("finishing-{id}"))
            .max_w(self.column_width())
            .w_full()
            .gap(10.);
        Some(self.stream_parts(block, (pane, id), live, None))
    }

    fn stream_parts(
        &self,
        mut block: El,
        (pane, id): (&Pane, i64),
        live: &super::Live,
        job: Option<&Job>,
    ) -> El {
        let calls = self.shows_calls(live.issues);
        for (at, part) in live.parts().iter().enumerate() {
            match part {
                Part::Said(words) if words.trim().is_empty() => (),
                Part::Said(words) => {
                    let Some(job) = job else {
                        let body =
                            self.prose(Some(id), words, false, crate::find::Marks::default());
                        block = block.child(body.key(format!("finishing-said-{id}-{at}")));
                        continue;
                    };
                    let body = self.prose(Some(id), words, false, self.live_marks(id, job, at));
                    block = block.child(if live.writes(at) {
                        Self::selectable_stream(body, pane, id, job)
                    } else {
                        body.key(self.said_key(id, at))
                    });
                }
                Part::Calls(run) if calls => {
                    let phase = if job.is_some() { "live" } else { "finishing" };
                    let key = format!("{phase}-tools-{id}");
                    block = block.child(self.calls(
                        id,
                        (&key, 0),
                        run,
                        job.is_some() && live.writes(at),
                    ));
                }
                Part::Calls(_) => (),
            }
        }
        block
    }

    /// What it does when neither a message nor a running call shows it.
    fn activity_line(&self, id: i64, job: &Job) -> Option<El> {
        let live = &job.live;
        if let Some(note) = live.recent.as_ref().filter(|_| !self.quiet()) {
            return Some(self.muted_line(format!("progress-{id}"), note));
        }
        if job.stopping() || job.permission.is_some() || !live.thinks() {
            return None;
        }
        Some(self.muted_line(format!("thinking-{id}"), "Thinking"))
    }

    fn muted_line(&self, key: String, words: &str) -> El {
        text(words.to_owned())
            .key(key)
            .font(LABEL)
            .color(self.data.colors.muted)
            .w_full()
            .truncate()
            .help(words.to_owned())
    }

    fn show_tools(&self, (thread, message): (i64, i64), title: String, open: bool) -> El {
        let key = format!("tools-{message}");
        let c = self.data.colors;
        let tone = c.muted;
        let state = if open { "Collapse" } else { "Expand" };
        button(
            key,
            format!("{state} {title}"),
            c,
            Action::Work(thread, message),
        )
        .expanded(open)
        .help(if open {
            "Hide what it said and did on the way"
        } else {
            "Show what it said and did on the way"
        })
        .h(26.)
        .px(0.)
        .hover(c.text.alpha(0.))
        .gap(4.)
        .min_w(0.)
        .shrink()
        .child(
            text(title)
                .font(LABEL)
                .min_w(0.)
                .shrink()
                .truncate()
                .color(tone),
        )
        .child(turning(open, 14., tone))
    }

    fn work_heading(&self, m: &Message, disclosure: Option<i64>, label: String, open: bool) -> El {
        let c = self.data.colors;
        let head = row()
            .key(format!("work-{}", m.id))
            .center_y()
            .gap(6.)
            .w_full();
        if let Some(id) = disclosure {
            head.child(self.show_tools((id, m.id), label, open))
        } else {
            head.child(
                text(label)
                    .font(LABEL)
                    .color(c.muted)
                    .min_w(0.)
                    .shrink()
                    .truncate(),
            )
        }
    }

    pub fn saved_work(
        &self,
        line: El,
        thread: Option<i64>,
        m: &Message,
        stopped_actions: Option<El>,
    ) -> El {
        let c = self.data.colors;
        let stopped = stopped_actions.is_some();
        let duration = m
            .work
            .as_ref()
            .map_or(0, |work| u64::from(work.elapsed_ms) / 1000);
        let calls = m
            .work
            .as_ref()
            .is_some_and(|w| w.tools > 0 && self.shows_calls(w.issues));
        let more = calls || m.work.as_ref().is_some_and(|w| w.notes);
        let show = more && thread.is_some() && (!self.quiet() || m.role == "error");
        if !stopped && !show && (self.quiet() || duration < 2) {
            return line;
        }
        let label = work_label(stopped, duration);
        let page = thread.and_then(|id| self.data.histories.get(&id));
        let turn = m.work.as_ref().map(|work| &work.turn);
        let saved = turn
            .and_then(|key| page?.interrupted.get(key))
            .map(|d| Some(d.as_ref()));
        let requested = self.work.expanded.get(&m.id).map(Option::as_ref);
        let details = saved
            .or(requested)
            .filter(|_| show && turn.is_none_or(|key| !self.work.collapsed.contains(key)));
        let head = self.work_heading(m, thread.filter(|_| show), label, details.is_some());
        let edits = m
            .work
            .as_ref()
            .filter(|_| !self.quiet())
            .and_then(|work| page?.edits.get(&work.turn));
        let head = head
            .children(edits.map(|e| self.line_counts(e.added, e.removed)))
            .children(stopped_actions);
        let line = line.child(if stopped {
            head.min_h(26.)
        } else {
            turn_head(head, c)
        });
        let (Some(id), Some(details)) = (thread, details) else {
            return line;
        };
        let body = match details {
            Some(Ok(items)) => self.sequence(id, &format!("calls-{}", m.id), items, calls),
            Some(Err(error)) => text(error.clone()).font(LABEL).color(c.muted).wrap(),
            None => text("Loading…").font(LABEL).color(c.muted),
        };
        line.child(body)
    }
}
