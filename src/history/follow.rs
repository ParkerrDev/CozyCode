//! Staying in step with T3 Code while both are in use. What is new there
//! arrives here by itself: finished turns of threads that changed since the
//! last look. A thread that went on here is left alone from then on, unless
//! T3 Code has a copy of it from here: then both sides may go on with it.
use super::{
    ImportReport, Own, archive, copies, import_thread, only_own, pending, preferences, project,
    turns,
};
use crate::{Result, Store};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::path::{Path, PathBuf};

/// How T3 Code is followed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Follow {
    pub active: bool,
    /// The providers in T3 Code whose threads stay there.
    pub without: Vec<String>,
}

/// What one look brought.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Followed {
    /// Messages that were not here yet.
    pub messages: usize,
    /// Threads that could not be read.
    pub skipped: usize,
    /// Check again after local work finishes even if T3 has not written anything.
    pub waiting: bool,
    /// Refresh the sidebar for new threads and titles even without new messages.
    pub changed: bool,
}

struct Changed {
    key: String,
    title: String,
    stamp: String,
}

impl Store {
    /// # Errors
    /// Returns storage errors.
    pub fn following(&self) -> Result<Follow> {
        let row = self
            .db()?
            .query_row("SELECT active,without FROM t3_follow WHERE id=1", [], |r| {
                Ok((r.get(0)?, r.get::<_, String>(1)?))
            })
            .optional()?;
        let Some((active, without)) = row else {
            return Ok(Follow::default());
        };
        Ok(Follow {
            active,
            without: serde_json::from_str(&without)?,
        })
    }

    /// Follow T3 Code from now on, or stop.
    /// # Errors
    /// Returns storage errors.
    pub fn follow(&self, active: bool, without: &[String]) -> Result<()> {
        let without = serde_json::to_string(without)?;
        self.change(
            "INSERT INTO t3_follow(id,active,without) VALUES(1,?1,?2)
             ON CONFLICT(id) DO UPDATE SET active=?1,without=?2",
            params![active, without],
        )
        .map(drop)
    }

    /// Threads of T3 Code whose thread was deleted here.
    pub(super) fn gone(&self) -> Result<Vec<String>> {
        let db = self.db()?;
        let mut read = db.prepare(
            "SELECT source FROM t3_gone UNION SELECT there FROM t3_copies
             WHERE thread NOT IN (SELECT id FROM threads) LIMIT 100000",
        )?;
        let rows = read.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Threads deleted here may come back with the next import.
    pub(crate) fn forget_gone(&self) -> Result<()> {
        // Of a thread and its copies only the fullest one comes back.
        self.write(|db| {
            db.execute_batch(
                "DELETE FROM t3_gone;
                 DELETE FROM t3_copies WHERE state='current'
                  AND thread NOT IN (SELECT id FROM threads)",
            )?;
            Ok(())
        })
    }

    /// Bring over what is new in T3 Code, when it is followed.
    /// # Errors
    /// Reports a database that cannot be read. One damaged thread is skipped.
    pub fn catch_up(&self, home: &Path) -> Result<Followed> {
        let follow = self.following()?;
        let path = database(home);
        if !follow.active || !path.is_file() {
            return Ok(Followed::default());
        }
        let mut source = open(&path)?;
        let read = source.transaction()?;
        if !turns::known(&read)? {
            return Ok(Followed::default());
        }
        let own = Own {
            without: follow.without,
            gone: self.gone()?,
            shared: copies::shared(&self.db()?)?,
        };
        only_own(&read, &own)?;
        let changes = changed(&read, &self.db()?)?;
        if changes.is_empty() {
            return Ok(Followed::default());
        }
        let config = preferences::Config::for_sync(&path, self.configured()?)?;
        let files = archive::Files::open(&path, true)?;
        self.write(|db| bring(&read, db, (&config, &files), &changes))
    }
}

pub(super) fn database(home: &Path) -> PathBuf {
    home.join(".t3/userdata/statev2.sqlite")
}

/// T3 Code's database, only to read.
pub(crate) fn open(path: &Path) -> Result<Connection> {
    let source = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    source.pragma_update(None, "trusted_schema", false)?;
    source.busy_timeout(std::time::Duration::from_secs(2))?;
    Ok(source)
}

/// Match each thread independently. T3 imports can carry old timestamps and
/// two turns can finish in the same millisecond.
fn changed(src: &Connection, db: &Connection) -> Result<Vec<Changed>> {
    if !src.column_exists(None, "orchestration_v2_projection_threads", "updated_at")? {
        return Ok(Vec::new());
    }
    let mut stmt = src.prepare(
        "SELECT t.thread_id,t.title,json_array(t.updated_at,t.title,
           (SELECT m.message_id FROM orchestration_v2_projection_messages m
            WHERE m.thread_id=t.thread_id ORDER BY m.created_at DESC,m.message_id DESC LIMIT 1))
         FROM orchestration_v2_projection_threads t JOIN projection_projects p USING(project_id)
         WHERE t.deleted_at IS NULL AND p.deleted_at IS NULL ORDER BY t.updated_at,t.thread_id LIMIT 100001",
    )?;
    let mut seen = db.prepare("SELECT EXISTS(SELECT 1 FROM t3_seen WHERE source=? AND stamp=?)")?;
    let mut changes = Vec::new();
    let mut rows = stmt.query([])?;
    for n in 0..=100_000 {
        let Some(row) = rows.next()? else { break };
        crate::check(n < 100_000, "Too many T3 threads")?;
        let key: String = row.get(0)?;
        let stamp: String = row.get(2)?;
        if !seen.query_row([&key, &stamp], |r| r.get::<_, bool>(0))? {
            changes.push(Changed {
                key,
                title: row.get(1)?,
                stamp,
            });
        }
    }
    Ok(changes)
}

