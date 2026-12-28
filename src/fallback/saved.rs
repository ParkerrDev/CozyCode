//! The stored side of fallback: the user's choice, which accounts said they
//! were out, and what each thread switched to.
use super::{Limit, limit};
use crate::{DeliveryTarget, Error, Result, Store, Target, check};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{SystemTime, UNIX_EPOCH},
};

/// Who decides which account takes over.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// By intelligence and usage left, worked out again for every switch.
    #[default]
    Automatic,
    /// The user's own order.
    Manual,
    /// Never switch.
    Off,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Self::Automatic => "automatic",
            Self::Manual => "manual",
            Self::Off => "off",
        }
    }
}

/// The fallback choice. Automatic until the user makes one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub mode: Mode,
    /// The user's own order of accounts, kept while another mode is on.
    pub accounts: Vec<String>,
    /// Providers no message goes to by itself, by their pool of accounts.
    #[serde(default)]
    pub skipped: BTreeSet<String>,
}

impl Settings {
    /// The order to follow in manual mode.
    #[must_use]
    pub fn manual(&self) -> Option<&[String]> {
        (self.mode == Mode::Manual).then_some(self.accounts.as_slice())
    }
}

/// The settings and every account that said it was out of usage.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub settings: Settings,
    pub limits: BTreeMap<String, Limit>,
}

/// A line in a thread saying what it switched to and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub id: i64,
    /// The message it follows, or 0 at the top of the thread.
    pub after: i64,
    pub body: String,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or_default()
}

fn note(db: &Connection, thread: i64, body: &str) -> Result<()> {
    let body: String = body.trim().chars().take(900).collect();
    db.execute(
        "INSERT INTO fallback_notes(thread,after,body)
         VALUES(?1,coalesce((SELECT max(id) FROM current_messages WHERE thread=?1),0),?2)",
        params![thread, body],
    )?;
    Ok(())
}

fn switch_account(
    db: &Connection,
    thread: &crate::Thread,
    account: &str,
    refused: Option<&str>,
) -> Result<()> {
    let id = thread.id;
    let last: Option<i64> = db.query_row(
        "SELECT max(id) FROM current_messages WHERE thread=?",
        [id],
        |r| r.get(0),
    )?;
    if let Some(turn) = refused {
        let current = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM reply_turns r JOIN current_messages m ON m.id=r.reply
             WHERE r.thread=? AND r.turn=? AND r.reply=? AND m.role='error')",
            params![id, turn, last],
            |r| r.get(0),
        )?;
        check(current, "Another turn replaced the failed send")?;
    }
    if last.is_none() {
        return crate::model::select_account(db, id, thread.project, account);
    }
    db.execute(
        "UPDATE threads SET provider=? WHERE id=?",
        params![account, id],
    )?;
    // A manual handoff might still be pending when its recipient runs out.
    db.execute(
        "UPDATE provider_transfers SET recipient=? WHERE message=?",
        params![account, last],
    )?;
    db.execute("DELETE FROM bs_sessions WHERE thread=?", [id])?;
    Ok(())
}

