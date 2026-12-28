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
        let live = &job.live;
        // Only the messages stay when calls are hidden.
        let calls = self.shows_calls(live.issues);
        let mut block = col()
            .key(format!("live-work-{id}"))
            .max_w(self.column_width())
            .w_full()
            .gap(10.)
            .child(self.header(id, job));
        for (at, part) in live.parts().iter().enumerate() {
            match part {
                Part::Said(words) if words.trim().is_empty() => (),
                Part::Said(words) => {
                    let body = self.prose(Some(id), words, false, self.live_marks(id, job, at));
                    block = block.child(if live.writes(at) {
                        Self::selectable_stream(body, pane, id, job)
                    } else {
                        body.key(self.said_key(id, at))
                    });
                }
                Part::Calls(run) if calls => {
                    let key = format!("live-tools-{id}");
                    block = block.child(self.calls(id, (&key, 0), run, live.writes(at)));
                }
                Part::Calls(_) => (),
            }
        }
        block.children(self.activity_line(id, job))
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

    pub fn saved_work(&self, line: El, thread: Option<i64>, m: &Message) -> El {
        let (Some(work), Some(id)) = (&m.work, thread) else {
            return line;
        };
        let c = self.data.colors;
        let total = usize::try_from(work.tools).unwrap_or(usize::MAX);
        let duration = u64::from(work.elapsed_ms) / 1000;
        let calls = total != 0 && self.shows_calls(work.issues);
        let more = calls || work.notes;
        if self.quiet() || !more && duration < 2 {
            return line;
        }
        let label = match (m.role == "error" && m.body == "Stopped", duration) {
            (true, 0) => "You stopped this response".into(),
            (true, _) => format!("You stopped after {}", time(duration)),
            (false, 0) => "Worked for under a second".into(),
            (false, _) => format!("Worked for {}", time(duration)),
        };
        let details = self.work.expanded.get(&m.id).filter(|_| more);
        let mut head = row().key(format!("work-{}", m.id)).center_y().gap(6.);
        head = if more {
            head.child(self.show_tools((id, m.id), label, details.is_some()))
        } else {
            head.child(text(label).font(LABEL).color(c.muted))
        };
        if work.issues > 0 {
            let plural = if work.issues == 1 { "" } else { "s" };
            let note = format!("{} issue{plural}", work.issues);
            head = head.child(text(note).font(CAPTION).color(c.error));
        }
        let edits = self
            .data
            .histories
            .get(&id)
            .and_then(|h| h.edits.get(&work.turn))
            .map(|e| self.line_counts(e.added, e.removed));
        head = head.children(edits);
        let line = line.child(turn_head(head, c));
        let Some(details) = details else { return line };
        let body = match details {
            Some(Ok(items)) => self.sequence(id, &format!("calls-{}", m.id), items, calls),
            Some(Err(error)) => text(error.clone()).font(LABEL).color(c.error).wrap(),
            None => text("Loading…").font(LABEL).color(c.muted),
        };
        line.child(col().w_full().pb(8.).child(body))
    }
}
