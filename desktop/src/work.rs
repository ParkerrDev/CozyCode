mod files;
mod live;
mod preview;
mod rows;
#[cfg(test)]
mod tests;
mod view;
mod words;

use crate::{Studio, worker::Event};
pub use live::{Live, Part};
use omarchycode::{Output, Tool, ToolState};
use rune::Tx;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

#[derive(serde::Serialize, serde::Deserialize)]
pub enum Update {
    Start(String),
    Text(String),
    /// What is written next is another message.
    NextMessage,
    Progress(String),
    Context(u64),
    Window(u64),
    Tool(Tool),
}

fn label(raw: &str) -> String {
    raw.chars()
        .take(256)
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect::<String>()
        .trim()
        .to_owned()
}

impl Update {
    pub fn event(id: i64, output: Output<'_>) -> Option<Event> {
        use omarchycode::meter::Meter;
        let update = match output {
            Output::Text(text) | Output::Preview(text) => Self::Text(text.into()),
            Output::NextMessage => Self::NextMessage,
            Output::Progress(text) => Self::Progress(label(text)),
            Output::Tool(tool) => Self::Tool(tool.clone()),
            Output::Permission(p) => return Some(Event::Permission(id, p.cloned())),
            Output::Meter(Meter::Window(limit)) => Self::Window(*limit),
            Output::Meter(Meter::Holds(used)) => Self::Context(*used),
            Output::Meter(Meter::Ended { tokens, .. }) => Self::Context(tokens.processed()),
            Output::Meter(Meter::Compacted(facts)) => {
                Self::Context(u64::try_from(facts.after?).ok()?)
            }
            Output::Confirmed(_)
            | Output::Context(_)
            | Output::Usage(_)
            | Output::Plan(_)
            | Output::Meter(_) => {
                return None;
            }
        };
        Some(Event::Stream(id, update))
    }
}

#[derive(Default)]
pub struct State {
    current: files::Current,
    expanded: BTreeMap<i64, Option<Details>>,
    /// An explicit fold survives subsequent history refreshes.
    collapsed: BTreeSet<String>,
    /// Keep the stream painted until the worker returns its saved timeline.
    finishing: BTreeMap<i64, Live>,
    outside: Option<Outside>,
    asked: Option<Instant>,
    /// Opened rows of the work log, by key.
    pub folds: BTreeSet<String>,
}

/// A turn another process runs in the open thread, as far as it has saved.
struct Outside {
    permission: Option<omarchycode::Permission>,
    thread: i64,
    tools: Vec<Tool>,
}

pub type Details = Result<Vec<Tool>, String>;
pub type Running = Result<(Vec<Tool>, Option<omarchycode::Permission>), String>;

const OUTSIDE_POLL: Duration = Duration::from_secs(2);

fn note_text(note: &Tool) -> &str {
    if note.body.output.is_empty() {
        &note.detail
    } else {
        &note.body.output
    }
}

impl Studio {
    pub fn stream_update(&mut self, id: i64, update: Update) {
        if let Update::Start(turn) = &update {
            self.follow_started(id, turn);
        }
        if let Update::Tool(tool) = &update
            && tool.state != ToolState::Running
            && tool.name.to_lowercase().contains("twofa")
        {
            self.wants_twofa();
        }
        let Some(job) = self.jobs.get_mut(&id) else {
            return;
        };
        let starting = matches!(update, Update::Start(_));
        if job.live.apply(update) {
            self.find.update_live(id);
        }
        if starting {
            self.refresh();
        }
    }

    /// Follow a turn that another process, such as `cozycode send`, runs in the
    /// open thread: read the tool calls it saves every two seconds.
    fn poll_outside(&mut self, tx: &mut Tx) -> bool {
        let running = self.active.target.thread.filter(|id| {
            !self.jobs.contains_key(id) && self.thread(*id).is_some_and(|t| t.status == "running")
        });
        let Some(id) = running else {
            self.work.asked = None;
            return self.work.outside.take().is_some();
        };
        let mut changed = false;
        if self.work.outside.as_ref().is_some_and(|o| o.thread != id) {
            self.work.outside = None;
            changed = true;
        }
        if self
            .work
            .asked
            .is_none_or(|at| at.elapsed() >= OUTSIDE_POLL)
            && let Some(worker) = &self.worker
        {
            self.work.asked = Some(Instant::now());
            let task = worker.task(move |store| {
                let live = store.running_tools(id).and_then(|tools| {
                    Ok((
                        tools.map_or_else(Vec::new, |(_, list)| list),
                        store.permission(id)?,
                    ))
                });
                Event::Outside(id, live.map_err(|e| e.to_string()))
            });
            if let Err(e) = task {
                self.note = Some(e.to_string());
            }
        }
        tx.wake_after(OUTSIDE_POLL);
        changed
    }

    pub fn waiting_on(&self, id: i64) -> Option<&omarchycode::Permission> {
        if let Some(job) = self.jobs.get(&id) {
            return job.permission.as_ref().filter(|_| !job.stopping());
        }
        self.work
            .outside
            .as_ref()
            .filter(|o| o.thread == id)?
            .permission
            .as_ref()
    }

    pub fn accept_outside(&mut self, id: i64, running: Running) {
        self.work.outside = match running {
            Ok((tools, permission)) => Some(Outside {
                thread: id,
                tools,
                permission,
            }),
            Err(e) => {
                self.note = Some(e);
                None
            }
        };
    }

