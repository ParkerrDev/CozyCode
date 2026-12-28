//! A running turn owns its original profile. The selection on the thread
//! belongs to the next send. Only an explicit interruption can bring it forward.
use crate::{DeliveryTarget, DraftFile, Result, Store, Target, check};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

/// Continue a stopped request without replaying the user's commands.
pub const CONTINUE_SELECTION: &str =
    "Continue the interrupted request. Check what was already done before taking further action.";

#[derive(Clone, Copy)]
pub enum Selection<'a> {
    Provider(i64, &'a str, &'a str, Option<&'a str>, Option<&'a str>),
    Restore(i64, &'a str, &'a QueuedSelection),
    Model(Target, &'a str, Option<&'a str>, Option<&'a str>),
    Speed(Target, &'a str, bool),
}

#[derive(Clone, Debug)]
pub struct SelectionChange {
    pub id: i64,
    pub provider: String,
    pub queued: Option<QueuedSelection>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct QueuedSelection {
    pub turn: String,
    pub before: DeliveryTarget,
    pub after: DeliveryTarget,
    #[serde(default)]
    pub original: OriginalSelection,
}

/// The settings to restore when returning to the running account.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct OriginalSelection {
    pub provider: String,
    model: Option<String>,
    effort: Option<String>,
    fast: bool,
}

impl Selection<'_> {
    fn validate(&self, store: &Store) -> Result<(Option<i64>, String)> {
        let (id, provider) = match *self {
            Self::Provider(id, _, p, model, effort) => {
                store.validate_switch(p, model, effort)?;
                (Some(id), p)
            }
            Self::Restore(id, _, pick) => {
                let old = &pick.original;
                store.validate_switch(
                    &old.provider,
                    old.model.as_deref(),
                    old.effort.as_deref(),
                )?;
                if old.fast {
                    store.profile(&old.provider)?.apply_speed()?;
                }
                (Some(id), old.provider.as_str())
            }
            Self::Model(target, p, model, effort) => {
                store.validate_switch(p, model, effort)?;
                (target.thread, p)
            }
            Self::Speed(target, p, fast) => {
                let mut profile = store.profile(p)?;
                if fast {
                    profile.apply_speed()?;
                }
                (target.thread, p)
            }
        };
        Ok((id, provider.into()))
    }

    fn apply(self, db: &Connection) -> Result<i64> {
        match self {
            Self::Provider(id, expected, p, model, effort) => {
                Store::switch_in(db, id, expected, p, (model, effort))?;
                Ok(id)
            }
            Self::Restore(id, expected, pick) => {
                let old = &pick.original;
                let model = (old.model.as_deref(), old.effort.as_deref());
                Store::switch_in(db, id, expected, &old.provider, model)?;
                if old.fast {
                    db.execute(
                        "INSERT INTO thread_speed(thread,tier) VALUES(?,?)",
                        params![id, super::FAST_TIER],
                    )?;
                }
                Ok(id)
            }
            Self::Model(target, p, model, effort) => {
                let id = super::account(db, target, p)?;
                super::write_model(db, id, model)?;
                if let Some(level) = effort {
                    db.execute(
                        "INSERT INTO thread_effort(thread,level) VALUES(?,?)",
                        params![id, level],
                    )?;
                }
                Ok(id)
            }
            Self::Speed(target, p, fast) => {
                let id = super::account(db, target, p)?;
                db.execute("DELETE FROM thread_speed WHERE thread=?", [id])?;
                if fast {
                    db.execute(
                        "INSERT INTO thread_speed(thread,tier) VALUES(?,?)",
                        params![id, super::FAST_TIER],
                    )?;
                }
                Ok(id)
            }
        }
    }
}

