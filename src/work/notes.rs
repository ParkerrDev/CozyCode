//! What an agent says on the way to its answer, each message at its place
//! between the calls. It is stored as a line of the turn beside them.
use super::{Body, Log, NOTE, keep};
use crate::{Output, Result};
use rusqlite::{Connection, params};

/// Messages kept of one turn, the newest.
const MOST: usize = 1024;

#[derive(Default)]
pub(super) struct Notes {
    all: Vec<Note>,
    /// The message that is being written.
    open: String,
}

struct Note {
    /// The calls that came before it.
    after: u32,
    text: String,
    checked: bool,
}

impl Notes {
    /// The message is over, because a call or another message follows.
    pub(super) fn close(&mut self, after: u32) {
        let text = std::mem::take(&mut self.open);
        if text.trim().is_empty() {
            return;
        }
        if self.all.len() >= MOST {
            self.all.remove(0);
        }
        self.all.push(Note {
            after,
            text: text.trim().to_owned(),
            checked: false,
        });
    }

    /// Whether the answer says all of this again from its beginning, as it
    /// does for an agent that only prints.
    fn repeated(&self, answer: &str) -> bool {
        let mut rest = answer;
        for note in self.all.iter().take(MOST) {
            let Some(next) = rest.trim_start().strip_prefix(&note.text) else {
                return false;
            };
            rest = next;
        }
        true
    }
}

impl Log {
    /// Keep the words of an event. Each message that is over goes through
    /// `check`, which may take words out.
    pub fn follow(&mut self, event: Output<'_>, check: impl FnMut(&str) -> Option<String>) {
        match event {
            Output::Text(words) | Output::Preview(words) => self.hear(words),
            Output::NextMessage => self.next_message(),
            _ => (),
        }
        self.check(check);
    }

    /// Words the agent writes now.
    fn hear(&mut self, words: &str) {
        let room = crate::MAX_REPLY_BYTES.saturating_sub(self.notes.open.len());
        let end = words.floor_char_boundary(room.min(words.len()));
        self.notes
            .open
            .push_str(words.get(..end).unwrap_or_default());
    }

    /// What it writes next is another message.
    pub(super) fn next_message(&mut self) {
        self.notes.close(self.total);
    }

    /// The turn is over. Its answer is a message of its own, so only what came
    /// before it stays here. Without an answer everything stays.
    pub fn end(&mut self, answer: &Result<String>, check: impl FnMut(&str) -> Option<String>) {
        match answer {
            Ok(answer) => self.answered(answer),
            Err(_) => self.next_message(),
        }
        self.check(check);
    }

    fn answered(&mut self, answer: &str) {
        if self.notes.open.trim().is_empty() {
            let last = self.notes.all.last();
            if last.is_some_and(|note| note.text == answer.trim()) {
                self.notes.all.pop();
            }
        }
        self.notes.open.clear();
        if self.notes.repeated(answer) {
            self.notes.all.clear();
        }
    }

    fn check(&mut self, mut check: impl FnMut(&str) -> Option<String>) {
        for note in self.notes.all.iter_mut().rev().take(MOST) {
            if std::mem::replace(&mut note.checked, true) {
                break;
            }
            if let Some(clean) = check(&note.text) {
                note.text = clean;
            }
        }
    }

