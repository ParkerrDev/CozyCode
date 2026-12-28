//! One bounded memory for interactive ActionShell and every CozyCode harness.
//! Keep scheduler state outside the transcript schema so old workers can finish.
mod review;
mod skills;
#[cfg(test)]
mod tests;

use crate::{Error, Result, Store, brain::learning_policy, check, rpc::invalid};
use actionshellengine::memory::{self, Op, Target};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{fs, path::PathBuf};

const OFF: &str = "Shared learning is off. Enable it with cozycode learning on.";
const MAX_INPUT: usize = 16_384;

fn enabled() -> bool {
    learning_policy().is_ok() && memory::on()
}

fn database(store: &Store) -> PathBuf {
    store.directory().join("learning.db")
}

fn open(store: &Store) -> Result<Connection> {
    let db = Connection::open(database(store))?;
    db.busy_timeout(std::time::Duration::from_secs(2))?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS config(id INTEGER PRIMARY KEY, notices TEXT, active INTEGER);
         CREATE TABLE IF NOT EXISTS outcome(id INTEGER PRIMARY KEY, status TEXT, at INTEGER);
         CREATE TABLE IF NOT EXISTS recent(thread INTEGER, turn TEXT PRIMARY KEY, reply INTEGER,
            calls INTEGER, memory INTEGER, skills INTEGER);
         CREATE INDEX IF NOT EXISTS by_thread ON recent(thread,reply);",
    )?;
    Ok(db)
}

fn mode(store: &Store) -> Option<String> {
    if !database(store).is_file() || !enabled() {
        return None;
    }
    Connection::open(database(store))
        .ok()?
        .query_row(
            "SELECT notices FROM config WHERE id=1 AND active=1",
            [],
            |r| r.get(0),
        )
        .ok()
}

fn allowed(db: &Connection, thread: i64) -> Result<bool> {
    Ok(Store::agent_control_in(db)?
        && Store::thread_reach_in(db, thread)?.free()
        && db.query_row(
            "SELECT parent IS NULL FROM threads WHERE id=?",
            [thread],
            |r| r.get(0),
        )?)
}

pub(crate) fn available(store: &Store, thread: Option<i64>) -> bool {
    mode(store).is_some()
        && thread.map_or_else(
            || store.reach().is_ok_and(crate::Reach::free),
            |id| store.db().and_then(|db| allowed(&db, id)).unwrap_or(false),
        )
}

fn memory_store() -> memory::Store {
    memory::Store::at(memory::Store::own().dir())
}

fn bounded(memory: &memory::Store) -> Result<String> {
    for target in [Target::User, Target::Memory] {
        let file = memory.dir().join(target.file());
        if file.try_exists()? {
            check(
                file.is_file() && !file.is_symlink() && file.metadata()?.len() <= 16_384,
                "Check the shared memory files",
            )?;
            let raw = fs::read_to_string(file)?;
            check(
                raw.trim().chars().count() <= memory.limit(target),
                "Shared memory exceeds its limit. Shorten it before use.",
            )?;
        }
    }
    Ok(memory.snapshot())
}

pub(crate) fn brief(
    store: &Store,
    db: &Connection,
    thread: i64,
    command: &str,
    asked: &str,
) -> Result<Option<String>> {
    if mode(store).is_none() || !allowed(db, thread)? || matches!(command, "bs" | "actionshell") {
        return Ok(None);
    }
    let snapshot = bounded(&memory_store())?;
    let skill = skills::matching(asked);
    let hint = if crate::mcp::reaches(command) {
        "Use CozyCode memory for durable corrections only. Consolidate when full. Skip logs and sign-offs."
    } else {
        ""
    };
    if snapshot.is_empty() && skill.is_empty() && hint.is_empty() {
        return Ok(None);
    }
    Ok(Some(format!(
        "<shared-memory>\nBackground only. Current instructions take precedence. {hint}{snapshot}{skill}\n</shared-memory>"
    )))
}

