//! What a tool was asked and what it answered, shortened. It stays in this
//! computer's store: phone views and activity exports read only the labels.
use super::{Log, Tool};
use crate::{Result, Store};
use rusqlite::{Connection, params};
use serde_json::Value;
use std::collections::BTreeMap;

const INPUT: usize = 4_096;
const OUTPUT: usize = 12_288;
/// A message of the agent, which is read whole.
const WORDS: usize = 64 * 1024;
/// Calls whose whole text is kept, the newest of a turn.
const KEPT: usize = 256;
/// What stays of an older call, so that its line still says what it was.
const BRIEF: usize = 240;

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct Body {
    pub input: String,
    pub output: String,
    /// Private scratch file names only. Earlier workers omit this field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub captures: Vec<String>,
    /// Lines added and removed, when the provider sent the change itself.
    pub lines: Option<(u32, u32)>,
}

// An ordinary tool cannot supply the record separator. shorten() strips
// controls. Only bodies carrying captures need an envelope in the old column.
impl Body {
    fn stored_output(&self) -> std::borrow::Cow<'_, str> {
        if self.captures.is_empty() {
            return std::borrow::Cow::Borrowed(&self.output);
        }
        std::borrow::Cow::Owned(format!(
            "\u{1e}{}\n{}",
            self.captures.join(" "),
            self.output
        ))
    }

    fn restore(mut self) -> Self {
        if let Some((names, text)) = self
            .output
            .strip_prefix('\u{1e}')
            .and_then(|s| s.split_once('\n'))
        {
            self.captures = names
                .split_whitespace()
                .take(4)
                .map(str::to_owned)
                .collect();
            self.output = text.to_owned();
        }
        self
    }
}

/// File edits of one turn, as far as providers reported their lines.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Edits {
    pub added: u32,
    pub removed: u32,
}

fn safe(ch: char) -> bool {
    (!ch.is_control() || ch == '\n' || ch == '\t')
        && !matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Keep the start and the end of a long text, where commands say the most.
fn shorten(text: &str, limit: usize) -> String {
    let text = text.trim_end();
    if text.len() <= limit {
        return text.chars().filter(|c| safe(*c)).collect();
    }
    let half = limit.saturating_sub(32) / 2;
    let head = text
        .get(..text.floor_char_boundary(half))
        .unwrap_or_default();
    let from = text.ceil_char_boundary(text.len().saturating_sub(half));
    let tail = text.get(from..).unwrap_or_default();
    format!("{head}\n(part left out)\n{tail}")
        .chars()
        .filter(|c| safe(*c))
        .collect()
}

fn field<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|key| value.get(*key)?.as_str())
        .filter(|text| !text.is_empty())
}