fn remember(db: &Connection, change: &Changed, id: i64) -> Result<()> {
    db.prepare_cached(
        "INSERT INTO t3_seen(source,thread,stamp) VALUES(?,?,?)
         ON CONFLICT(source) DO UPDATE SET thread=excluded.thread,stamp=excluded.stamp",
    )?
    .execute(params![change.key, id, change.stamp])?;
    Ok(())
}

/// A full import may have skipped turns still streaming on the other side.
pub(super) fn reached(src: &Connection, db: &Connection) -> Result<()> {
    for change in changed(src, db)? {
        if let Some(at) = copies::standing(db, &change.key)?
            && !at.running
            && !copies::busy(src, &change.key)?
        {
            remember(db, &change, at.thread)?;
        }
    }
    Ok(())
}

fn wanted(db: &Connection, change: &Changed) -> Result<bool> {
    Ok(db
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM t3_follow WHERE active)
            AND NOT EXISTS(SELECT 1 FROM t3_gone WHERE source=?1)
            AND NOT EXISTS(SELECT 1 FROM t3_seen WHERE source=?1 AND stamp=?2)
            AND NOT EXISTS(SELECT 1 FROM t3_copies c WHERE c.there=?1
                AND NOT EXISTS(SELECT 1 FROM threads WHERE id=c.thread))",
        )?
        .query_row([&change.key, &change.stamp], |row| row.get(0))?)
}

/// Keep a failed thread, its project and its provider references inside the
/// same savepoint. Other threads can still make progress.
fn bring(
    src: &Connection,
    db: &Connection,
    from: (&preferences::Config, &archive::Files),
    changes: &[Changed],
) -> Result<Followed> {
    let mut done = Followed::default();
    let mut began = std::time::Instant::now();
    for thread in changes {
        if began.elapsed() >= super::BREATH {
            crate::store::breathe(db)?;
            began = std::time::Instant::now();
        }
        // A deletion or a second poll can commit while we read the other
        // database or yield to another writer.
        if !wanted(db, thread)? {
            continue;
        }
        let at = copies::standing(db, &thread.key)?.unwrap_or_default();
        if at.local && !at.shared {
            remember(db, thread, at.thread)?;
            continue;
        }
        if at.running || copies::busy(src, &thread.key)? {
            done.waiting = true;
            continue;
        }
        db.execute_batch("SAVEPOINT one")?;
        let brought = if at.shared {
            copies::take(src, db, from.1, (&thread.key, at.thread)).map(|n| (at.thread, n))
        } else {
            one(src, db, from, thread)
        };
        if let Ok((id, messages)) = brought {
            remember(db, thread, id)?;
            done.messages = done.messages.saturating_add(messages);
            done.changed = true;
        } else {
            db.execute_batch("ROLLBACK TO one")?;
            done.skipped = done.skipped.saturating_add(1);
        }
        db.execute_batch("RELEASE one")?;
    }
    Ok(done)
}

fn one(
    src: &Connection,
    db: &Connection,
    (config, files): (&preferences::Config, &archive::Files),
    thread: &Changed,
) -> Result<(i64, usize)> {
    let mut stmt = src.prepare_cached(
        "SELECT t.thread_id,t.project_id,t.title,t.default_provider,p.title,p.workspace_root,
          json_extract(t.payload_json,'$.worktreePath'),json_extract(t.payload_json,'$.modelSelection')
         FROM orchestration_v2_projection_threads t JOIN projection_projects p USING(project_id)
         WHERE t.thread_id=?",
    )?;
    let mut rows = stmt.query([&thread.key])?;
    let row = rows.next()?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
    project(
        db,
        &row.get::<_, String>(1)?,
        &row.get::<_, String>(4)?,
        &row.get::<_, String>(5)?,
    )?;
    let adapter: String = row.get(3)?;
    let names = (
        thread.key.as_str(),
        thread.title.as_str(),
        config.profile_name(&adapter),
    );
    let (id, _) = import_thread(db, row, names, true)?;
    if let Some(json) = row.get::<_, Option<String>>(7)? {
        config.set_model(db, id, &adapter, &json)?;
    }
    entitle(db, (&thread.key, id), &thread.title)?;
    let mut report = ImportReport::default();
    turns::thread(src, db, (&thread.key, id, false), files, &mut report)?;
    pending::sessions(src, db, Some(&thread.key))?;
    Ok((id, report.imported))
}

/// Follow a new title, unless the person gave the thread another one here.
pub(super) fn entitle(db: &Connection, (key, thread): (&str, i64), title: &str) -> Result<()> {
    db.prepare_cached(
        "UPDATE threads SET title=?2 WHERE id=?3 AND title<>?2
          AND title=(SELECT title FROM t3_titles WHERE source=?1)",
    )?
    .execute(params![key, title, thread])?;
    db.prepare_cached(
        "INSERT INTO t3_titles VALUES(?1,?2) ON CONFLICT(source) DO UPDATE SET title=?2",
    )?
    .execute([key, title])?;
    Ok(())
}
