//! A turn that runs now: its messages and calls in the order they came.
use omarchycode::{MAX_REPLY_BYTES, Tool, ToolState};
use rune::Tx;
use std::time::{Duration, Instant};

use super::Update;

/// Newest calls that keep their whole text.
const WHOLE: usize = 256;

pub enum Part {
    /// One message of the agent.
    Said(String),
    /// The calls between two messages.
    Calls(Vec<Tool>),
}

pub struct Live {
    pub turn: Option<String>,
    pub context: Option<u64>,
    pub window: Option<u64>,
    parts: Vec<Part>,
    /// The last message is over: what is written next is another one.
    over: bool,
    bytes: usize,
    pub(crate) recent: Option<String>,
    total: u32,
    pub(super) issues: u32,
    started: Instant,
    pub(super) seconds: u64,
}

impl Live {
    pub fn new() -> Self {
        Self {
            turn: None,
            context: None,
            window: None,
            parts: Vec::new(),
            over: false,
            bytes: 0,
            recent: None,
            total: 0,
            issues: 0,
            started: Instant::now(),
            seconds: 0,
        }
    }

    pub(crate) fn restore_time(&mut self, seconds: u64) {
        if let Some(started) = Instant::now().checked_sub(Duration::from_secs(seconds)) {
            self.started = started;
        }
    }

    pub(crate) fn between_messages(&self) -> bool {
        self.over
    }

    pub fn parts(&self) -> &[Part] {
        &self.parts
    }

    /// Whether the agent did or said anything yet.
    pub fn began(&self) -> bool {
        !self.parts.is_empty()
    }

    /// The message it writes now, which may turn out to be the answer.
    pub fn reply(&self) -> &str {
        match self.parts.last() {
            Some(Part::Said(words)) => words,
            _ => "",
        }
    }

    /// Whether this is the part it works on now.
    pub fn writes(&self, at: usize) -> bool {
        self.parts.len() == at.saturating_add(1)
    }

    /// Neither words nor a call that runs or went well are the last there is.
    pub(super) fn thinks(&self) -> bool {
        match self.parts.last() {
            None => true,
            Some(Part::Said(_)) => self.over,
            Some(Part::Calls(calls)) => {
                let runs = calls.iter().any(|t| t.state == ToolState::Running);
                !runs && calls.last().is_some_and(|t| t.state.problem())
            }
        }
    }

    /// Every message so far, each with its place among the parts.
    pub fn said(&self) -> impl Iterator<Item = (usize, &str)> {
        let parts = self.parts.iter().enumerate();
        parts.filter_map(|(at, part)| match part {
            Part::Said(words) => Some((at, words.as_str())),
            Part::Calls(_) => None,
        })
    }

    pub fn calls(&self) -> impl DoubleEndedIterator<Item = &Tool> {
        self.parts.iter().flat_map(|part| match part {
            Part::Calls(calls) => calls.as_slice(),
            Part::Said(_) => &[],
        })
    }

    /// Whole seconds since the turn began here.
    pub fn seconds(&self) -> u64 {
        self.started.elapsed().as_secs()
    }

    pub(crate) fn apply(&mut self, update: Update) -> bool {
        match update {
            Update::Start(turn) => self.turn = Some(turn),
            Update::Text(text) => return self.hear(&text),
            Update::NextMessage => self.over = true,
            Update::Progress(note) => self.recent = Some(note),
            Update::Context(used) => self.context = Some(used),
            Update::Window(limit) => self.window = (limit > 0).then_some(limit),
            Update::Tool(tool) => self.call(tool),
        }
        false
    }

    fn hear(&mut self, text: &str) -> bool {
        let room = MAX_REPLY_BYTES.saturating_sub(self.bytes);
        let end = text.floor_char_boundary(room.min(text.len()));
        let Some(words) = text.get(..end).filter(|words| !words.is_empty()) else {
            return false;
        };
        self.bytes = self.bytes.saturating_add(words.len());
        self.recent = None;
        let over = std::mem::take(&mut self.over);
        match self.parts.last_mut() {
            // A message without words was none.
            Some(Part::Said(last)) if !over || last.trim().is_empty() => last.push_str(words),
            _ => self.parts.push(Part::Said(words.to_owned())),
        }
        true
    }

    fn call(&mut self, tool: Tool) {
        self.recent = None;
        self.issues = self.issues.saturating_add(u32::from(tool.state.problem()));
        if tool.number <= self.total {
            let mut calls = self.parts.iter_mut().rev().filter_map(Part::calls_mut);
            if let Some(row) = calls.find_map(|c| c.iter_mut().find(|t| t.number == tool.number)) {
                *row = tool;
            }
            return;
        }
        self.total = tool.number;
        self.over = true;
        if self.reply().trim().is_empty() && matches!(self.parts.last(), Some(Part::Said(_))) {
            self.parts.pop();
        }
        if let Some(Part::Calls(calls)) = self.parts.last_mut() {
            calls.push(tool);
        } else {
            self.parts.push(Part::Calls(vec![tool]));
        }
        let calls = self.parts.iter_mut().rev().filter_map(Part::calls_mut);
        if let Some(old) = calls.flat_map(|c| c.iter_mut().rev()).nth(WHOLE) {
            old.brief();
        }
    }

    pub(super) fn tick(&mut self, tx: &mut Tx) -> bool {
        let elapsed = self.started.elapsed();
        let seconds = elapsed.as_secs();
        let next = Duration::from_secs(seconds.saturating_add(1));
        tx.wake_after(next.saturating_sub(elapsed));
        std::mem::replace(&mut self.seconds, seconds) != seconds
    }
}

impl Part {
    fn calls_mut(&mut self) -> Option<&mut Vec<Tool>> {
        match self {
            Self::Calls(calls) => Some(calls),
            Self::Said(_) => None,
        }
    }
}