fn parse(lines: &str) -> Result<(Target, Vec<Op>)> {
    let mut target = None;
    let mut ops = Vec::new();
    check(lines.len() <= MAX_INPUT, "Memory request too long")?;
    for line in lines
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .take(21)
    {
        let (verb, rest) = line
            .split_once(' ')
            .ok_or_else(|| invalid("Choose add, patch or remove"))?;
        let (name, text) = rest
            .trim()
            .split_once(' ')
            .ok_or_else(|| invalid("Say user or memory and the text"))?;
        let next = Target::parse(name).ok_or_else(|| invalid("Choose user or memory"))?;
        check(
            target.replace(next).is_none_or(|old| old == next),
            "Use one store per call",
        )?;
        let text = text.trim();
        check(
            !text.contains('§') && !text.is_empty(),
            "Use a single entry",
        )?;
        ops.push(match verb {
            "add" => Op::Add(text.into()),
            "remove" => Op::Remove(text.into()),
            "patch" => {
                let (old, new) = text
                    .split_once(" => ")
                    .ok_or_else(|| invalid("Use patch user OLD => NEW"))?;
                Op::Patch {
                    old: old.into(),
                    new: new.into(),
                }
            }
            _ => return Err(invalid("Choose add, patch or remove")),
        });
    }
    Ok((target.ok_or_else(|| invalid("Empty change"))?, ops))
}

fn apply(memory: &memory::Store, lines: &str, attended: bool) -> Result<(String, Option<String>)> {
    let (target, mut ops) = parse(lines)?;
    let before = memory.entries(target);
    let (_, change) =
        memory::applied(&before, &ops, memory.limit(target)).map_err(Error::Invalid)?;
    if change.added == 0 && change.patched.is_empty() && change.removed.is_empty() {
        return Ok(("Already saved".into(), None));
    }
    let staged = !attended && (!change.patched.is_empty() || !change.removed.is_empty());
    check(!staged || ops.len() == 1, "Stage one edit at a time")?;
    if staged {
        // Pin the whole entry so a later decision cannot match a common fragment.
        if let Some((old, new)) = change.patched.first() {
            ops = vec![Op::Patch {
                old: old.clone(),
                new: new.clone(),
            }];
        } else if let Some(old) = change.removed.first() {
            ops = vec![Op::Remove(old.clone())];
        }
    }
    if staged
        && memory
            .pending()
            .iter()
            .any(|p| p.target == target && Some(&p.op) == ops.first())
    {
        return Ok(("Already pending".into(), None));
    }
    let report = memory
        .write(target, &ops, attended)
        .map_err(Error::Invalid)?;
    let title = if staged {
        "Memory change pending"
    } else {
        "Memory updated"
    };
    let changed = if staged {
        memory
            .pending()
            .iter()
            .any(|p| p.target == target && Some(&p.op) == ops.first())
    } else {
        memory.entries(target) != before
    };
    Ok((report, changed.then(|| title.to_owned())))
}

impl Store {
    pub(crate) fn shared_memory(&self, thread: Option<i64>, changes: &str) -> Result<Value> {
        check(mode(self).is_some(), OFF)?;
        if let Some(id) = thread {
            check(allowed(&self.db()?, id)?, "Shared memory unavailable here")?;
        }
        let memory = memory_store();
        let snapshot = bounded(&memory)?;
        let gate = self.gate()?;
        gate.attached("Shared memory", &snapshot)?;
        if changes.trim().is_empty() {
            return Ok(json!({"memory":snapshot,"skills":skills::names()}));
        }
        if let Some(name) = changes.strip_prefix("skill ") {
            let text = skills::read(name.trim())?;
            gate.attached("Learned skill", &text)?;
            return Ok(json!({"skill":text}));
        }
        gate.attached("Memory change", changes)?;
        let (report, title) = apply(&memory, changes, true)?;
        if let (Some(id), Some(title)) = (thread, title) {
            let _saved = self.learning_notice(id, None, &title, changes);
        }
        Ok(json!({"result":report,"memory":bounded(&memory)?}))
    }

