//! A turn that runs now: here, in another window of this computer, or on
//! another computer. All three are shown the same way.
use super::steps;
use crate::model::{Ask, Entry, Need, Step, StepKind};
use omarchycode::{MAX_REPLY_BYTES, NOTE, Permission, Tail, Tool, access::Wants, seat::Waiting};
use omarchycode_remote::{Stand, Way};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};

/// Tool calls of one turn that stay on the screen.
const SHOWN: usize = 256;
const GAP: &str = "\n\n…\n\n";

/// Who runs it.
#[derive(Clone, Debug)]
pub enum Runs {
    /// This process. Setting it stops the agent.
    Here(Arc<AtomicBool>),
    /// Another process on this computer.
    Outside,
    /// Another computer. It is told what the person wants.
    There(Arc<AtomicU8>),
}

/// What [`Runs::There`] is told.
pub const FOLLOW: u8 = 0;
pub const STOP: u8 = 1;
pub const LEAVE: u8 = 2;

/// The words and calls in the order they came.
#[derive(Clone, Debug)]
enum Part {
    Text(String),
    Tools(Vec<Tool>),
}

/// A turn that another process runs, as it saves it: its messages and calls
/// every few seconds, and the end of the message it writes now more often.
#[derive(Clone, Debug, Default)]
struct Seen {
    lines: Vec<Tool>,
    words: String,
    /// The message before, until it is among the lines.
    past: String,
    calls: u32,
}

impl Seen {
    fn hear(&mut self, tail: &Tail) {
        let called = tail.tools > self.calls;
        self.calls = tail.tools;
        let next = if tail.clipped {
            called && !self.words.is_empty() && !meets(&self.words, &tail.text)
        } else {
            !tail.text.starts_with(self.words.as_str())
        };
        if next && !tail.text.is_empty() {
            self.past = std::mem::take(&mut self.words);
        }
        merge(&mut self.words, &tail.text, tail.clipped);
    }

    /// Whether these words are among the lines already.
    fn told(&self, words: &str) -> bool {
        let words = words.trim().trim_start_matches('…');
        let mut notes = self.lines.iter().rev().filter(|l| l.name == NOTE).take(8);
        words.is_empty() || notes.any(|note| note.body.output.trim_end().ends_with(words))
    }

    fn parts(&self) -> Vec<Part> {
        let mut parts = Vec::new();
        for line in &self.lines {
            match (parts.last_mut(), line.name == NOTE) {
                (_, true) => parts.push(Part::Text(line.body.output.clone())),
                (Some(Part::Tools(calls)), false) => calls.push(line.clone()),
                (_, false) => parts.push(Part::Tools(vec![line.clone()])),
            }
        }
        let rest = [&self.past, &self.words].into_iter();
        let rest = rest.filter(|words| !self.told(words));
        parts.extend(rest.map(|words| Part::Text(words.clone())));
        parts
    }
}

#[derive(Clone, Debug)]
pub struct Live {
    pub runs: Runs,
    pub turn: Option<String>,
    pub began: Instant,
    pub ask: Option<Permission>,
    /// Someone asked it to stop.
    pub stopping: bool,
    /// The message it answers, until the store has it.
    pub sent: Option<(String, Vec<String>)>,
    /// The message itself, while it is on its way to another computer.
    pub away: Option<(Way, Waiting)>,
    parts: Vec<Part>,
    /// The last message is over: what follows is another one.
    over: bool,
    /// What was seen of a turn of another process.
    seen: Seen,
    bytes: usize,
    note: String,
    /// When something was heard of it last.
    pub heard: Instant,
}

pub enum Update {
    Text(String),
    NextMessage,
    Note(String),
    Tool(Tool),
    Ask(Option<Permission>),
}

impl Live {
    pub fn new(runs: Runs) -> Self {
        Self {
            runs,
            turn: None,
            began: Instant::now(),
            ask: None,
            stopping: false,
            sent: None,
            away: None,
            parts: Vec::new(),
            over: false,
            seen: Seen::default(),
            bytes: 0,
            note: String::new(),
            heard: Instant::now(),
        }
    }

    /// Seconds it has run already when it is first seen.
    pub fn since(mut self, seconds: u64) -> Self {
        self.date(seconds);
        self
    }

    pub fn date(&mut self, seconds: u64) {
        let began = Instant::now().checked_sub(Duration::from_secs(seconds));
        self.began = began.unwrap_or(self.began);
    }

    pub fn here(&self) -> bool {
        matches!(self.runs, Runs::Here(_))
    }

    /// A message that nobody knows to have arrived on another computer.
    pub fn leaving(&self) -> Option<&Waiting> {
        let (way, item) = self.away.as_ref()?;
        (way.stand() != Stand::Arrived).then_some(item)
    }

    pub fn outside(&self) -> bool {
        matches!(self.runs, Runs::Outside)
    }

