//! Storing what a scan found: new proposals, ones seen again, ones gone,
//! and the rules for denied and kept ones.

use super::{DAY, DENY_RETURN_DAYS, Db, DbError, Status, Upserted, int, uint};
use reclaim::{Candidate, Evidence};
use rusqlite::{OptionalExtension as _, Transaction, params};
use std::collections::BTreeSet;
use std::path::Path;

/// Whether a keep pattern covers `path`: a plain path covers itself and
/// everything inside it; a glob (`*`, `?`) must match the path or one of the
/// folders it is in, whole.
#[must_use]
pub fn matches_keep(pattern: &str, path: &Path) -> bool {
    let pattern = pattern.trim().trim_end_matches('/');
    if pattern.is_empty() {
        return false;
    }
    if !pattern.contains(['*', '?']) {
        return path.starts_with(pattern);
    }
    path.ancestors()
        .take(64)
        .any(|folder| reclaim::guard::glob(pattern, &folder.to_string_lossy()))
}

/// What the keep rules leave of a candidate: `None` when they take it whole.
fn after_keep(mut candidate: Candidate, ids: &[String], paths: &[String]) -> Option<Candidate> {
    if ids.contains(&candidate.id) {
        return None;
    }
    let before = candidate.items.len();
    candidate.items.retain(|item| {
        item.action
            .path()
            .is_none_or(|path| !paths.iter().any(|pattern| matches_keep(pattern, path)))
    });
    if candidate.items.is_empty() && before > 0 {
        return None;
    }
    if candidate.items.len() != before {
        candidate.bytes = candidate.item_bytes();
    }
    Some(candidate)
}

/// What is stored of a proposal that decides what a rescan does with it.
struct Known {
    status: Status,
    bytes_then: u64,
    decided_at: Option<i64>,
    returned: Option<String>,
}

fn known(tx: &Transaction<'_>, id: &str) -> Result<Option<Known>, DbError> {
    let row = tx
        .query_row(
            "SELECT status, bytes_then, decided_at, returned FROM proposal WHERE id = ?1",
            params![id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            },
        )
        .optional()?;
    Ok(row.map(|(status, bytes, decided_at, returned)| Known {
        status: Status::parse(&status).unwrap_or(Status::Gone),
        bytes_then: uint(bytes),
        decided_at,
        returned,
    }))
}

/// Why a denied proposal is offered again, if it is: it grew by more than
/// half, or [`DENY_RETURN_DAYS`] have passed.
#[must_use]
pub fn return_reason(bytes_then: u64, bytes_now: u64, decided_at: i64, now: i64) -> Option<String> {
    let grew = u128::from(bytes_now).saturating_mul(2) > u128::from(bytes_then).saturating_mul(3);
    if grew && bytes_now > bytes_then {
        return Some(format!(
            "Offered again: it grew from {} to {} since you denied it",
            sweep::human(bytes_then),
            sweep::human(bytes_now)
        ));
    }
    let days = now.saturating_sub(decided_at) / DAY;
    (days >= DENY_RETURN_DAYS)
        .then(|| format!("Offered again: {days} days have passed since you denied it"))
}

/// The candidate as stored, with the reason it came back first in its
/// evidence.
fn stored(candidate: &Candidate, returned: Option<&str>, now: i64) -> Result<String, DbError> {
    let mut candidate = candidate.clone();
    if let Some(reason) = returned {
        candidate.evidence.insert(0, Evidence::at(reason, now));
    }
    Ok(serde_json::to_string(&candidate)?)
}

fn insert(tx: &Transaction<'_>, candidate: &Candidate, now: i64) -> Result<(), DbError> {
    tx.execute(
        "INSERT INTO proposal (id, source, kind, status, candidate, first_seen, last_seen,
           bytes_then, bytes_now) VALUES (?1, ?2, ?3, 'open', ?4, ?5, ?5, ?6, ?6)",
        params![
            candidate.id,
            candidate.source,
            candidate.kind.as_str(),
            stored(candidate, None, now)?,
            now,
            int(candidate.bytes)
        ],
    )?;
    Ok(())
}

/// Seen again, still as it was: the time, the bytes, and (unless it is
/// approved, whose candidate is what the person approved) the candidate.
fn touch(
    tx: &Transaction<'_>,
    candidate: &Candidate,
    known: &Known,
    now: i64,
) -> Result<(), DbError> {
    let keep_candidate = known.status == Status::Approved;
    let text = stored(candidate, known.returned.as_deref(), now)?;
    tx.execute(
        "UPDATE proposal SET last_seen = ?2, bytes_now = ?3,
           candidate = CASE WHEN ?4 THEN candidate ELSE ?5 END WHERE id = ?1",
        params![
            candidate.id,
            now,
            int(candidate.bytes),
            keep_candidate,
            text
        ],
    )?;
    Ok(())
}

