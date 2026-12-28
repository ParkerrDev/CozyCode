//! A saved edit owns its file changes. Retained files keep their IDs and bytes.
use crate::{DraftFile, Result, Store, check};
use rusqlite::{Connection, params};

impl Store {
    /// Save the prompt and its selected local attachments without dispatching it.
    /// # Errors
    /// Rejects stale edits, unavailable files and changes to a running thread.
    pub fn revise_prompt(
        &self,
        id: i64,
        version: i64,
        text: &str,
        files: &[DraftFile],
    ) -> Result<()> {
        self.write(|db| super::revise(db, id, Some(version), super::Edit::Prompt(text, files)))
    }
}

pub(super) fn clear_redo(db: &Connection, id: i64) -> Result<()> {
    if db.table_exists(Some("main"), "file_edits")? {
        // An undone addition has no owner once we abandon its redo stack.
        db.execute(
            "DELETE FROM attachments WHERE message=?1 AND id IN
            (SELECT f.attachment FROM file_edits f JOIN redo_edits r ON r.id=f.redo
             WHERE r.message=?1 AND f.added=1)",
            [id],
        )?;
    }
    db.execute("DELETE FROM redo_edits WHERE message=?", [id])?;
    Ok(())
}

pub(super) fn change(db: &Connection, id: i64, revision: i64, files: &[DraftFile]) -> Result<bool> {
    check(
        db.table_exists(Some("main"), "file_edits")?,
        "Finish older turns and restart CozyCode before saving file changes. You can still send the edit.",
    )?;
    crate::files::validate_batch(files)?;
    let old = DraftFile::retry(db, id)?;
    if old == files {
        return Ok(false);
    }
    let mut changed = false;
    for file in old.iter().filter(|f| !files.contains(f)) {
        db.execute(
            "INSERT INTO file_edits(attachment,revision,added)
            SELECT id,?1,0 FROM current_attachments WHERE message=?2 AND source=?3",
            params![revision, id, file.token()],
        )?;
        changed = true;
    }
    for file in files.iter().filter(|f| !old.contains(f)) {
        file.commit(db, id)?;
        db.execute(
            "INSERT INTO file_edits(attachment,revision,added)
            VALUES(last_insert_rowid(),?,1)",
            [revision],
        )?;
        changed = true;
    }
    Ok(changed)
}

// Text changes already run the message and context version triggers.
pub(super) fn invalidate(db: &Connection, thread: i64, id: i64) -> Result<()> {
    db.execute(
        "INSERT INTO message_versions(message,version) VALUES(?,1)
        ON CONFLICT(message) DO UPDATE SET version=version+1",
        [id],
    )?;
    db.execute(
        "INSERT INTO context_versions(thread,version)
        SELECT h.child,1 FROM threads t JOIN handoffs h ON h.child=t.id
        WHERE t.parent=?1 AND ?2<=h.last_message
        ON CONFLICT(thread) DO UPDATE SET version=version+1",
        params![thread, id],
    )?;
    super::paths::invalidate(db, thread)
}