impl Store {
    /// Capture both destinations under the same lock as the user's change.
    /// # Errors
    /// Rejects an invalid selection or a stale account.
    pub fn choose_next(&self, selection: Selection<'_>) -> Result<SelectionChange> {
        let (thread, provider) = selection.validate(self)?;
        self.write(|db| {
            let active = thread.map(|id| Self::inspect_in(db, id)).transpose()?;
            let prior = if let Some(active) = active
                && let Some(turn) = active.turn
            {
                let old = Self::stored_thread(db, active.thread)?;
                let original = OriginalSelection {
                    provider: old.provider,
                    model: old.model,
                    effort: old.effort,
                    fast: old.fast,
                };
                Some((turn, self.delivery_in(db, active.thread, None)?, original))
            } else {
                None
            };
            if let Selection::Restore(_, _, pick) = selection {
                check(
                    prior.as_ref().is_some_and(|(turn, before, _)| {
                        *turn == pick.turn && *before == pick.after
                    }),
                    "The queued selection changed. Choose the provider again.",
                )?;
            }
            let id = selection.apply(db)?;
            let queued = if let Some((turn, before, original)) = prior {
                let after = self.delivery_in(db, id, Some(&provider))?;
                if let Selection::Restore(_, _, pick) = selection {
                    pick.before.verify(&after)?;
                }
                Some(QueuedSelection {
                    turn,
                    before,
                    after,
                    original,
                })
            } else {
                None
            };
            Ok(SelectionChange {
                id,
                provider,
                queued,
            })
        })
    }

    /// Stop only the turn shown beside the new selection. A goal paused by
    /// this stop may continue, but an already paused goal must stay paused.
    /// # Errors
    /// Rejects stale settings, a different turn or an earlier stop.
    pub fn interrupt_for_selection(
        &self,
        id: i64,
        pick: &QueuedSelection,
    ) -> Result<Option<crate::goal::Goal>> {
        self.write(|db| {
            crate::away::stays_there(db, id)?;
            check(pick.before != pick.after, "The selection has not changed")?;
            pick.after.verify(&self.delivery_in(db, id, None)?)?;
            let changed = db.execute(
                "UPDATE live_turns SET stopping=1,openair_stop=0
                 WHERE thread=?1 AND turn=?2 AND stopping=0
                 AND EXISTS(SELECT 1 FROM reply_turns WHERE thread=?1 AND turn=?2
                    AND prompt=(SELECT max(id) FROM current_messages WHERE thread=?1))",
                params![id, pick.turn],
            )?;
            check(changed == 1, "That turn has already ended or is stopping")?;
            Ok(crate::goal::find(db, id)?.filter(|goal| goal.state == crate::goal::State::Active))
        })
    }

    /// Recover the interrupted request's attachments for one continuation.
    /// # Errors
    /// Refuses a completed turn, new prompt, changed destination or replaced goal.
    pub fn continue_selection(
        &self,
        id: i64,
        pick: &QueuedSelection,
        goal: Option<&crate::goal::Goal>,
    ) -> Result<(Vec<DraftFile>, SelectionResume)> {
        let mut db = self.db()?;
        let tx = db.transaction()?;
        pick.after.verify(&self.delivery_in(&tx, id, None)?)?;
        let resume = SelectionResume {
            turn: pick.turn.clone(),
            goal: goal.map(|g| (g.begun, g.wanted.clone(), g.turns.saturating_add(1))),
        };
        let prompt = resume.check(&tx, id)?;
        Ok((DraftFile::retry(&tx, prompt)?, resume))
    }
}

/// Recheck the stopped request when the worker accepts the continuation.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SelectionResume {
    turn: String,
    goal: Option<(i64, String, u32)>,
}

impl SelectionResume {
    fn check(&self, db: &Connection, id: i64) -> Result<i64> {
        let prompt: Option<i64> = db
            .query_row(
                "SELECT r.prompt FROM reply_turns r JOIN threads t ON t.id=r.thread
                 WHERE r.thread=?1 AND r.turn=?2 AND t.status='stopped'
                 AND r.reply=(SELECT max(id) FROM current_messages WHERE thread=?1)",
                params![id, self.turn],
                |r| r.get(0),
            )
            .optional()?;
        let current = crate::goal::find(db, id)?;
        let same = match (&self.goal, current) {
            (Some((begun, wanted, turns)), Some(g)) => {
                g.begun == *begun
                    && g.wanted == *wanted
                    && g.turns == *turns
                    && (g.state == crate::goal::State::Active || g.stopped())
            }
            (None, goal) => goal.is_none_or(|g| g.state != crate::goal::State::Active),
            _ => false,
        };
        check(same, "The goal changed. Review it before continuing.")?;
        prompt.ok_or_else(|| {
            crate::Error::Invalid("The turn changed. No continuation was sent.".into())
        })
    }

    pub(crate) fn accept(&self, db: &Connection, id: i64) -> Result<()> {
        self.check(db, id)?;
        if self.goal.is_some() {
            db.execute(
                "UPDATE goals SET state='active',note='',ended=NULL,due=unixepoch()+10
                 WHERE thread=?",
                [id],
            )?;
        }
        Ok(())
    }
}