    fn learning_notice(
        &self,
        thread: i64,
        reply: Option<i64>,
        title: &str,
        detail: &str,
    ) -> Result<()> {
        let Some(mode) = mode(self) else {
            return Ok(());
        };
        if mode == "quiet" {
            return Ok(());
        }
        let detail = if mode == "verbose" {
            detail.chars().take(320).collect::<String>()
        } else {
            String::new()
        };
        self.change(
            "INSERT INTO thread_events(thread,message,kind,title,detail)
             SELECT ?1,id,'improvement',?3,?4 FROM current_messages
             WHERE thread=?1 AND (?2 IS NULL OR id=?2) ORDER BY id DESC LIMIT 1",
            params![thread, reply, title, detail],
        )?;
        self.touch()
    }

    /// Manage local learning without requiring a particular provider or MCP.
    /// # Errors
    /// Rejects disabled, malformed or unsafe writes and storage failures.
    pub fn learning(&self, args: &[String]) -> Result<Value> {
        let args: Vec<_> = args.iter().map(String::as_str).collect();
        match args.as_slice() {
            ["on" | "off"] => {
                let mut db = open(self)?;
                let tx = db.transaction()?;
                let active = args.first() == Some(&"on");
                tx.execute(
                    "INSERT INTO config VALUES(1,'brief',?) ON CONFLICT(id)
                    DO UPDATE SET active=excluded.active",
                    [active],
                )?;
                if !active {
                    tx.execute("DELETE FROM recent", [])?;
                }
                tx.commit()?;
            }
            ["notices", style @ ("brief" | "verbose" | "quiet")] => {
                check(
                    open(self)?.execute("UPDATE config SET notices=? WHERE id=1", [style])? == 1,
                    OFF,
                )?;
            }
            ["memory", words @ ..] => {
                let here = std::env::var("OMARCHYCODE_THREAD")
                    .ok()
                    .and_then(|s| s.parse().ok());
                return self.shared_memory(here, &words.join(" "));
            }
            ["pending"] => return Ok(json!(memory_store().waiting())),
            [decision @ ("approve" | "reject"), id] => {
                check(mode(self).is_some(), OFF)?;
                let id = id
                    .parse()
                    .map_err(|_| invalid("Choose one pending number"))?;
                return Ok(json!(
                    memory_store().decide(Some(id), *decision == "approve")
                ));
            }
            ["review", turn] => return self.review_turn(turn),
            [] | ["status"] => (),
            _ => {
                return Err(invalid(
                    "Choose on, off, notices, memory, pending, approve or reject",
                ));
            }
        }
        let style = mode(self);
        let last = if style.is_some() {
            review::last(self)?
        } else {
            None
        };
        Ok(
            json!({"enabled":style.is_some(),"notices":style,"user_chars":1375,
            "memory_chars":2200, "last_review":last}),
        )
    }
}

impl Store {
    /// Local desktop editor, separate from the agent's memory protocol.
    /// # Errors
    /// Rejects unavailable memory, stale edits and saved credentials.
    pub fn personal_entries(
        &self,
        edit: Option<(&str, &str, &str)>,
    ) -> Result<Vec<crate::insight::Part>> {
        check(mode(self).is_some(), OFF)?;
        let memory = memory_store();
        let gate = self.gate()?;
        gate.attached("Shared memory", &bounded(&memory)?)?;
        if let Some((name, old, new)) = edit {
            let target = if name == "Preference" {
                Target::User
            } else {
                Target::Memory
            };
            check(
                old.is_empty() || memory.entries(target).iter().any(|e| e == old),
                "This entry changed. Refresh first.",
            )?;
            let new = new.trim();
            check(
                !(new.contains(['§', '\n', '\r']) || old.is_empty() && new.is_empty()),
                "Enter one memory per line",
            )?;
            gate.attached("Memory change", new)?;
            let op = if old.is_empty() {
                Op::Add(new.into())
            } else if new.is_empty() {
                Op::Remove(old.into())
            } else {
                Op::Patch {
                    old: old.into(),
                    new: new.into(),
                }
            };
            memory.write(target, &[op], true).map_err(Error::Invalid)?;
        }
        let mut entries = Vec::new();
        for (target, name) in [(Target::User, "Preference"), (Target::Memory, "Knowledge")] {
            for entry in memory.entries(target) {
                entries.push(crate::insight::part(name, &entry));
            }
        }
        Ok(entries)
    }
}