    pub fn update(&mut self, update: Update) {
        match update {
            Update::Text(text) => self.text(&text),
            Update::NextMessage => self.over = true,
            Update::Note(note) => self.note = note,
            Update::Tool(tool) => self.tool(tool),
            Update::Ask(ask) => self.ask = ask,
        }
    }

    fn text(&mut self, text: &str) {
        let room = MAX_REPLY_BYTES.saturating_sub(self.bytes).min(text.len());
        let Some(text) = text.get(..text.floor_char_boundary(room)) else {
            return;
        };
        if text.is_empty() {
            return;
        }
        self.bytes = self.bytes.saturating_add(text.len());
        self.note.clear();
        let over = std::mem::take(&mut self.over);
        match self.parts.last_mut() {
            Some(Part::Text(last)) if !over || last.trim().is_empty() => last.push_str(text),
            _ => self.parts.push(Part::Text(text.to_owned())),
        }
    }

    fn tool(&mut self, tool: Tool) {
        self.note.clear();
        let calls = self.parts.iter_mut().rev().filter_map(|part| match part {
            Part::Tools(calls) => Some(calls),
            Part::Text(_) => None,
        });
        for known in calls.flatten() {
            if known.number == tool.number {
                *known = tool;
                return;
            }
        }
        if let Some(Part::Tools(calls)) = self.parts.last_mut() {
            if calls.len() >= SHOWN {
                calls.remove(0);
            }
            calls.push(tool);
        } else {
            self.parts.push(Part::Tools(vec![tool]));
        }
    }

    /// What another process saved about its turn since the last look: its
    /// calls every few seconds, the end of its words more often.
    pub fn look(&mut self, tail: Option<&Tail>, tools: Option<Vec<Tool>>) -> bool {
        let size = |seen: &Seen| (seen.words.len(), seen.past.len(), seen.lines.len());
        let before = (size(&self.seen), self.note.clone());
        let mut changed = false;
        if let Some(new) = tools {
            let state = |calls: &[Tool]| calls.iter().map(|t| t.state).collect::<Vec<_>>();
            changed = state(&new) != state(&self.seen.lines);
            self.seen.lines = new;
        }
        if let Some(tail) = tail {
            self.seen.hear(tail);
            let calls = self.seen.lines.iter().filter(|l| l.name != NOTE).count();
            let known = u32::try_from(calls).unwrap_or(u32::MAX);
            let runs = tail.tools > tail.completed.saturating_add(tail.problems);
            self.note = if runs && tail.tools > known {
                tail.tool.clone()
            } else {
                String::new()
            };
        }
        self.parts = self.seen.parts();
        changed || before != (size(&self.seen), self.note.clone())
    }

    /// Numbers below zero name the parts of a turn that is not saved yet.
    pub fn entries(&self) -> Vec<Entry> {
        let mut out = Vec::new();
        if let Some((body, files)) = &self.sent {
            out.push(Entry::Said {
                id: 0,
                body: body.clone(),
                files: files.clone(),
            });
        }
        for (part, id) in self.parts.iter().zip((i64::MIN..0).rev()) {
            out.push(match part {
                Part::Text(text) => Entry::Reply {
                    id,
                    body: text.clone(),
                },
                Part::Tools(calls) => Entry::Steps {
                    id,
                    steps: steps::steps(calls),
                    open: false,
                },
            });
        }
        if !self.note.is_empty() {
            self.put_note(&mut out);
        }
        out
    }

    /// What it does right now, as a step that is not over.
    fn put_note(&self, out: &mut Vec<Entry>) {
        let step = Step {
            kind: StepKind::Other,
            title: self.note.clone(),
            running: true,
            ..Step::default()
        };
        if let Some(Entry::Steps { steps, .. }) = out.last_mut() {
            steps.push(step);
        } else {
            out.push(Entry::Steps {
                id: i64::MIN,
                steps: vec![step],
                open: false,
            });
        }
    }

    pub fn asks(&self) -> Option<Ask> {
        self.ask.as_ref().map(ask)
    }

    /// Asks the agent to stop. Another process is asked through the store.
    pub fn stop(&mut self) {
        self.stopping = true;
        match &self.runs {
            Runs::Here(token) => token.store(true, Ordering::Release),
            Runs::There(wish) => wish.store(STOP, Ordering::Release),
            Runs::Outside => {}
        }
    }
}

pub fn ask(request: &Permission) -> Ask {
    Ask {
        what: if request.is_question() {
            format!("{}\nAnswer in CozyCode desktop.", request.summary())
        } else {
            request.summary()
        },
        ticket: request.ticket.clone(),
        need: match request.wants {
            Wants::Tool => Need::Tool,
            Wants::Sudo => Need::Root,
            Wants::Password => Need::Password,
        },
        ..Ask::default()
    }
}

