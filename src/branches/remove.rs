//! Retire a message as a private, unselectable branch. Keep its ID reserved
//! for imports, file recovery and citations. No schema change for live workers.
use super::{current_rewind, paths, point};
use crate::{Citation, DraftFile, Result, Store, check};
use rusqlite::{Connection, OptionalExtension, params};

/// Identifies the history after a removal, including edits and branch changes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ConversationStamp {
    thread: i64,
    revision: i64,
    latest: Option<i64>,
}

fn stamp(db: &Connection, thread: i64) -> Result<ConversationStamp> {
    Ok(db.query_row(
        "SELECT coalesce((SELECT version FROM context_versions WHERE thread=?1),0),
         (SELECT max(id) FROM messages WHERE thread=?1)",
        [thread],
        |r| {
            Ok(ConversationStamp {
                thread,
                revision: r.get(0)?,
                latest: r.get(1)?,
            })
        },
    )?)
}

/// A window can undo its own deletion while the conversation is unchanged.
/// The original messages, attachments and citations remain in the store.
#[derive(Debug, Clone)]
pub struct Deletion {
    after: ConversationStamp,
    id: i64,
    other: Option<i64>,
    original: Option<i64>,
    title: Option<String>,
}

impl Deletion {
    #[must_use]
    pub fn matches(&self, current: ConversationStamp) -> bool {
        self.after == current
    }

    fn restore_family(&self, db: &Connection) -> Result<()> {
        if let Some(next) = self.other {
            point(db, next, None, false)?;
            paths::park(db, self.after.thread, next)?;
            if self.original == Some(self.id) {
                db.execute(
                    "UPDATE prompt_versions SET original=? WHERE original=?",
                    params![self.id, next],
                )?;
            }
        } else {
            paths::invalidate(db, self.after.thread)?;
        }
        db.execute("DELETE FROM parked_messages WHERE branch=?", [self.id])?;
        if let Some(original) = self.original {
            db.execute(
                "UPDATE prompt_versions SET original=? WHERE prompt=?",
                params![original, self.id],
            )?;
        } else {
            db.execute("DELETE FROM prompt_versions WHERE prompt=?", [self.id])?;
        }
        Ok(())
    }
}

impl Store {
    /// Read the current revision and last inserted message for undo controls.
    /// # Errors
    /// Returns storage errors.
    pub fn conversation_stamp(&self, thread: i64) -> Result<ConversationStamp> {
        stamp(&self.db()?, thread)
    }

    /// Delete one message. A version owns its continuation, so removing one
    /// requires the separate version action and restores a surviving sibling.
    /// # Errors
    /// Refuses remote, running, stale or mismatched messages.
    pub fn delete_message(
        &self,
        thread: i64,
        id: i64,
        version: i64,
        through: Option<i64>,
    ) -> Result<Deletion> {
        self.write(|db| {
            let old = point(db, id, Some(version), false)?;
            check(old.thread == thread, "Reopen this conversation")?;
            let sibling = sibling(db, id)?;
            check(
                through.is_some() == sibling.is_some(),
                "Conversation versions changed. Review this message.",
            )?;
            if let Some(last) = through {
                let end: i64 = db.query_row(
                    "SELECT max(id) FROM current_messages WHERE thread=?",
                    [thread],
                    |r| r.get(0),
                )?;
                check(
                    last == end,
                    "The conversation changed. Review this version.",
                )?;
            }
            let original = db
                .query_row(
                    "SELECT original FROM prompt_versions WHERE prompt=?",
                    [id],
                    |r| r.get(0),
                )
                .optional()?;
            let title = retire(db, (thread, id), sibling, through.is_some(), &old.body)?;
            Ok(Deletion {
                after: stamp(db, thread)?,
                id,
                other: sibling,
                original,
                title,
            })
        })
    }

