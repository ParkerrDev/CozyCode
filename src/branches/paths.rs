//! A prompt owns the rest of its selected conversation until another
//! version takes its place. Nested choices keep their own parked tails.
use crate::{Citation, DraftFile, Result, Store, check};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct EditedPrompt {
    prompt: i64,
    version: i64,
}

#[derive(Clone, Debug)]
pub struct PromptVersions {
    pub previous: Option<i64>,
    pub next: Option<i64>,
    pub position: u32,
    pub total: u32,
    pub through: i64,
}

impl Store {
    /// Resolve a saved prompt and its own files before starting a replacement.
    /// # Errors
    /// Rejects stale edits, commands, remote threads or a running provider.
    pub fn prepare_edit(
        &self,
        thread: i64,
        id: i64,
        version: i64,
        text: &str,
    ) -> Result<(EditedPrompt, String, Vec<DraftFile>, Vec<Citation>)> {
        let mut db = self.db()?;
        if !db.table_exists(None, "parked_messages")? {
            // A window can outlive the pre-update turns that delayed migration.
            db = Self::at(self.directory())?.db()?;
            check(
                db.table_exists(None, "parked_messages")?,
                "Finish the running turns and restart CozyCode to enable editing older messages.",
            )?;
        }
        let tx = db.transaction()?;
        let source = super::point(&tx, id, Some(version), false)?;
        check(
            source.thread == thread,
            "Reopen the message in its own thread",
        )?;
        let (cutoff, words, _) = super::retry(&tx, id, &source, Some(text))?;
        let prompt = cutoff.checked_add(1).ok_or(crate::Error::Incompatible)?;
        let words = words.ok_or(crate::Error::Incompatible)?;
        let version = super::point(&tx, prompt, None, false)?.version;
        let files = DraftFile::retry(&tx, prompt)?;
        let cited = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM message_citations WHERE message=?)",
            [prompt],
            |r| r.get::<_, bool>(0),
        )?;
        let quotes = if cited {
            Citation::read(&tx, prompt, &words)?
        } else {
            Vec::new()
        };
        Ok((EditedPrompt { prompt, version }, words, files, quotes))
    }

    /// Sibling arrows for each visible prompt in this conversation.
    /// # Errors
    /// Reports database errors.
    pub fn prompt_versions(&self, thread: i64) -> Result<BTreeMap<i64, PromptVersions>> {
        let db = self.db()?;
        let mut stmt = db.prepare(
            "SELECT prompt,prev,next,at,total,(SELECT max(id) FROM current_messages WHERE thread=?1) FROM (
               SELECT prompt,lag(prompt) OVER siblings prev,lead(prompt) OVER siblings next,
                 row_number() OVER siblings AS at,count(*) OVER (PARTITION BY original) total
               FROM prompt_versions JOIN messages m ON m.id=prompt WHERE m.thread=?1
               WINDOW siblings AS (PARTITION BY original ORDER BY prompt)
             ) WHERE total>1 AND prompt NOT IN (SELECT message FROM parked_messages)",
        )?;
        let rows = stmt.query_map([thread], |r| {
            Ok((
                r.get(0)?,
                PromptVersions {
                    previous: r.get(1)?,
                    next: r.get(2)?,
                    position: r.get(3)?,
                    total: r.get(4)?,
                    through: r.get(5)?,
                },
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Restore an alternative continuation without sending anything.
    /// # Errors
    /// Rejects stale, unrelated or busy conversation paths.
    pub fn select_prompt_version(&self, thread: i64, current: i64, next: i64) -> Result<()> {
        self.write(|db| {
            let source = super::point(db, current, None, false)?;
            let sibling: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM prompt_versions a JOIN prompt_versions b USING(original)
                 JOIN messages m ON m.id=b.prompt JOIN parked_messages p ON p.message=m.id
                 WHERE a.prompt=? AND b.prompt=? AND p.branch=b.prompt AND m.thread=?)",
                params![current, next, thread], |r| r.get(0))?;
            check(source.thread == thread && sibling, "This version is no longer available")?;
            park(db, thread, current)?;
            db.execute("DELETE FROM parked_messages WHERE branch=?", [next])?;
            status(db, thread)?;
            Ok(())
        })
    }
}

impl EditedPrompt {
    /// The original prompt and revision for restoring a rejected edit.
    #[must_use]
    pub fn source(self) -> (i64, i64) {
        (self.prompt, self.version)
    }

    pub(crate) fn park(self, db: &Connection, thread: i64) -> Result<()> {
        let source = super::point(db, self.prompt, Some(self.version), false)?;
        check(
            source.thread == thread && source.role == "user",
            "Reopen the prompt",
        )?;
        db.execute(
            "INSERT OR IGNORE INTO prompt_versions(prompt,original) VALUES(?1,?1)",
            [self.prompt],
        )?;
        park(db, thread, self.prompt)
    }

    pub(crate) fn link(self, db: &Connection, new: i64) -> Result<()> {
        db.execute(
            "INSERT INTO prompt_versions(prompt,original)
            SELECT ?,original FROM prompt_versions WHERE prompt=?",
            params![new, self.prompt],
        )?;
        Ok(())
    }
}

pub(super) fn status(db: &Connection, thread: i64) -> Result<()> {
    db.execute("UPDATE threads SET status=CASE
                WHEN (SELECT role FROM current_messages WHERE thread=?1 ORDER BY id DESC LIMIT 1)='error'
                THEN CASE WHEN (SELECT body FROM current_messages WHERE thread=?1 ORDER BY id DESC LIMIT 1)
                  ='Stopped' THEN 'stopped' ELSE 'failed' END ELSE 'idle' END WHERE id=?1",
                [thread])?;
    Ok(())
}

pub(super) fn park(db: &Connection, thread: i64, prompt: i64) -> Result<()> {
    db.execute(
        "INSERT INTO parked_messages(message,branch)
        SELECT id,?2 FROM current_messages WHERE thread=?1 AND id>=?2",
        params![thread, prompt],
    )?;
    invalidate(db, thread)
}

pub(super) fn invalidate(db: &Connection, thread: i64) -> Result<()> {
    db.execute("DELETE FROM bs_sessions WHERE thread=?", [thread])?;
    db.execute(
        "INSERT INTO context_versions(thread,version) VALUES(?,1)
        ON CONFLICT(thread) DO UPDATE SET version=version+1",
        [thread],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::Store;
    use anyhow::{Context, Result, ensure};
    use std::sync::atomic::AtomicBool;

    pub(super) static RUN: AtomicBool = AtomicBool::new(false);

    pub(super) fn workspace(dir: &tempfile::TempDir) -> Result<Store> {
        std::fs::write(
            dir.path().join("providers.json"),
            r#"[{"name":"Echo","command":"cat","args":[]}]"#,
        )?;
        let store = Store::at(dir.path())?;
        ensure!(store.thread(1, "Echo", None)? == 1);
        Ok(store)
    }

    pub(super) fn resend(store: &Store, id: i64, text: &str) -> Result<i64> {
        let target = store.delivery_target(1, "Echo")?;
        let (source, prompt, files, quotes) = store.prepare_edit(1, id, 0, text)?;
        store.run_at(
            (1, Some(&target), Some(source)),
            (&prompt, &files, &quotes),
            &RUN,
            (|_| {}, |_| {}),
        )?;
        Ok(*store.turn_anchors(1)?.last().context("new prompt")?)
    }

    #[test]
    fn nested_versions_keep_only_the_selected_context_and_survive_restart() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = workspace(&dir)?;
        store.run(1, "common", &RUN, |_| {})?;
        store.run(1, "old path", &RUN, |_| {})?;
        store.run(1, "later", &RUN, |_| {})?;
        let later = resend(&store, 5, "nested")?;
        let rebuilt = resend(&store, 3, "replacement")?;
        let reply = store.messages(1)?.pop().context("response")?.body;
        ensure!(reply.contains("common") && reply.contains("replacement"));
        ensure!(
            !reply.contains("old path") && !reply.contains("later") && !reply.contains("nested")
        );
        ensure!(store.snapshot()?.threads.len() == 1 && store.branches(1, 0)?.len() == 1);
        store.run(1, "continue", &RUN, |_| {})?;
        let selected = store.turn_anchors(1)?;
        let store = Store::at(dir.path())?;
        ensure!(store.select_prompt_version(1, rebuilt, later).is_err());
        store.select_prompt_version(1, rebuilt, 3)?;
        ensure!(store.turn_anchors(1)? == [1, 3, later]);
        store.select_prompt_version(1, later, 5)?;
        ensure!(store.turn_anchors(1)? == [1, 3, 5]);
        store.select_prompt_version(1, 3, rebuilt)?;
        ensure!(store.turn_anchors(1)? == selected);
        store.select_prompt_version(1, rebuilt, 3)?;
        ensure!(store.turn_anchors(1)? == [1, 3, 5]);
        let newest = resend(&store, 3, "third")?;
        let versions = store.prompt_versions(1)?;
        let picker = versions.get(&newest).context("picker")?;
        ensure!(picker.total == 3 && picker.position == 3 && picker.previous == Some(rebuilt));
        store.delete_thread(1)?;
        ensure!(store.prompt_versions(1)?.is_empty());
        Ok(())
    }

    #[test]
    fn an_upgrade_keeps_the_old_writer_until_the_turn_finishes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = workspace(&dir)?;
        store.run(1, "test", &RUN, |_| {})?;
        let lock = store.lock(1)?;
        let db = store.writer()?;
        db.execute_batch(
            "DROP VIEW current_messages;
            DROP TABLE parked_messages; DROP TABLE prompt_versions;
            UPDATE threads SET status='running' WHERE id=1;
            INSERT INTO live_turns(thread) VALUES(1);",
        )?;
        let app = Store::at(dir.path())?;
        ensure!(!db.table_exists(None, "parked_messages")?);
        ensure!(app.messages(1)?.len() == 2 && app.prompt_versions(1)?.is_empty());
        app.stop_thread(1)?;
        ensure!(app.inspect(1)?.stopping);
        db.execute("UPDATE threads SET status='idle' WHERE id=1", [])?;
        drop(lock);
        ensure!(app.messages(1)?.len() == 2);
        let next = resend(&app, 1, "changed")?;
        ensure!(
            db.query_row("SELECT count(*) FROM main.parked_messages", [], |r| r
                .get::<_, i64>(0))?
                == 2
        );
        ensure!(app.turn_anchors(1)? == [next]);
        Ok(())
    }

    #[test]
    fn rejected_edits_leave_the_original_path_and_files_intact() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = workspace(&dir)?;
        store.rename_thread(1, "Custom")?;
        let file = store.stage_bytes("input.txt", b"version one")?;
        store.run_with_files(1, ("first", &[file]), &RUN, (|_| {}, |_| {}))?;
        store.rename_thread(1, "Custom")?;
        let target = store.delivery_target(1, "Echo")?;
        let (source, prompt, mut files, quotes) = store.prepare_edit(1, 1, 0, "second")?;
        ensure!(files.len() == 1);
        let missing = store.stage_bytes("bad.txt", b"removed")?;
        store.discard_file(&missing)?;
        files.push(missing);
        ensure!(
            store
                .run_at(
                    (1, Some(&target), Some(source)),
                    (&prompt, &files, &quotes),
                    &RUN,
                    (|_| {}, |_| {})
                )
                .is_err()
        );
        ensure!(store.turn_anchors(1)? == [1] && store.prompt_versions(1)?.is_empty());
        let new = resend(&store, 1, "second")?;
        ensure!(store.thread_by_id(1)?.title == "Custom");
        ensure!(
            store
                .desktop_page(1, None)?
                .0
                .first()
                .context("new")?
                .attachments
                .len()
                == 1
        );
        ensure!(store.prepare_edit(1, 1, 0, "stale").is_err());
        store.select_prompt_version(1, new, 1)?;
        ensure!(
            store
                .desktop_page(1, None)?
                .0
                .first()
                .context("original")?
                .attachments
                .len()
                == 1
        );
        ensure!(target.verify(&store.delivery_target(1, "Echo")?).is_err());
        Ok(())
    }
}