    /// Store the messages that came before call `before`, or all that are left.
    pub(super) fn save_notes(
        &self,
        db: &Connection,
        (thread, turn): (i64, &str),
        next: &mut usize,
        before: Option<u32>,
    ) -> Result<()> {
        for (index, note) in self.notes.all.iter().enumerate().skip(*next).take(MOST) {
            if before.is_some_and(|number| note.after >= number) {
                break;
            }
            db.prepare_cached(
                "INSERT INTO activity(thread,source,kind,status,title,updated)
                 VALUES(?,?,'tool_call','completed',?,strftime('%Y-%m-%dT%H:%M:%fZ','now'))",
            )?
            .execute(params![thread, format!("local:{turn}:n{index}"), NOTE])?;
            let id = db.last_insert_rowid();
            let label = super::Tool::note(&note.text);
            db.prepare_cached(
                "INSERT INTO tool_details(activity,detail,elapsed_ms,number) VALUES(?,?,NULL,0)",
            )?
            .execute(params![id, label.detail])?;
            let body: &Body = &label.body;
            keep(db, id, body)?;
            *next = index.saturating_add(1);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{NOTE, Result, Store, Tool, ToolState, work::Log};
    use rusqlite::params;

    const TURN: &str = "0123456789abcdef0123456789abcdef";

    /// Two messages with a call after each, then the last words.
    fn spoken() -> Log {
        let mut log = Log::new();
        log.hear("I look ");
        log.hear("first.");
        log.record(&Tool::new("Read", ToolState::Completed));
        log.record(&Tool::new("Grep", ToolState::Completed));
        log.hear("Now I write it.\n\nIn two parts.");
        log.next_message();
        log.record(&Tool::new("Edit", ToolState::Completed));
        log.next_message();
        log.hear("Done.");
        log
    }

    fn saved(log: &Log) -> Result<(Vec<String>, bool)> {
        let dir = tempfile::tempdir()?;
        let store = Store::at(dir.path())?;
        let thread = store.thread(1, "Codex", None)?;
        store.write(|db| {
            db.execute(
                "INSERT INTO messages(thread,role,body) VALUES(?,'user','go')",
                [thread],
            )?;
            db.execute(
                "INSERT INTO reply_turns(turn,thread,prompt) VALUES(?,?,?)",
                params![TURN, thread, db.last_insert_rowid()],
            )?;
            log.save_progress(db, thread, TURN)?;
            db.execute(
                "INSERT INTO messages(thread,role,body) VALUES(?,'assistant','Done.')",
                [thread],
            )?;
            log.save(db, thread, TURN, db.last_insert_rowid())
        })?;
        let (page, _) = store.desktop_page(thread, None)?;
        let notes = page.last().and_then(|m| m.work.as_ref());
        let lines = store.reply_calls(thread, TURN)?.into_iter();
        let lines = lines.map(|line| match line.name.as_str() {
            NOTE => line.body.output,
            _ => line.name,
        });
        Ok((lines.collect(), notes.is_some_and(|w| w.notes)))
    }

    const WAY: [&str; 5] = [
        "I look first.",
        "Read",
        "Grep",
        "Now I write it.\n\nIn two parts.",
        "Edit",
    ];

    #[test]
    fn messages_stay_between_the_calls_and_the_answer_is_not_repeated() -> Result<()> {
        let mut log = spoken();
        log.end(&Ok("Done.".into()), |_| None);
        assert_eq!(saved(&log)?, (WAY.map(String::from).to_vec(), true));
        // The same when the provider closed the answer before the turn.
        let mut log = spoken();
        log.next_message();
        log.end(&Ok("Done.".into()), |_| None);
        assert_eq!(saved(&log)?.0, WAY);
        Ok(())
    }

    #[test]
    fn a_stopped_turn_keeps_its_last_words() -> Result<()> {
        let mut log = spoken();
        log.end(&Err(crate::Error::Stopped), |_| None);
        let (lines, _) = saved(&log)?;
        assert_eq!(lines.last().map(String::as_str), Some("Done."));
        assert_eq!(lines.len(), 6);
        Ok(())
    }

    #[test]
    fn an_answer_that_holds_everything_leaves_nothing_on_the_way() -> Result<()> {
        let mut log = Log::new();
        log.hear("One.");
        log.next_message();
        log.hear("Two.");
        log.end(&Ok("One.\nTwo.".into()), |_| None);
        assert_eq!(saved(&log)?, (Vec::new(), false));
        Ok(())
    }

    #[test]
    fn words_that_must_not_be_kept_are_taken_out_once() -> Result<()> {
        let mut log = spoken();
        let mut seen = 0;
        for _ in 0..2 {
            log.check(|words| {
                seen += 1;
                words.contains("first").then(|| "(left out)".into())
            });
        }
        assert_eq!(seen, 2);
        log.end(&Ok("Done.".into()), |_| None);
        assert_eq!(
            saved(&log)?.0.first().map(String::as_str),
            Some("(left out)")
        );
        Ok(())
    }
}