    /// Restore a deleted message or the exact continuation it owned.
    /// # Errors
    /// Refuses a remote, running, modified or already restored conversation.
    pub fn undo_delete(&self, deletion: &Deletion) -> Result<()> {
        self.write(|db| {
            let thread = deletion.after.thread;
            crate::away::stays_there(db, thread)?;
            check(
                !Self::inspect_in(db, thread)?.running() && deletion.matches(stamp(db, thread)?),
                "Conversation changed. Cannot undo this deletion.",
            )?;
            let parked: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM parked_messages p JOIN messages m ON m.id=p.message
                 WHERE m.thread=?1 AND p.message=?2 AND p.branch=?2)",
                params![thread, deletion.id],
                |r| r.get(0),
            )?;
            check(parked, "Message no longer available")?;
            deletion.restore_family(db)?;
            if let Some(title) = &deletion.title {
                db.execute(
                    "UPDATE threads SET title=? WHERE id=? AND title='New thread'",
                    params![title, thread],
                )?;
            }
            paths::status(db, thread)?;
            Ok(())
        })
    }

    /// Withdraw the latest send and its reply. Stop only the exact turn the
    /// person saw, then wait outside the transaction for its final write.
    /// # Errors
    /// Refuses a changed turn or a provider that has not stopped yet.
    pub fn undo_send(
        &self,
        thread: i64,
        turn: &str,
    ) -> Result<(String, Vec<DraftFile>, Vec<Citation>)> {
        let (target, running) = self.write(|db| {
            let target = current_rewind(db, thread)?;
            check(target.turn == turn, "The last send changed")?;
            crate::away::stays_there(db, thread)?;
            let active = Self::inspect_in(db, thread)?;
            if active.running() {
                check(
                    active.turn.as_deref() == Some(turn),
                    "The running turn changed",
                )?;
                db.execute(
                    "UPDATE live_turns SET stopping=1,openair_stop=0 WHERE thread=? AND turn=?",
                    params![thread, turn],
                )?;
                crate::goal::stop(db, thread)?;
            }
            Ok((target, active.running()))
        })?;
        if running {
            for _ in 0..200 {
                if !self.inspect(thread)?.running() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
        self.write(|db| {
            check(
                current_rewind(db, thread)? == target,
                "The conversation changed. Review the last send.",
            )?;
            let id = target.prompt;
            let old = point(db, id, None, false)?;
            let files = DraftFile::retry(db, id)?;
            let cited: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM message_citations WHERE message=?)",
                [id],
                |r| r.get(0),
            )?;
            let quotes = if cited {
                Citation::read(db, id, &old.body)?
            } else {
                Vec::new()
            };
            retire(db, (thread, id), sibling(db, id)?, true, &old.body)?;
            Ok((old.body, files, quotes))
        })
    }
}

fn sibling(db: &Connection, id: i64) -> Result<Option<i64>> {
    Ok(db.query_row("SELECT coalesce(max(b.prompt) FILTER(WHERE b.prompt<?1),min(b.prompt) FILTER(WHERE b.prompt>?1))
        FROM prompt_versions a JOIN prompt_versions b USING(original)
        JOIN parked_messages p ON p.message=b.prompt AND p.branch=b.prompt WHERE a.prompt=?1",
        [id],|r|r.get(0))?)
}

fn retire(
    db: &Connection,
    (thread, id): (i64, i64),
    other: Option<i64>,
    tail: bool,
    body: &str,
) -> Result<Option<String>> {
    // Split the retired version into its own family. No visible arrow can
    // ever restore it, even if it used to be the family's original prompt.
    if let Some(next) = other {
        db.execute(
            "UPDATE prompt_versions SET original=? WHERE original=? AND prompt!=?",
            params![next, id, id],
        )?;
        db.execute(
            "UPDATE prompt_versions SET original=prompt WHERE prompt=?",
            [id],
        )?;
    }
    db.execute(
        "INSERT OR IGNORE INTO prompt_versions(prompt,original) VALUES(?1,?1)",
        [id],
    )?;
    if tail {
        paths::park(db, thread, id)?;
    } else {
        db.execute(
            "INSERT INTO parked_messages(message,branch) VALUES(?1,?1)",
            [id],
        )?;
        paths::invalidate(db, thread)?;
    }
    if let Some(next) = other {
        db.execute("DELETE FROM parked_messages WHERE branch=?", [next])?;
    }
    paths::status(db, thread)?;
    let title: String = body
        .trim()
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(72)
        .collect();
    let renamed = db.execute(
        "UPDATE threads SET title='New thread' WHERE id=?1 AND title=?2
        AND NOT EXISTS(SELECT 1 FROM current_messages WHERE thread=?1 AND role='user')",
        params![thread, title],
    )?;
    Ok((renamed == 1).then_some(title))
}