#[cfg(test)]
mod removal_tests {
    use super::tests::{RUN, resend, workspace};
    use crate::Store;
    use anyhow::{Context, Result, ensure};

    #[test]
    fn removed_messages_and_withdrawn_files_stay_out_of_the_next_request() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let s = workspace(&dir)?;
        s.run(1, "keep", &RUN, |_| {})?;
        let file = s.stage_bytes("sample.txt", b"sample")?;
        s.run_with_files(1, ("wrong thread", &[file]), &RUN, (|_| {}, |_| {}))?;
        let (point, _) = s.rewind_preview(1)?.context("turn")?;
        let (draft, files, _) = s.undo_send(1, &point.turn)?;
        ensure!(draft == "wrong thread" && files.len() == 1);
        ensure!(s.undo_send(1, &point.turn).is_err());
        ensure!(s.delete_message(1, 2, 1, None).is_err());
        s.delete_message(1, 2, 0, None)?;
        let s = Store::at(dir.path())?;
        ensure!(s.messages(1)?.len() == 1 && s.prompt_versions(1)?.is_empty());
        s.run(1, "later", &RUN, |_| {})?;
        let reply = s.messages(1)?.pop().context("reply")?.body;
        ensure!(reply.contains("keep") && !reply.contains("wrong thread"));
        Ok(())
    }

    #[test]
    fn undo_delete_recovers_the_same_message_once_and_rejects_later_sends() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let s = workspace(&dir)?;
        s.run(1, "first", &RUN, |_| {})?;
        let title = s.thread_by_id(1)?.title;
        let deletion = s.delete_message(1, 1, 0, None)?;
        ensure!(s.thread_by_id(1)?.title == "New thread");
        s.undo_delete(&deletion)?;
        ensure!(s.thread_by_id(1)?.title == title);
        ensure!(s.turn_anchors(1)? == [1]);
        ensure!(s.undo_delete(&deletion).is_err());
        let lost = s.delete_message(1, 2, 0, None)?;
        s.run(1, "later", &RUN, |_| {})?;
        ensure!(s.undo_delete(&lost).is_err());
        ensure!(s.messages(1)?.iter().all(|m| m.id != 2));
        Ok(())
    }

    #[test]
    fn undo_delete_restores_an_entire_version_and_its_arrows() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let s = workspace(&dir)?;
        s.run(1, "first", &RUN, |_| {})?;
        let second = resend(&s, 1, "second")?;
        let third = resend(&s, second, "third")?;
        s.select_prompt_version(1, third, 1)?;
        s.run(1, "follow up", &RUN, |_| {})?;
        let original = s.messages(1)?;
        let end = original.last().context("last")?.id;
        let deletion = s.delete_message(1, 1, 0, Some(end))?;
        ensure!(s.turn_anchors(1)? == [second]);
        s.undo_delete(&deletion)?;
        ensure!(
            s.messages(1)?
                .iter()
                .map(|m| m.id)
                .eq(original.iter().map(|m| m.id))
        );
        let versions = s.prompt_versions(1)?;
        ensure!(
            versions
                .get(&1)
                .is_some_and(|v| v.total == 3 && v.next == Some(second))
        );
        s.select_prompt_version(1, 1, third)?;
        let end = s.messages(1)?.last().context("last")?.id;
        let deletion = s.delete_message(1, third, 0, Some(end))?;
        s.undo_delete(&deletion)?;
        ensure!(s.turn_anchors(1)? == [third]);
        ensure!(
            s.prompt_versions(1)?
                .get(&third)
                .is_some_and(|v| v.previous == Some(second))
        );
        Ok(())
    }

    #[test]
    fn deleting_original_version_preserves_other_siblings() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let s = workspace(&dir)?;
        s.run(1, "first", &RUN, |_| {})?;
        let second = resend(&s, 1, "second")?;
        let third = resend(&s, second, "third")?;
        s.select_prompt_version(1, third, 1)?;
        ensure!(s.delete_message(1, 1, 0, None).is_err());
        ensure!(s.delete_message(1, 1, 0, Some(1)).is_err());
        s.delete_message(1, 1, 0, Some(2))?;
        ensure!(s.turn_anchors(1)? == [second]);
        ensure!(s.select_prompt_version(1, second, 1).is_err());
        s.select_prompt_version(1, second, third)?;
        let (point, _) = s.rewind_preview(1)?.context("turn")?;
        s.undo_send(1, &point.turn)?;
        ensure!(s.turn_anchors(1)? == [second] && s.prompt_versions(1)?.is_empty());
        s.delete_thread(1)?;
        Ok(())
    }

    #[test]
    fn live_undo_stops_only_the_selected_turn() -> Result<()> {
        use std::{sync::mpsc, time::Duration};
        let dir = tempfile::tempdir()?;
        let s = workspace(&dir)?;
        s.run(1, "keep", &RUN, |_| {})?;
        let worker = s.clone();
        let (tx, rx) = mpsc::channel();
        let job = std::thread::spawn(move || {
            worker.clone().run_notified(
                1,
                "withdraw",
                &RUN,
                (
                    move |turn| {
                        let _sent = tx.send(turn);
                        for _ in 0..200 {
                            if worker.inspect(1).is_ok_and(|t| t.stopping) {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(10));
                        }
                    },
                    |_| {},
                ),
            )
        });
        let turn = rx.recv_timeout(Duration::from_secs(5))?;
        ensure!(s.undo_send(1, "old").is_err() && !s.inspect(1)?.stopping);
        let (draft, _, _) = s.undo_send(1, &turn)?;
        ensure!(job.join().is_ok() && draft == "withdraw" && s.turn_anchors(1)? == [1]);
        Ok(())
    }
}