/// Bytes that both the end of a text and the beginning of a window hold.
fn shared(known: &str, seen: &str) -> Option<usize> {
    let from = known.len().saturating_sub(seen.len());
    let end = known.get(known.ceil_char_boundary(from)..)?;
    let mut ends = end.char_indices().filter_map(|(at, _)| end.get(at..));
    ends.find(|end| seen.starts_with(end)).map(str::len)
}

/// Whether a window goes on from the words already known.
fn meets(known: &str, seen: &str) -> bool {
    shared(known, seen).is_some()
}

/// Grows a text by a window on its end.
fn merge(known: &mut String, seen: &str, clipped: bool) {
    if !clipped {
        // The window still holds everything.
        if known.as_str() != seen {
            seen.clone_into(known);
        }
        return;
    }
    match shared(known, seen) {
        Some(end) => known.push_str(seen.get(end..).unwrap_or_default()),
        None if known.is_empty() => *known = format!("…{seen}"),
        None => {
            known.push_str(GAP);
            known.push_str(seen);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use omarchycode::ToolState;

    fn tool(number: u32, state: ToolState) -> Tool {
        let mut tool = Tool::new("Shell", state);
        tool.number = number;
        tool
    }

    #[test]
    fn words_and_calls_keep_their_order() {
        let mut live = Live::new(Runs::Outside);
        live.update(Update::Text("I look ".into()));
        live.update(Update::Text("first.".into()));
        live.update(Update::Tool(tool(1, ToolState::Running)));
        live.update(Update::Tool(tool(2, ToolState::Running)));
        live.update(Update::Text("Found it.".into()));
        // A late end belongs to its own call.
        live.update(Update::Tool(tool(1, ToolState::Completed)));
        let entries = live.entries();
        let [
            Entry::Reply { body, id: -1 },
            Entry::Steps { steps, id: -2, .. },
            Entry::Reply { body: last, id: -3 },
        ] = entries.as_slice()
        else {
            return assert_eq!(entries.len(), 3, "{entries:?}");
        };
        assert_eq!(
            (body.as_str(), last.as_str()),
            ("I look first.", "Found it.")
        );
        assert_eq!(
            steps.iter().map(|s| s.running).collect::<Vec<_>>(),
            [false, true]
        );
    }

    #[test]
    fn each_message_stands_on_its_own() {
        let mut live = Live::new(Runs::Outside);
        live.update(Update::Text("One.".into()));
        live.update(Update::NextMessage);
        live.update(Update::Text("Two.".into()));
        assert_eq!(live.entries().len(), 2);
    }

    #[test]
    fn a_turn_of_another_process_keeps_its_order() {
        let mut live = Live::new(Runs::Outside);
        let tail = |text: &str, tools| Tail {
            text: text.into(),
            tools,
            completed: tools,
            ..Tail::default()
        };
        let mut note = Tool::new(NOTE, ToolState::Completed);
        note.body.output = "I look first.".into();
        let call = tool(1, ToolState::Completed);
        let said = |live: &Live| -> Vec<String> {
            let entries = live.entries().into_iter();
            let words = entries.map(|e| match e {
                Entry::Reply { body, .. } => body,
                _ => "calls".into(),
            });
            words.collect()
        };
        live.look(Some(&tail("I look first.", 0)), None);
        assert_eq!(said(&live), ["I look first."]);
        // The next message begins before the one before it is saved.
        live.look(Some(&tail("Found", 1)), None);
        assert_eq!(said(&live), ["I look first.", "Found"]);
        live.look(Some(&tail("Found it.", 1)), Some(vec![note, call]));
        assert_eq!(said(&live), ["I look first.", "calls", "Found it."]);
    }

    #[test]
    fn a_window_on_the_end_of_a_text_grows_it() {
        let mut known = String::new();
        merge(&mut known, "Hello wor", false);
        merge(&mut known, "Hello world, é", false);
        merge(&mut known, "world, é and more", true);
        assert_eq!(known, "Hello world, é and more");
        merge(&mut known, "é and more", true);
        assert_eq!(known, "Hello world, é and more");
        merge(&mut known, "something else", true);
        assert_eq!(known, format!("Hello world, é and more{GAP}something else"));
        let mut late = String::new();
        merge(&mut late, "in the middle", true);
        assert_eq!(late, "…in the middle");
    }

    #[test]
    fn looking_twice_changes_nothing() {
        let mut live = Live::new(Runs::Outside);
        let tail = Tail {
            text: "On it".into(),
            tools: 1,
            tool: "Shell".into(),
            ..Tail::default()
        };
        assert!(live.look(Some(&tail), None));
        assert_eq!(live.entries().len(), 2, "the words and the call that runs");
        assert!(!live.look(Some(&tail), None));
        assert!(live.look(Some(&tail), Some(vec![tool(1, ToolState::Running)])));
        assert!(!live.look(Some(&tail), Some(vec![tool(1, ToolState::Running)])));
        assert!(live.look(None, Some(vec![tool(1, ToolState::Completed)])));
    }
}
