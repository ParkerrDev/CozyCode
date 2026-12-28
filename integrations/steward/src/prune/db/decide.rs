//! What the person decides, and what agents say: approvals, denials, keeps,
//! exclusions and notes. Every decision is also appended to `decision`.

use super::{Db, DbError, Proposal, Status, int};
use rusqlite::params;

/// The longest note kept, in characters.
pub const MAX_NOTE: usize = 4_000;

/// Who decided, and when.
#[derive(Debug, Clone, Copy)]
pub struct By<'a> {
    /// `cli` or `panel`, or for notes `agent:<name>`.
    pub who: &'a str,
    pub now: i64,
}

impl Db {
    /// Appends one decision to the history.
    ///
    /// # Errors
    /// When the database cannot be written.
    pub fn record(
        &self,
        proposal: &Proposal,
        decision: &str,
        by: By<'_>,
        detail: &str,
    ) -> Result<(), DbError> {
        let what = (
            proposal.id.as_str(),
            proposal.source.as_str(),
            proposal.kind.as_str(),
            proposal.bytes_now,
        );
        self.record_raw(what, decision, by, detail)
    }

    /// Appends one decision about `(id, source, kind, bytes)`.
    ///
    /// # Errors
    /// When the database cannot be written.
    pub fn record_raw(
        &self,
        (id, source, kind, bytes): (&str, &str, &str, u64),
        decision: &str,
        by: By<'_>,
        detail: &str,
    ) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT INTO decision (at, proposal, source, kind, decision, by, bytes, detail)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                by.now,
                id,
                source,
                kind,
                decision,
                by.who,
                int(bytes),
                detail
            ],
        )?;
        Ok(())
    }

    fn decided(&self, id: &str, status: Status, by: By<'_>) -> Result<(), DbError> {
        self.conn.execute(
            "UPDATE proposal SET status = ?2, decided_by = ?3, decided_at = ?4,
               bytes_then = bytes_now, returned = NULL WHERE id = ?1",
            params![id, status.as_str(), by.who, by.now],
        )?;
        Ok(())
    }

    fn check_keys(proposal: &Proposal, keys: &[String]) -> Result<(), DbError> {
        for key in keys {
            if !proposal.candidate.items.iter().any(|item| item.key == *key) {
                return Err(DbError::NoItem(key.clone(), proposal.id.clone()));
            }
        }
        Ok(())
    }

    /// The person approves `id`, leaving out the items `exclude` names.
    ///
    /// # Errors
    /// When there is no such proposal or item, it is not open, denied,
    /// partly applied or failed, or every item would be left out.
    pub fn approve(&self, id: &str, exclude: &[String], by: By<'_>) -> Result<Proposal, DbError> {
        let proposal = self.get(id)?;
        if !matches!(
            proposal.status,
            Status::Open | Status::Denied | Status::Partial | Status::Failed
        ) {
            return Err(DbError::State {
                id: id.to_owned(),
                status: proposal.status,
                why: "only an open, denied, partial or failed proposal can be approved",
            });
        }
        Self::check_keys(&proposal, exclude)?;
        let mut left = proposal.excluded.clone();
        left.extend(exclude.iter().cloned());
        if proposal
            .candidate
            .items
            .iter()
            .all(|item| left.contains(&item.key))
        {
            return Err(DbError::State {
                id: id.to_owned(),
                status: proposal.status,
                why: "every item is left out, so there is nothing to approve",
            });
        }
        for key in exclude {
            self.exclude_key(id, key, by.now)?;
        }
        self.decided(id, Status::Approved, by)?;
        self.record(&proposal, "approve", by, &exclude.join(" "))?;
        self.get(id)
    }

    /// The person denies `id`, with an optional note.
    ///
    /// # Errors
    /// When there is no such proposal, or it is not open or approved.
    pub fn deny(&self, id: &str, note: Option<&str>, by: By<'_>) -> Result<Proposal, DbError> {
        let proposal = self.get(id)?;
        if !matches!(proposal.status, Status::Open | Status::Approved) {
            return Err(DbError::State {
                id: id.to_owned(),
                status: proposal.status,
                why: "only an open or approved proposal can be denied",
            });
        }
        self.decided(id, Status::Denied, by)?;
        self.record(&proposal, "deny", by, note.unwrap_or_default())?;
        if let Some(text) = note.filter(|text| !text.trim().is_empty()) {
            self.note(id, text, None, by)?;
        }
        self.get(id)
    }

    /// The person keeps `id` for good: it is never offered again.
    ///
    /// # Errors
    /// When there is no such proposal.
    pub fn keep(&self, id: &str, by: By<'_>) -> Result<Proposal, DbError> {
        let proposal = self.get(id)?;
        self.decided(id, Status::Kept, by)?;
        self.add_keep_rule("id", id, by.now)?;
        self.record(&proposal, "keep", by, "")?;
        self.get(id)
    }

    /// The person keeps every path `pattern` covers, for good.
    ///
    /// # Errors
    /// When the pattern is empty or the database cannot be written.
    pub fn keep_path(&self, pattern: &str, by: By<'_>) -> Result<(), DbError> {
        let pattern = pattern.trim().trim_end_matches('/');
        if pattern.is_empty() {
            return Err(DbError::Unknown("an empty pattern".to_owned()));
        }
        self.add_keep_rule("path", pattern, by.now)?;
        self.record_raw(("", "", "path", 0), "keep-path", by, pattern)
    }

    fn add_keep_rule(&self, kind: &str, pattern: &str, now: i64) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT OR IGNORE INTO keep_rule (kind, pattern, at) VALUES (?1, ?2, ?3)",
            params![kind, pattern, now],
        )?;
        Ok(())
    }

    fn exclude_key(&self, id: &str, key: &str, now: i64) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT OR IGNORE INTO exclusion (proposal, item, at) VALUES (?1, ?2, ?3)",
            params![id, key, now],
        )?;
        Ok(())
    }

    /// The person leaves item `key` out of `id` (nit-picks), or with
    /// `excluded` false puts it back in.
    ///
    /// # Errors
    /// When there is no such proposal or item, or it was applied already.
    pub fn set_excluded(
        &self,
        id: &str,
        key: &str,
        excluded: bool,
        by: By<'_>,
    ) -> Result<Proposal, DbError> {
        let proposal = self.get(id)?;
        if proposal.status == Status::Applied {
            return Err(DbError::State {
                id: id.to_owned(),
                status: proposal.status,
                why: "it was applied already",
            });
        }
        Self::check_keys(&proposal, &[key.to_owned()])?;
        if excluded {
            self.exclude_key(id, key, by.now)?;
        } else {
            self.conn.execute(
                "DELETE FROM exclusion WHERE proposal = ?1 AND item = ?2",
                params![id, key],
            )?;
        }
        let what = if excluded { "exclude" } else { "include" };
        self.record(&proposal, what, by, key)?;
        self.get(id)
    }

    /// A note on `id`, from the person or (author `agent:<name>`) an agent,
    /// with a priority from 1 to 5 if an agent gives one.
    ///
    /// # Errors
    /// When there is no such proposal, the note is empty, or the priority is
    /// out of range.
    pub fn note(
        &self,
        id: &str,
        text: &str,
        priority: Option<u8>,
        by: By<'_>,
    ) -> Result<i64, DbError> {
        self.get(id)?;
        let text: String = text.trim().chars().take(MAX_NOTE).collect();
        if text.is_empty() {
            return Err(DbError::Unknown("an empty note".to_owned()));
        }
        if priority.is_some_and(|p| !(1..=5).contains(&p)) {
            return Err(DbError::Unknown("a priority outside 1 to 5".to_owned()));
        }
        let agent = by.who.starts_with("agent:");
        self.conn.execute(
            "INSERT INTO note (proposal, author, agent, text, priority, at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, by.who, agent, text, priority, by.now],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Stores what applying `id` did, and its new status.
    ///
    /// # Errors
    /// When there is no such proposal or the database cannot be written.
    pub fn finish(
        &self,
        id: &str,
        status: Status,
        outcome: &serde_json::Value,
        by: By<'_>,
    ) -> Result<(), DbError> {
        let proposal = self.get(id)?;
        self.conn.execute(
            "UPDATE proposal SET status = ?2, outcome = ?3 WHERE id = ?1",
            params![id, status.as_str(), serde_json::to_string(outcome)?],
        )?;
        let decision = if status == Status::Open {
            "undo"
        } else {
            "apply"
        };
        self.record(&proposal, decision, by, status.as_str())
    }
}