#[cfg(test)]
mod attachment_tests {
    use super::tests::{RUN, workspace};
    use crate::Store;
    use anyhow::{Context, Result, ensure};

    #[test]
    fn attachment_only_edits_follow_undo_redo_and_new_paths() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = workspace(&dir)?;
        let first = store.stage_bytes("before.txt", b"first")?;
        let second = store.stage_bytes("after.txt", b"second")?;
        store.run_with_files(
            1,
            ("read", std::slice::from_ref(&first)),
            &RUN,
            (|_| {}, |_| {}),
        )?;
        let original = store.attachments(1)?.first().context("original")?.id;
        let target = store.delivery_target(1, "Echo")?;
        store.revise_prompt(1, 0, "read", std::slice::from_ref(&second))?;
        ensure!(store.delivery_target(1, "Echo")? != target);
        ensure!(store.revise_prompt(1, 0, "stale", &[]).is_err());
        ensure!(store.attachment_content(original).is_err());
        let store = Store::at(dir.path())?;
        let selected = |version| -> Result<_> { Ok(store.prepare_edit(1, 1, version, "read")?.2) };
        ensure!(selected(1)? == std::slice::from_ref(&second));
        store.revise_prompt(1, 1, "without files", &[])?;
        ensure!(selected(2)?.is_empty());
        ensure!(store.revision(1, 2, 1)?.files == ["after.txt"]);
        ensure!(store.revision(1, 2, 2)?.files == ["before.txt"]);
        store.undo(1)?;
        ensure!(selected(3)? == std::slice::from_ref(&second));
        store.undo(1)?;
        ensure!(selected(4)? == std::slice::from_ref(&first));
        ensure!(store.attachment_content(original)? == b"first");
        store.redo(1, Some(4))?;
        ensure!(selected(5)? == std::slice::from_ref(&second));
        store.redo(1, Some(5))?;
        ensure!(selected(6)?.is_empty());
        store.undo(1)?;
        store.undo(1)?;
        store.edit(1, "changed")?;
        ensure!(store.redo(1, None).is_err() && second.content(&store).is_err());
        ensure!(selected(9)? == [first]);
        store.delete_thread(1)?;
        Ok(())
    }

    #[test]
    fn missing_edited_file_rolls_back_text_files_and_history() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = workspace(&dir)?;
        let original = store.stage_bytes("one", b"first")?;
        store.run_with_files(1, ("initial", &[original]), &RUN, (|_| {}, |_| {}))?;
        let a = store.stage_bytes("two", b"next")?;
        let b = store.stage_bytes("three", b"gone")?;
        store.discard_file(&b)?;
        ensure!(
            store
                .revise_prompt(1, 0, "update", &[a.clone(), b])
                .is_err()
        );
        ensure!(store.revisions(1)?.is_empty() && a.content(&store)? == b"next");
        let (_, text, files, _) = store.prepare_edit(1, 1, 0, "initial")?;
        ensure!(text == "initial" && files.first().context("file")?.name == "one");
        ensure!(store.revise_prompt(2, 0, "reply", &[a]).is_err());
        Ok(())
    }

    #[test]
    fn active_older_client_defers_file_history_only() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = workspace(&dir)?;
        store.run(1, "initial", &RUN, |_| {})?;
        let db = store.writer()?;
        db.execute_batch("DROP VIEW current_attachments; DROP TABLE file_edits;")?;
        let window = crate::session::Session::reserve(&store, crate::session::Client::Desktop)?;
        let app = Store::at(dir.path())?;
        app.edit(1, "text change")?;
        let file = app.stage_bytes("log", b"data")?;
        ensure!(
            app.revise_prompt(1, 1, "edit", std::slice::from_ref(&file))
                .is_err()
        );
        ensure!(app.prepare_edit(1, 1, 1, "edited")?.2.is_empty());
        drop(window);
        let upgraded = Store::at(dir.path())?;
        upgraded.revise_prompt(1, 1, "edit", &[file])?;
        ensure!(upgraded.attachments(1)?.len() == 1);
        Ok(())
    }
}