    pub fn tick_work(&mut self, tx: &mut Tx) -> bool {
        let mut changed = self.poll_outside(tx);
        if self.jobs.is_empty() || self.panel.is_some() {
            return changed;
        }
        for (&id, job) in self.jobs.iter_mut().take(16) {
            if self
                .data
                .histories
                .get(&id)
                .is_some_and(|page| page.before.is_none())
            {
                changed |= job.live.tick(tx);
            }
        }
        changed
    }

    pub fn message_copy_text(&self, message: &omarchycode::Message) -> String {
        if message.role == "error"
            && message.body == "Stopped"
            && let Some(work) = &message.work
        {
            let saved = self
                .data
                .histories
                .values()
                .find_map(|h| h.interrupted.get(&work.turn));
            let loaded = self.work.expanded.get(&message.id).and_then(Option::as_ref);
            if let Some(Ok(lines)) = saved.map(AsRef::as_ref).or(loaded) {
                let words = lines
                    .iter()
                    .filter(|line| line.name == omarchycode::NOTE)
                    .map(note_text)
                    .collect::<Vec<_>>()
                    .join("\n\n");
                if !words.is_empty() {
                    return words;
                }
            }
        }
        message.body.clone()
    }

    pub fn interrupted_work(&self) -> Interrupted {
        self.data
            .histories
            .values()
            .take(crate::layout::SLOTS.len())
            .flat_map(|page| {
                page.interrupted
                    .iter()
                    .map(|(turn, lines)| (turn.clone(), lines.clone()))
            })
            .collect()
    }

    pub fn toggle_work(&mut self, thread: i64, id: i64) {
        let Some(page) = self.data.histories.get(&thread) else {
            return;
        };
        let Some(work) = page
            .messages
            .iter()
            .find(|m| m.id == id)
            .and_then(|m| m.work.as_ref())
        else {
            return;
        };
        if page.interrupted.contains_key(&work.turn) {
            if self.work.collapsed.remove(&work.turn) {
                return;
            }
            if self.work.collapsed.len() >= 256 {
                self.work.collapsed.pop_first();
            }
            self.work.collapsed.insert(work.turn.clone());
            return;
        }
        self.work.collapsed.remove(&work.turn);
        if self.work.expanded.remove(&id).is_some() {
            return;
        }
        if self.work.expanded.len() >= 64 {
            self.work.expanded.pop_first();
        }
        let turn = work.turn.clone();
        let Some(worker) = &self.worker else { return };
        match worker.task(move |store| {
            Event::Tools(
                id,
                store.reply_calls(thread, &turn).map_err(|e| e.to_string()),
            )
        }) {
            Ok(()) => {
                self.work.expanded.insert(id, None);
            }
            Err(e) => self.note = Some(e.to_string()),
        }
    }

    pub fn accept_tools(&mut self, id: i64, items: Details) {
        if let Some(slot) = self.work.expanded.get_mut(&id) {
            *slot = Some(items);
        }
    }
}

/// Cache only the most recent unanswered turns per visible page. Older work
/// still opens through the same disclosure as a completed reply.
pub type Interrupted = BTreeMap<String, std::sync::Arc<Details>>;

impl crate::worker::History {
    pub fn read_interrupted(
        &mut self,
        store: &omarchycode::Store,
        thread: i64,
        previous: &Interrupted,
    ) {
        let turns = self.messages.iter().rev().filter_map(|m| {
            let work = m.work.as_ref()?;
            (m.role == "error" && (work.notes || work.tools > 0)).then_some(&work.turn)
        });
        for turn in turns.take(8) {
            let lines = previous
                .get(turn)
                .filter(|lines| lines.is_ok())
                .cloned()
                .unwrap_or_else(|| {
                    std::sync::Arc::new(store.reply_calls(thread, turn).map_err(|e| e.to_string()))
                });
            self.interrupted.insert(turn.clone(), lines);
        }
    }
}

impl State {
    pub fn retain_stream(&mut self, id: i64, live: &mut Live) {
        let mut replacement = Live::new();
        replacement.turn.clone_from(&live.turn);
        self.finishing
            .insert(id, std::mem::replace(live, replacement));
    }

    pub fn refreshed(&mut self) {
        self.finishing.clear();
    }

    /// Show these calls below a reply, as if they had been read from the store.
    pub fn show(&mut self, id: i64, items: Vec<Tool>) {
        self.expanded.insert(id, Some(Ok(items)));
    }

    pub fn fold(&mut self, key: String) {
        if self.folds.remove(&key) {
            return;
        }
        if self.folds.len() >= 256 {
            self.folds.pop_first();
        }
        self.folds.insert(key);
    }

    pub fn sample(&mut self, id: i64) {
        let items = [
            (1, "Read", "session.rs", 24, ToolState::Completed),
            (2, "Shell", "Exit 1", 720, ToolState::Failed),
            (3, "Edit file", "session.rs", 360, ToolState::Completed),
            (4, "Shell", "Exit 0", 2340, ToolState::Completed),
        ]
        .into_iter()
        .map(|(number, name, detail, elapsed, state)| {
            let mut tool = Tool::new(name, state).describe(detail);
            tool.number = number;
            tool.elapsed_ms = Some(elapsed);
            tool
        })
        .collect();
        self.show(id, items);
    }

    #[cfg(test)]
    pub fn ready(&self, id: i64) -> bool {
        matches!(self.expanded.get(&id), Some(Some(Ok(_))))
    }
}