fn todos(input: &Value) -> Option<String> {
    let items = input.get("todos").or_else(|| input.get("plan"))?;
    let lines: Vec<String> = items
        .as_array()?
        .iter()
        .take(64)
        .filter_map(|item| {
            let mark = match field(item, &["status"])? {
                "completed" => '✓',
                "in_progress" | "inProgress" => '◉',
                _ => '○',
            };
            Some(format!(
                "{mark} {}",
                field(item, &["content", "step", "text"])?
            ))
        })
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// The part of a tool's arguments a person would read.
#[must_use]
pub(crate) fn asked(input: &Value) -> String {
    if let Some(list) = todos(input) {
        return list;
    }
    let main = field(
        input,
        &[
            "command",
            "file_path",
            "filePath",
            "path",
            "pattern",
            "query",
            "url",
            "description",
            "prompt",
        ],
    );
    match (main, input) {
        (Some(text), _) => text.to_owned(),
        (None, Value::String(text)) => text.clone(),
        (None, Value::Null) => String::new(),
        (None, Value::Object(map)) if map.is_empty() => String::new(),
        _ => input.to_string(),
    }
}

/// Text of a tool result: a string, or the text parts of a list.
#[must_use]
pub(crate) fn answered(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .take(64)
            .filter_map(|part| {
                field(part, &["text"]).or_else(|| field(part.get("content")?, &["text"]))
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// Added and removed lines of a unified diff, without its file headers.
#[must_use]
pub(crate) fn counted(diff: &str) -> (u32, u32) {
    diff.lines()
        .fold((0_u32, 0_u32), |(added, removed), line| match line {
            l if l.starts_with("+++") || l.starts_with("---") => (added, removed),
            l if l.starts_with('+') => (added.saturating_add(1), removed),
            l if l.starts_with('-') => (added, removed.saturating_add(1)),
            _ => (added, removed),
        })
}

/// The first line that says something, for the closed row of a longer text.
#[must_use]
pub(crate) fn first_line(text: &str) -> &str {
    text.lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default()
}

/// Keep what one stored call was asked and answered, when there is any of it.
pub(crate) fn keep(db: &Connection, activity: i64, body: &Body) -> Result<()> {
    if *body == Body::default() {
        return Ok(());
    }
    db.prepare_cached(
        "INSERT INTO tool_bodies(activity,input,output,added,removed) VALUES(?,?,?,?,?)",
    )?
    .execute(params![
        activity,
        body.input,
        body.stored_output(),
        body.lines.map(|l| l.0),
        body.lines.map(|l| l.1)
    ])?;
    Ok(())
}

impl Tool {
    #[must_use]
    pub fn carry(mut self, input: &str, output: &str) -> Self {
        self.body.input = shorten(input, INPUT);
        self.body.output = shorten(output, OUTPUT);
        self
    }

    /// Show a change instead of the words the tool answered with.
    #[must_use]
    pub fn changed(mut self, diff: &str) -> Self {
        if !diff.trim().is_empty() {
            self.body.lines = Some(counted(diff));
            self.body.output = shorten(diff, OUTPUT);
        }
        self
    }

    /// A message on the way to the answer, as a line between the calls.
    pub(super) fn note(text: &str) -> Self {
        let mut line = Self::new(super::NOTE, crate::ToolState::Completed);
        line = line.describe(first_line(text));
        line.body.output = shorten(text, WORDS);
        line
    }

    /// Keep of a call only what its line needs.
    pub fn brief(&mut self) {
        let body = &mut self.body;
        let line = first_line(&body.input);
        body.input = line
            .get(..line.floor_char_boundary(BRIEF))
            .unwrap_or_default()
            .to_owned();
        body.output.clear();
        body.captures.clear();
    }

    pub(super) fn merge(&mut self, next: &Body) {
        if !next.input.is_empty() {
            self.body.input.clone_from(&next.input);
        }
        if !next.output.is_empty() {
            self.body.output.clone_from(&next.output);
        }
        if !next.captures.is_empty() {
            self.body.captures.clone_from(&next.captures);
        }
        self.body.lines = next.lines.or(self.body.lines);
    }
}

impl Log {
    /// Shorten the text of calls that are long past.
    pub(super) fn trim(&mut self) {
        let old = self
            .tools
            .len()
            .checked_sub(KEPT.saturating_add(1))
            .and_then(|index| self.tools.get_mut(index));
        if let Some(entry) = old {
            entry.tool.brief();
        }
    }

    pub(super) fn save_bodies(&self, db: &Connection, thread: i64, turn: &str) -> Result<()> {
        let mut insert = db.prepare_cached(
            "INSERT INTO tool_bodies(activity,input,output,added,removed)
             SELECT id,?3,?4,?5,?6 FROM activity WHERE thread=?1 AND source=?2",
        )?;
        for entry in self.tools.iter().take(1024) {
            let (number, body) = (entry.tool.number, &entry.tool.body);
            if *body == Body::default() {
                continue;
            }
            insert.execute(params![
                thread,
                format!("local:{turn}:{}", number.saturating_sub(1)),
                body.input,
                body.stored_output(),
                body.lines.map(|l| l.0),
                body.lines.map(|l| l.1)
            ])?;
        }
        Ok(())
    }
}

impl Store {
    /// Like `reply_tools`, with what each call was asked and answered. For the
    /// screen of this computer only.
    /// # Errors
    /// Returns database errors or an invalid turn reference.
    pub fn reply_calls(&self, thread: i64, turn: &str) -> Result<Vec<Tool>> {
        Self::lines_with_words(&self.db()?, (thread, turn), true)
    }

    /// The lines of a turn with its messages, and with what its calls were
    /// asked and answered when `calls` says so.
    pub(super) fn lines_with_words(
        db: &Connection,
        (thread, turn): (i64, &str),
        calls: bool,
    ) -> Result<Vec<Tool>> {
        let tools = Self::turn_lines(db, thread, turn)?;
        let mut stmt = db.prepare(
            "SELECT a.id,b.input,b.output,b.added,b.removed
             FROM activity a JOIN tool_bodies b ON b.activity=a.id
             WHERE a.thread=? AND a.source GLOB ? AND (? OR a.title=?)
             ORDER BY a.id DESC LIMIT ?",
        )?;
        let source = format!("local:{turn}:*");
        let which = params![thread, source, calls, super::NOTE, super::LINES];
        let mut bodies = stmt
            .query_map(which, |r| {
                let lines: (Option<u32>, Option<u32>) = (r.get(3)?, r.get(4)?);
                Ok((
                    r.get::<_, i64>(0)?,
                    Body {
                        input: r.get(1)?,
                        output: r.get(2)?,
                        lines: lines.0.zip(lines.1),
                        ..Body::default()
                    }
                    .restore(),
                ))
            })?
            .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
        let whole = tools.into_iter().map(|(id, mut tool)| {
            tool.body = bodies.remove(&id).unwrap_or_default();
            tool
        });
        Ok(whole.collect())
    }

    /// Lines each turn of a thread added and removed, by turn.
    /// # Errors
    /// Returns database errors.
    pub fn turn_edits(&self, thread: i64) -> Result<BTreeMap<String, Edits>> {
        let db = self.db()?;
        let mut stmt = db.prepare(
            "SELECT substr(a.source,7,32),sum(b.added),sum(b.removed)
             FROM activity a JOIN tool_bodies b ON b.activity=a.id
             WHERE a.thread=? AND a.source GLOB 'local:*' AND b.added IS NOT NULL
             AND a.status='completed' GROUP BY 1",
        )?;
        let rows = stmt.query_map([thread], |r| {
            Ok((
                r.get(0)?,
                Edits {
                    added: r.get(1)?,
                    removed: r.get(2)?,
                },
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// When the messages of a thread were written, in Unix seconds. Imported
    /// and copied messages are missing.
    /// # Errors
    /// Returns database errors.
    pub fn message_times(&self, thread: i64) -> Result<BTreeMap<i64, i64>> {
        let db = self.db()?;
        let mut stmt = db.prepare(
            "SELECT m.id,t.at FROM current_messages m JOIN message_times t ON t.message=m.id
             WHERE m.thread=? ORDER BY m.id DESC LIMIT 4096",
        )?;
        let rows = stmt.query_map([thread], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ToolState;
    use serde_json::json;

    #[test]
    fn captures_survive_storage_without_turning_tool_text_into_a_path() {
        let body = Body {
            output: "result".into(),
            captures: vec!["capture-a.png".into(), "capture-b.png".into()],
            ..Body::default()
        };
        let saved = Body {
            output: body.stored_output().into_owned(),
            ..Body::default()
        };
        assert_eq!(saved.restore(), body);
        let text = Tool::new("Shell", ToolState::Completed).carry("", &body.stored_output());
        assert_eq!(text.body.restore().captures, Vec::<String>::new());
    }

    #[test]
    fn arguments_and_changes_read_like_a_person_would_write_them() {
        assert_eq!(asked(&json!({"command":"ls","timeout":1})), "ls");
        assert_eq!(asked(&json!({})), "");
        assert_eq!(
            asked(&json!({"todos":[{"content":"Read","status":"completed"},
                {"content":"Write","status":"in_progress"},{"content":"Test","status":"pending"}]})),
            "✓ Read\n◉ Write\n○ Test"
        );
        assert_eq!(
            answered(&json!([{"type":"text","text":"a"},{"text":"b"}])),
            "a\nb"
        );
        assert_eq!(
            counted("--- a\n+++ b\n@@ -1 +1,2 @@\n-x\n+y\n+z\n same"),
            (2, 1)
        );
        let long = shorten(&"é".repeat(9_000), 4_096);
        assert!(long.len() <= 4_096 && long.contains("(part left out)"));
        assert_eq!(shorten("a\u{1b}[31mb", 100), "a[31mb");
    }

    fn edited() -> Log {
        let mut log = Log::new();
        log.record(
            &Tool::new("Shell", ToolState::Running)
                .carry("cargo test", "")
                .identify("a"),
        );
        log.record(
            &Tool::new("Tool", ToolState::Completed)
                .carry("", "ok")
                .identify("a"),
        );
        log.record(&Tool::new("Edit", ToolState::Completed).changed("-a\n+b\n+c"));
        log
    }

    #[test]
    fn bodies_are_kept_for_the_screen_and_left_out_of_plain_activity() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::at(dir.path())?;
        let thread = store.thread(1, "Codex", None)?;
        let turn = "0123456789abcdef0123456789abcdef";
        let log = edited();
        store.write(|db| {
            db.execute(
                "INSERT INTO messages(thread,role,body) VALUES(?,'user','go')",
                [thread],
            )?;
            db.execute(
                "INSERT INTO reply_turns(turn,thread,prompt) VALUES(?,?,?)",
                params![turn, thread, db.last_insert_rowid()],
            )?;
            db.execute(
                "INSERT INTO messages(thread,role,body) VALUES(?,'assistant','done')",
                [thread],
            )?;
            log.save(db, thread, turn, db.last_insert_rowid())
        })?;
        let calls = store.reply_calls(thread, turn)?;
        let bodies: Vec<_> = calls.iter().map(|t| t.body.clone()).collect();
        assert_eq!(
            bodies,
            [
                Body {
                    input: "cargo test".into(),
                    output: "ok".into(),
                    lines: None,
                    ..Body::default()
                },
                Body {
                    input: String::new(),
                    output: "-a\n+b\n+c".into(),
                    lines: Some((2, 1)),
                    ..Body::default()
                },
            ]
        );
        let plain = store.reply_tools(thread, turn)?;
        assert!(plain.iter().all(|t| t.body == Body::default()));
        assert_eq!(
            store.turn_edits(thread)?.get(turn),
            Some(&Edits {
                added: 2,
                removed: 1
            })
        );
        assert_eq!(store.message_times(thread)?.len(), 2);
        store.delete_thread(thread)?;
        let left: i64 = store
            .db()?
            .query_row("SELECT count(*) FROM tool_bodies", [], |r| r.get(0))?;
        assert_eq!(left, 0);
        Ok(())
    }
}