impl Store {
    /// The fallback settings and the accounts out of usage.
    /// # Errors
    /// Reports storage errors.
    pub fn fallback_state(&self) -> Result<State> {
        let db = self.db()?;
        let row: Option<(String, String)> = db
            .query_row(
                "SELECT mode,accounts FROM fallback_settings WHERE id=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let skipped = db
            .prepare("SELECT pool FROM fallback_skips LIMIT 256")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let settings = match row {
            Some((mode, accounts)) => Settings {
                mode: match mode.as_str() {
                    "manual" => Mode::Manual,
                    "off" => Mode::Off,
                    _ => Mode::Automatic,
                },
                accounts: serde_json::from_str(&accounts)?,
                skipped,
            },
            None => Settings {
                skipped,
                ..Settings::default()
            },
        };
        let mut query = db.prepare("SELECT account,at,until FROM account_limits LIMIT 256")?;
        let limits = query
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    Limit {
                        at: r.get(1)?,
                        until: r.get(2)?,
                    },
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(State { settings, limits })
    }

    /// Choose who decides, and in manual mode the order.
    /// # Errors
    /// Rejects an order with repeated or too many accounts.
    pub fn save_fallback(&self, settings: &Settings) -> Result<()> {
        let names = &settings.accounts;
        let unique = names.iter().collect::<std::collections::BTreeSet<_>>();
        check(
            names.len() <= super::MAX_ACCOUNTS && unique.len() == names.len(),
            "List each account once",
        )?;
        let order = serde_json::to_string(names)?;
        self.write(|db| {
            db.execute(
                "INSERT INTO fallback_settings(id,mode,accounts) VALUES(1,?1,?2)
                 ON CONFLICT(id) DO UPDATE SET mode=excluded.mode,accounts=excluded.accounts",
                params![settings.mode.name(), order],
            )?;
            db.execute("DELETE FROM fallback_skips", [])?;
            for pool in settings.skipped.iter().take(super::MAX_ACCOUNTS) {
                db.execute("INSERT INTO fallback_skips(pool) VALUES(?)", [pool])?;
            }
            Ok(())
        })
    }

    /// Remember what a finished turn says about its account: out of usage, or
    /// answering again.
    pub(crate) fn note_outcome(&self, account: &str, outcome: std::result::Result<(), &Error>) {
        let _saved = match outcome {
            Ok(()) => self.clear_account_limit(account),
            Err(Error::Stopped) => Ok(()),
            Err(error) => limit(&error.to_string(), now()).map_or(Ok(()), |l| {
                self.change(
                    "INSERT INTO account_limits(account,at,until) VALUES(?1,?2,?3)
                     ON CONFLICT(account) DO UPDATE SET at=excluded.at,until=excluded.until",
                    params![account, l.at, l.until],
                )
                .map(|_| ())
            }),
        };
    }

    /// Forget that an account was out of usage, after a reset for example.
    /// # Errors
    /// Reports storage errors.
    pub fn clear_account_limit(&self, account: &str) -> Result<()> {
        let held: bool = self.db()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM account_limits WHERE account=?)",
            [account],
            |r| r.get(0),
        )?;
        if held {
            self.change("DELETE FROM account_limits WHERE account=?", [account])?;
        }
        Ok(())
    }

    /// Older versions continued on a branch. The original can reclaim that
    /// exact destination after a refusal, without sending another prompt.
    pub(crate) fn refused_switch(&self, thread: &crate::Thread, account: &str) -> Result<String> {
        let row: Option<(String, String)> = self.db()?.query_row(
            "SELECT r.turn,m.body FROM reply_turns r JOIN current_messages m ON m.id=r.reply
             WHERE r.thread=?1 AND m.role='error'
             AND r.reply=(SELECT max(id) FROM current_messages WHERE thread=?1)
             AND EXISTS(SELECT 1 FROM conversation_branches b
               JOIN fallback_notes f ON f.thread=b.origin AND f.after=b.message
               JOIN current_messages c ON c.thread=b.thread AND c.source=printf('fork:%d:%d',b.thread,b.message)
               JOIN provider_transfers p ON p.message=c.id
               WHERE b.origin=?1 AND p.sender=?2 AND p.recipient=?3
               AND f.body LIKE 'Continued in a new thread.%')",
            params![thread.id, thread.provider, account],
            |r| Ok((r.get(0)?, r.get(1)?)),
        ).optional()?;
        row.filter(|(_, error)| limit(error, now()).is_some() || super::signed_out(error))
            .map(|(turn, _)| turn)
            .ok_or_else(|| {
                Error::Invalid(
                    "Choose the previous fallback account after a usage or sign-in error".into(),
                )
            })
    }

    /// Switch the account in place. Manual handoffs alone create branches.
    /// # Errors
    /// Rejects stale targets, running or delegated threads and invalid choices.
    pub fn fall_back(
        &self,
        target: Target,
        expected: &str,
        to: (&str, Option<&str>, Option<&str>),
        why: &str,
    ) -> Result<i64> {
        self.fall_back_after((target, expected), to, why, None)
    }

    /// When retrying a refused turn, verify it is still the latest result
    /// after checking account availability. Commit the note with the switch.
    /// # Errors
    /// Also rejects a retry superseded by another turn.
    pub fn fall_back_after(
        &self,
        from: (Target, &str),
        to: (&str, Option<&str>, Option<&str>),
        why: &str,
        refused: Option<&str>,
    ) -> Result<i64> {
        self.apply_fallback(from, to, why, refused.map(|turn| (turn, None)))
    }

    /// Retry a refused turn only while its original destination is still selected.
    /// # Errors
    /// Rejects a changed model, effort, tier or account, even during the account check.
    pub fn fall_back_from(
        &self,
        from: (Target, &str),
        to: (&str, Option<&str>, Option<&str>),
        why: &str,
        refused: Option<(&str, &DeliveryTarget)>,
    ) -> Result<i64> {
        self.apply_fallback(
            from,
            to,
            why,
            refused.map(|(turn, sent)| (turn, Some(sent))),
        )
    }

    fn apply_fallback(
        &self,
        (target, expected): (Target, &str),
        (account, model, effort): (&str, Option<&str>, Option<&str>),
        why: &str,
        refused: Option<(&str, Option<&DeliveryTarget>)>,
    ) -> Result<i64> {
        check(!why.trim().is_empty(), "Say why the thread moved")?;
        check(
            target.parent.is_none()
                && (expected != account || (model.is_some() && refused.is_none())),
            "Choose a different account or model for a main thread",
        )?;
        self.validate_switch(account, model, effort)?;
        self.write(|db| {
            let id = if let Some(id) = target.thread {
                let old = Self::stored_thread(db, id)?;
                crate::away::stays_there(db, id)?;
                check(
                    old.parent.is_none()
                        && old.project == target.project
                        && old.provider == expected
                        && old.status != "running",
                    "The thread changed before the account switch",
                )?;
                if let Some((turn, Some(sent))) = refused {
                    let mut accepted = sent.clone();
                    accepted.follow(None, turn);
                    accepted.verify(&self.retry_target(db, &old, turn)?)?;
                }
                if expected == account {
                    check(old.model.as_deref() != model, "The model already changed")?;
                } else {
                    switch_account(db, &old, account, refused.map(|(turn, _)| turn))?;
                }
                id
            } else {
                check(refused.is_none(), "The original thread is missing")?;
                Self::create_thread(db, target.project, account, None)?
            };
            crate::handoff::select(db, id, model, effort)?;
            note(db, id, why)?;
            Ok(id)
        })
    }

    /// Leave a line in a thread about a switch that could not be made.
    /// # Errors
    /// Reports storage errors.
    pub fn note_fallback(&self, thread: i64, body: &str) -> Result<()> {
        check(!body.trim().is_empty(), "Say what happened")?;
        self.write(|db| note(db, thread, body))
    }

    /// The switches of a thread, oldest first.
    /// # Errors
    /// Reports storage errors.
    pub fn fallback_notes(&self, thread: i64) -> Result<Vec<Note>> {
        let db = self.db()?;
        let mut query = db.prepare_cached(
            "SELECT id,after,body FROM (SELECT id,after,body FROM fallback_notes
             WHERE thread=? ORDER BY id DESC LIMIT 128) ORDER BY id",
        )?;
        let rows = query.query_map([thread], |r| {
            Ok(Note {
                id: r.get(0)?,
                after: r.get(1)?,
                body: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> anyhow::Result<(tempfile::TempDir, Store)> {
        let dir = tempfile::tempdir()?;
        std::fs::write(
            dir.path().join("providers.json"),
            r#"[{"name":"Main","command":"codex"},{"name":"Spare","command":"codex"},{"name":"Echo","command":"cat"}]"#,
        )?;
        let store = Store::at(dir.path())?;
        Ok((dir, store))
    }

    #[test]
    fn automatic_until_the_user_chooses() -> anyhow::Result<()> {
        let (_dir, store) = store()?;
        assert_eq!(store.fallback_state()?, State::default());
        assert_eq!(store.fallback_state()?.settings.mode, Mode::Automatic);
        let mine = Settings {
            mode: Mode::Manual,
            accounts: vec!["Spare".into(), "Main".into()],
            skipped: BTreeSet::from(["cat".into()]),
        };
        store.save_fallback(&mine)?;
        assert_eq!(store.fallback_state()?.settings, mine);
        let twice = Settings {
            accounts: vec!["Main".into(), "Main".into()],
            ..mine.clone()
        };
        assert!(store.save_fallback(&twice).is_err());
        assert_eq!(store.fallback_state()?.settings, mine);
        Ok(())
    }

    #[test]
    fn a_limit_is_kept_until_the_account_answers() -> anyhow::Result<()> {
        let (_dir, store) = store()?;
        let spent = Error::Invalid(super::super::exhausted("", Some(now() + 7_200)));
        store.note_outcome("Main", Err(&spent));
        store.note_outcome("Spare", Err(&Error::Invalid("Connection reset".into())));
        store.note_outcome("Spare", Err(&Error::Stopped));
        let limits = store.fallback_state()?.limits;
        assert_eq!(limits.keys().collect::<Vec<_>>(), ["Main"]);
        assert!(limits.get("Main").is_some_and(|l| l.until.is_some()));
        store.note_outcome("Main", Ok(()));
        assert!(store.fallback_state()?.limits.is_empty());
        Ok(())
    }

    #[test]
    fn a_blank_thread_changes_in_place_and_says_so() -> anyhow::Result<()> {
        let (_dir, store) = store()?;
        let id = store.thread(1, "Main", None)?;
        let target = Target {
            thread: Some(id),
            ..Target::blank(1)
        };
        let next = store.fall_back(target, "Main", ("Spare", None, None), "Main is out.")?;
        assert_eq!(next, id);
        assert_eq!(store.thread_by_id(id)?.provider, "Spare");
        let notes = store.fallback_notes(id)?;
        assert_eq!(notes.first().map(|n| n.after), Some(0));
        Ok(())
    }

    #[test]
    fn an_old_automatic_branch_can_return_its_account_only_for_the_latest_failure()
    -> anyhow::Result<()> {
        let (_dir, store) = store()?;
        let id = store.thread(1, "Main", None)?;
        let at = Target {
            thread: Some(id),
            ..Target::blank(1)
        };
        store.write(|db| {
            db.execute(
                "INSERT INTO messages(thread,role,body) VALUES(?,'user','hi')",
                [id],
            )?;
            let prompt = db.last_insert_rowid();
            db.execute(
                "INSERT INTO messages(thread,role,body) VALUES(?,'error','usage limit')",
                [id],
            )?;
            let error = db.last_insert_rowid();
            db.execute(
                "INSERT INTO reply_turns(turn,thread,prompt,reply) VALUES('one',?,?,?)",
                params![id, prompt, error],
            )?;
            db.execute("UPDATE threads SET status='failed' WHERE id=?", [id])?;
            Ok(())
        })?;
        let old = store.thread_by_id(id)?;
        let branch = store.handoff(id, "Main", "Spare", (None, None))?;
        assert_ne!(id, branch);
        assert!(store.refused_switch(&old, "Spare").is_err());
        store.note_fallback(id, "Continued in a new thread. Switched to Spare.")?;
        assert!(store.refused_switch(&old, "Echo").is_err());
        let turn = store.refused_switch(&old, "Spare")?;
        let dest = ("Spare", None, None);
        assert!(
            store
                .fall_back_after((at, "Main"), dest, "stale", Some("two"))
                .is_err()
        );
        assert_eq!(store.thread_by_id(id)?.provider, "Main");
        assert_eq!(
            store.fall_back_after((at, "Main"), dest, "ok", Some(&turn))?,
            id
        );
        assert_eq!(store.snapshot()?.threads.len(), 2);
        Ok(())
    }

    #[test]
    fn switches_keep_one_thread_its_goal_and_every_note() -> anyhow::Result<()> {
        let (_dir, store) = store()?;
        let id = store.thread(1, "Echo", None)?;
        store.write(|db| {
            db.execute(
                "INSERT INTO messages(thread,role,body) VALUES(?1,'user','hi'),(?1,'assistant','hello')",
                [id],
            )?;
            Ok(())
        })?;
        let at = |thread| Target {
            thread: Some(thread),
            ..Target::blank(1)
        };
        store.set_goal(id, "Finish the work")?;
        let goal = store.goal(id)?;
        let next = store.fall_back(at(id), "Echo", ("Main", None, None), "Echo is out.")?;
        assert_eq!(next, id);
        assert_eq!(store.thread_by_id(next)?.provider, "Main");
        assert!(
            store
                .fall_back(at(id), "Echo", ("Spare", None, None), "Stale")
                .is_err()
        );
        assert_eq!(store.fallback_notes(id)?.len(), 1);
        store.write(|db| {
            db.execute(
                "INSERT INTO messages(thread,role,body) VALUES(?1,'user','more'),(?1,'error','out')",
                [next],
            )?;
            Ok(())
        })?;
        assert_eq!(
            store.sidebar()?.threads.get(&id).and_then(|f| f.continued),
            None
        );
        let last = store.fall_back(at(next), "Main", ("Spare", None, None), "Main is out.")?;
        assert_eq!(last, id);
        assert_eq!(store.snapshot()?.threads.len(), 1);
        assert_eq!(store.goal(id)?, goal);
        assert_eq!(store.messages(id)?.len(), 4);
        let notes = store.fallback_notes(last)?;
        let bodies: Vec<_> = notes.iter().map(|n| n.body.as_str()).collect();
        assert_eq!(bodies, ["Echo is out.", "Main is out."]);
        let ids: Vec<i64> = store.messages(last)?.iter().map(|m| m.id).collect();
        assert!(notes.iter().all(|n| ids.contains(&n.after)));
        // A running thread never moves.
        store.write(|db| {
            db.execute("UPDATE threads SET status='running' WHERE id=?", [last])?;
            Ok(())
        })?;
        assert!(
            store
                .fall_back(at(last), "Spare", ("Main", None, None), "No")
                .is_err()
        );
        Ok(())
    }
}
