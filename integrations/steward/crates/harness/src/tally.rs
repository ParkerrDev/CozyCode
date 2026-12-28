//! What one transcript holds, counted by day: every tool call by the name
//! the harness gave it, every skill invocation and mention, every file
//! inside a skill that was read, and every tool definition the harness wrote
//! down. Names are kept as the harness spelled them and are matched to MCP
//! servers and skills only when a report is made, so a server or skill added
//! later is still found in older transcripts without reading them again.

use crate::model::DAY;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The most rows one transcript keeps; past it, rows are dropped and the
/// tally says so.
pub const MAX_ROWS: usize = 200_000;
/// The most calls waiting for their result at once.
pub const MAX_PENDING: usize = 4_096;

/// What a row counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// A tool call; `name` is the tool as the harness spelled it.
    Call,
    /// A skill tool's call; `name` is the skill it asked for.
    SkillTool,
    /// A read of `skills/<name>/SKILL.md`.
    SkillRead,
    /// A read of another file in a skill; `detail` is its path inside it.
    Reference,
    /// `/name` or `$name` in a prompt; `name` keeps the sigil.
    Mention,
    /// A tool's definition; `bytes` is its length, the largest seen.
    Definition,
}

/// Which row: what it counts, the names, and the day (days since the epoch;
/// 0 for definitions).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Key {
    pub kind: Kind,
    pub name: String,
    pub detail: String,
    pub day: i64,
}

/// A row's counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cell {
    pub count: u64,
    pub bytes: u64,
    /// The newest event, in seconds since the epoch.
    pub last: i64,
}

#[derive(Serialize, Deserialize)]
struct Row {
    #[serde(flatten)]
    key: Key,
    #[serde(flatten)]
    cell: Cell,
}

/// The rows of one transcript, or of many merged.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Stored", into = "Stored")]
pub struct Tally {
    rows: BTreeMap<Key, Cell>,
    /// Whether rows were dropped at [`MAX_ROWS`].
    pub dropped: bool,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    rows: Vec<Row>,
    dropped: bool,
}

impl From<Stored> for Tally {
    fn from(stored: Stored) -> Self {
        let rows = stored
            .rows
            .into_iter()
            .take(MAX_ROWS)
            .map(|row| (row.key, row.cell))
            .collect();
        Self {
            rows,
            dropped: stored.dropped,
        }
    }
}

impl From<Tally> for Stored {
    fn from(tally: Tally) -> Self {
        Self {
            rows: tally
                .rows
                .into_iter()
                .map(|(key, cell)| Row { key, cell })
                .collect(),
            dropped: tally.dropped,
        }
    }
}

/// The day an event at `at` seconds since the epoch falls on.
#[must_use]
pub fn day_of(at: i64) -> i64 {
    at.div_euclid(DAY)
}

impl Tally {
    fn cell(&mut self, key: Key) -> Option<&mut Cell> {
        if !self.rows.contains_key(&key) && self.rows.len() >= MAX_ROWS {
            self.dropped = true;
            return None;
        }
        Some(self.rows.entry(key).or_default())
    }

    /// Counts one event at `at`, with `bytes` of result so far, and returns
    /// its row for [`Tally::add_bytes`].
    pub fn record(&mut self, kind: Kind, name: &str, detail: &str, at: i64) -> Option<Key> {
        let key = Key {
            kind,
            name: clip(name),
            detail: clip(detail),
            day: day_of(at),
        };
        let cell = self.cell(key.clone())?;
        cell.count = cell.count.saturating_add(1);
        cell.last = cell.last.max(at);
        Some(key)
    }

    /// Adds result bytes to a row an earlier [`Tally::record`] returned.
    pub fn add_bytes(&mut self, key: &Key, bytes: u64) {
        if let Some(cell) = self.rows.get_mut(key) {
            cell.bytes = cell.bytes.saturating_add(bytes);
        }
    }

    /// Notes a tool's definition and its length, keeping the largest seen.
    /// A length of 0 says only that the tool exists.
    pub fn define(&mut self, name: &str, chars: u64) {
        let key = Key {
            kind: Kind::Definition,
            name: clip(name),
            detail: String::new(),
            day: 0,
        };
        if let Some(cell) = self.cell(key) {
            cell.count = cell.count.saturating_add(1);
            cell.bytes = cell.bytes.max(chars);
        }
    }

    /// Adds every row of `other`.
    pub fn merge(&mut self, other: &Self) {
        self.dropped |= other.dropped;
        for (key, add) in &other.rows {
            let Some(cell) = self.cell(key.clone()) else {
                return;
            };
            cell.count = cell.count.saturating_add(add.count);
            cell.last = cell.last.max(add.last);
            cell.bytes = if key.kind == Kind::Definition {
                cell.bytes.max(add.bytes)
            } else {
                cell.bytes.saturating_add(add.bytes)
            };
        }
    }

    /// Every row, in key order.
    pub fn rows(&self) -> impl Iterator<Item = (&Key, &Cell)> {
        self.rows.iter()
    }

    /// Whether nothing was counted.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

/// At most 200 characters of a name from someone else's file.
fn clip(text: &str) -> String {
    text.chars()
        .filter(|ch| !ch.is_control())
        .take(200)
        .collect()
}

/// Calls waiting for their results, by the call's id: the rows their result
/// bytes go to. Kept between reads of a growing transcript.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    calls: BTreeMap<String, Vec<Key>>,
}

impl Pending {
    /// Waits for the result of call `id`, which goes to `rows`.
    pub fn wait(&mut self, id: &str, rows: Vec<Key>) {
        if id.is_empty() || rows.is_empty() {
            return;
        }
        if self.calls.len() >= MAX_PENDING
            && let Some(oldest) = self.calls.keys().next().cloned()
        {
            self.calls.remove(&oldest);
        }
        self.calls.insert(clip(id), rows);
    }

    /// Gives call `id`'s result of `bytes` to its rows, shared evenly.
    pub fn resolve(&mut self, id: &str, bytes: u64, tally: &mut Tally) {
        let Some(rows) = self.calls.remove(id) else {
            return;
        };
        let count = u64::try_from(rows.len()).unwrap_or(1).max(1);
        let share = bytes.checked_div(count).unwrap_or(0);
        for key in &rows {
            tally.add_bytes(key, share);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_count_by_day_and_results_go_to_their_calls() {
        let mut tally = Tally::default();
        let mut pending = Pending::default();
        let a = tally.record(Kind::Call, "mcp__s__t", "", DAY * 3).unwrap();
        let b = tally.record(Kind::Call, "exec", "", DAY * 3 + 5).unwrap();
        pending.wait("c1", vec![a.clone(), b.clone()]);
        pending.resolve("c1", 100, &mut tally);
        pending.resolve("c1", 100, &mut tally);
        tally.define("mcp__s__t", 40);
        tally.define("mcp__s__t", 10);
        let rows: Vec<(&Key, &Cell)> = tally.rows().collect();
        assert_eq!(rows.len(), 3);
        let cell = |key: &Key| *tally.rows().find(|(k, _)| *k == key).unwrap().1;
        assert_eq!(cell(&a).bytes, 50);
        assert_eq!(cell(&b).last, DAY * 3 + 5);
        let text = serde_json::to_string(&tally).unwrap();
        let back: Tally = serde_json::from_str(&text).unwrap();
        assert_eq!(back, tally);
        let mut sum = Tally::default();
        sum.merge(&tally);
        sum.merge(&tally);
        let def = sum
            .rows()
            .find(|(k, _)| k.kind == Kind::Definition)
            .unwrap();
        assert_eq!((def.1.count, def.1.bytes), (4, 40));
    }
}