/// Open again: a denied one that returned, or one that was gone or applied
/// and is found once more.
fn reopen(
    tx: &Transaction<'_>,
    candidate: &Candidate,
    returned: Option<&str>,
    now: i64,
) -> Result<(), DbError> {
    tx.execute(
        "UPDATE proposal SET status = 'open', candidate = ?2, last_seen = ?3,
           bytes_then = ?4, bytes_now = ?4, returned = ?5, outcome = NULL WHERE id = ?1",
        params![
            candidate.id,
            stored(candidate, returned, now)?,
            now,
            int(candidate.bytes),
            returned
        ],
    )?;
    Ok(())
}

fn one(
    tx: &Transaction<'_>,
    candidate: &Candidate,
    now: i64,
    done: &mut Upserted,
) -> Result<(), DbError> {
    let Some(known) = known(tx, &candidate.id)? else {
        insert(tx, candidate, now)?;
        done.new = done.new.saturating_add(1);
        return Ok(());
    };
    match known.status {
        Status::Kept => {
            touch(tx, candidate, &known, now)?;
            done.held = done.held.saturating_add(1);
        }
        Status::Denied => {
            let at = known.decided_at.unwrap_or(now);
            if let Some(reason) = return_reason(known.bytes_then, candidate.bytes, at, now) {
                reopen(tx, candidate, Some(&reason), now)?;
                done.returned = done.returned.saturating_add(1);
            } else {
                touch(tx, candidate, &known, now)?;
                done.held = done.held.saturating_add(1);
            }
        }
        Status::Open | Status::Approved => {
            touch(tx, candidate, &known, now)?;
            done.updated = done.updated.saturating_add(1);
        }
        Status::Gone | Status::Applied | Status::Partial | Status::Failed => {
            reopen(tx, candidate, None, now)?;
            done.new = done.new.saturating_add(1);
        }
    }
    Ok(())
}

/// The open and approved proposals of `source` not in `seen` become gone.
fn mark_gone(tx: &Transaction<'_>, source: &str, seen: &BTreeSet<String>) -> Result<u64, DbError> {
    let ids: Vec<String> = {
        let mut statement = tx.prepare(
            "SELECT id FROM proposal WHERE source = ?1 AND status IN ('open', 'approved')",
        )?;
        let rows = statement.query_map(params![source], |row| row.get(0))?;
        rows.collect::<Result<_, _>>()?
    };
    let mut gone = 0_u64;
    for id in ids.iter().filter(|id| !seen.contains(*id)) {
        tx.execute(
            "UPDATE proposal SET status = 'gone', bytes_now = 0 WHERE id = ?1",
            params![id],
        )?;
        gone = gone.saturating_add(1);
    }
    Ok(gone)
}

impl Db {
    /// Stores what a full scan of `source` found. What it no longer finds
    /// is gone; a denied one stays denied unless it grew by more than half
    /// or [`DENY_RETURN_DAYS`] passed; a kept one never returns; the keep
    /// rules take out what they cover.
    ///
    /// # Errors
    /// When the database cannot be written.
    pub fn upsert(
        &mut self,
        source: &str,
        found: Vec<Candidate>,
        now: i64,
    ) -> Result<Upserted, DbError> {
        self.store(Some(source), found, now)
    }

    /// Stores `found` without marking anything gone: what an agent
    /// suggests, and the leftovers found after a removal.
    ///
    /// # Errors
    /// When the database cannot be written.
    pub fn add(&mut self, found: Vec<Candidate>, now: i64) -> Result<Upserted, DbError> {
        self.store(None, found, now)
    }

    fn store(
        &mut self,
        source: Option<&str>,
        found: Vec<Candidate>,
        now: i64,
    ) -> Result<Upserted, DbError> {
        let (ids, paths) = self.keep_patterns()?;
        let tx = self.conn.transaction()?;
        let mut done = Upserted::default();
        let mut seen = BTreeSet::new();
        for candidate in found {
            let Some(candidate) = after_keep(candidate, &ids, &paths) else {
                done.kept_out = done.kept_out.saturating_add(1);
                continue;
            };
            if !seen.insert(candidate.id.clone()) {
                continue;
            }
            one(&tx, &candidate, now, &mut done)?;
        }
        if let Some(source) = source {
            done.gone = mark_gone(&tx, source, &seen)?;
        }
        tx.commit()?;
        Ok(done)
    }

    /// The keep rules, split into candidate ids and path patterns.
    ///
    /// # Errors
    /// When the database cannot be read.
    pub fn keep_patterns(&self) -> Result<(Vec<String>, Vec<String>), DbError> {
        let rules = self.keep_rules()?;
        let (ids, paths): (Vec<_>, Vec<_>) = rules.into_iter().partition(|rule| rule.kind == "id");
        Ok((
            ids.into_iter().map(|rule| rule.pattern).collect(),
            paths.into_iter().map(|rule| rule.pattern).collect(),
        ))
    }
}
