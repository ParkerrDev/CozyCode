//! The keep rules, the decision history, per-source settings, the last scan
//! of each source, the cached summaries and the counts a panel shows.

use super::{Db, DbError, Decision, KeepRule, MAX_ROWS, Note, ScanRecord, int, uint};
use rusqlite::{OptionalExtension as _, params};
use serde::Serialize;

/// Proposals and bytes in one group: a status, a kind or a source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Count {
    pub name: String,
    pub proposals: u64,
    pub bytes: u64,
}

/// Counts per status, per kind and per source.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub status: Vec<Count>,
    /// Open proposals only.
    pub kind: Vec<Count>,
    /// Open proposals only.
    pub source: Vec<Count>,
}

/// A cached summary.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Summary {
    pub name: String,
    pub at: i64,
    pub data: serde_json::Value,
}

impl Db {
    /// Every keep rule, oldest first.
    ///
    /// # Errors
    /// When the database cannot be read.
    pub fn keep_rules(&self) -> Result<Vec<KeepRule>, DbError> {
        let mut statement = self
            .conn
            .prepare_cached("SELECT id, kind, pattern, at FROM keep_rule ORDER BY id LIMIT ?1")?;
        let rows = statement.query_map(params![int(MAX_ROWS as u64)], |row| {
            Ok(KeepRule {
                id: row.get(0)?,
                kind: row.get(1)?,
                pattern: row.get(2)?,
                at: row.get(3)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The notes on `id`, oldest first.
    ///
    /// # Errors
    /// When the database cannot be read.
    pub fn notes(&self, id: &str) -> Result<Vec<Note>, DbError> {
        let mut statement = self.conn.prepare_cached(
            "SELECT id, proposal, author, agent, text, priority, at FROM note
             WHERE proposal = ?1 ORDER BY id LIMIT ?2",
        )?;
        let rows = statement.query_map(params![id, int(MAX_ROWS as u64)], |row| {
            Ok(Note {
                id: row.get(0)?,
                proposal: row.get(1)?,
                author: row.get(2)?,
                agent: row.get(3)?,
                text: row.get(4)?,
                priority: row
                    .get::<_, Option<i64>>(5)?
                    .and_then(|p| u8::try_from(p).ok()),
                at: row.get(6)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Decisions, the newest first, `limit` of them after `offset`.
    ///
    /// # Errors
    /// When the database cannot be read.
    pub fn decisions(&self, offset: usize, limit: usize) -> Result<Vec<Decision>, DbError> {
        self.decisions_where(None, 0, offset, limit)
    }

    /// The decisions on `(source, kind)` since `since`, the newest first.
    ///
    /// # Errors
    /// When the database cannot be read.
    pub fn decisions_for(
        &self,
        source: &str,
        kind: &str,
        since: i64,
        limit: usize,
    ) -> Result<Vec<Decision>, DbError> {
        self.decisions_where(Some((source, kind)), since, 0, limit)
    }

    fn decisions_where(
        &self,
        on: Option<(&str, &str)>,
        since: i64,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<Decision>, DbError> {
        let mut statement = self.conn.prepare_cached(
            "SELECT id, at, proposal, source, kind, decision, by, bytes, detail FROM decision
             WHERE (?1 IS NULL OR (source = ?1 AND kind = ?2)) AND at >= ?3
             ORDER BY id DESC LIMIT ?4 OFFSET ?5",
        )?;
        let (source, kind) = on.unzip();
        let rows = statement.query_map(
            params![
                source,
                kind,
                since,
                int(limit.min(MAX_ROWS) as u64),
                int(offset as u64)
            ],
            |row| {
                Ok(Decision {
                    id: row.get(0)?,
                    at: row.get(1)?,
                    proposal: row.get(2)?,
                    source: row.get(3)?,
                    kind: row.get(4)?,
                    decision: row.get(5)?,
                    by: row.get(6)?,
                    bytes: uint(row.get(7)?),
                    detail: row.get(8)?,
                })
            },
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Every `(source, kind)` the person has decided on.
    ///
    /// # Errors
    /// When the database cannot be read.
    pub fn decided_pairs(&self) -> Result<Vec<(String, String)>, DbError> {
        let mut statement = self.conn.prepare_cached(
            "SELECT DISTINCT source, kind FROM decision
             WHERE decision IN ('approve', 'deny', 'undo') ORDER BY 1, 2 LIMIT ?1",
        )?;
        let rows = statement.query_map(params![int(MAX_ROWS as u64)], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The setting `key` of `source`.
    ///
    /// # Errors
    /// When the database cannot be read.
    pub fn setting(&self, source: &str, key: &str) -> Result<Option<String>, DbError> {
        Ok(self
            .conn
            .query_row(
                "SELECT value FROM setting WHERE source = ?1 AND key = ?2",
                params![source, key],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Sets `key` of `source`.
    ///
    /// # Errors
    /// When the database cannot be written.
    pub fn set_setting(&self, source: &str, key: &str, value: &str) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT INTO setting (source, key, value) VALUES (?1, ?2, ?3)
             ON CONFLICT (source, key) DO UPDATE SET value = excluded.value",
            params![source, key, value],
        )?;
        Ok(())
    }

    /// Records the last scan of a source.
    ///
    /// # Errors
    /// When the database cannot be written.
    pub fn record_scan(&self, scan: &ScanRecord) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT OR REPLACE INTO scan (source, at, took_ms, budget_ms, over_budget,
               candidates, bytes, refused, notes, error)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                scan.source,
                scan.at,
                int(scan.took_ms),
                int(scan.budget_ms),
                scan.over_budget,
                int(scan.candidates),
                int(scan.bytes),
                int(scan.refused),
                serde_json::to_string(&scan.notes)?,
                scan.error
            ],
        )?;
        Ok(())
    }

    /// The last scan of every source, by name.
    ///
    /// # Errors
    /// When the database cannot be read.
    pub fn scans(&self) -> Result<Vec<ScanRecord>, DbError> {
        let mut statement = self.conn.prepare_cached(
            "SELECT source, at, took_ms, budget_ms, over_budget, candidates, bytes, refused,
               notes, error FROM scan ORDER BY source LIMIT ?1",
        )?;
        let rows = statement.query_map(params![int(MAX_ROWS as u64)], |row| {
            let notes: String = row.get(8)?;
            Ok(ScanRecord {
                source: row.get(0)?,
                at: row.get(1)?,
                took_ms: uint(row.get(2)?),
                budget_ms: uint(row.get(3)?),
                over_budget: row.get(4)?,
                candidates: uint(row.get(5)?),
                bytes: uint(row.get(6)?),
                refused: uint(row.get(7)?),
                notes: serde_json::from_str(&notes).unwrap_or_default(),
                error: row.get(9)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Caches the summary `name` (`disk`, `agents`, `skills`, `memory`).
    ///
    /// # Errors
    /// When the database cannot be written.
    pub fn set_summary(
        &self,
        name: &str,
        data: &serde_json::Value,
        now: i64,
    ) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT OR REPLACE INTO summary (name, at, json) VALUES (?1, ?2, ?3)",
            params![name, now, serde_json::to_string(data)?],
        )?;
        Ok(())
    }

    /// The cached summary `name`, if there is one.
    ///
    /// # Errors
    /// When the database cannot be read.
    pub fn summary(&self, name: &str) -> Result<Option<serde_json::Value>, DbError> {
        Ok(self
            .summaries()?
            .into_iter()
            .find(|summary| summary.name == name)
            .map(|summary| summary.data))
    }

    /// Every cached summary, by name.
    ///
    /// # Errors
    /// When the database cannot be read.
    pub fn summaries(&self) -> Result<Vec<Summary>, DbError> {
        let mut statement = self
            .conn
            .prepare_cached("SELECT name, at, json FROM summary ORDER BY name LIMIT 64")?;
        let rows = statement.query_map([], |row| {
            let text: String = row.get(2)?;
            Ok(Summary {
                name: row.get(0)?,
                at: row.get(1)?,
                data: serde_json::from_str(&text).unwrap_or(serde_json::Value::Null),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    fn grouped(&self, column: &str, open_only: bool) -> Result<Vec<Count>, DbError> {
        let sql = format!(
            "SELECT {column}, COUNT(*), SUM(bytes_now) FROM proposal
             WHERE (?1 = 0 OR status = 'open') GROUP BY {column} ORDER BY 3 DESC LIMIT 1000"
        );
        let mut statement = self.conn.prepare(&sql)?;
        let rows = statement.query_map(params![open_only], |row| {
            Ok(Count {
                name: row.get(0)?,
                proposals: uint(row.get(1)?),
                bytes: uint(row.get::<_, Option<i64>>(2)?.unwrap_or(0)),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Counts and bytes per status, and of open proposals per kind and per
    /// source.
    ///
    /// # Errors
    /// When the database cannot be read.
    pub fn counts(&self) -> Result<Counts, DbError> {
        Ok(Counts {
            status: self.grouped("status", false)?,
            kind: self.grouped("kind", true)?,
            source: self.grouped("source", true)?,
        })
    }

    /// The bytes of every open proposal together.
    ///
    /// # Errors
    /// When the database cannot be read.
    pub fn open_bytes(&self) -> Result<u64, DbError> {
        let bytes: Option<i64> = self.conn.query_row(
            "SELECT SUM(bytes_now) FROM proposal WHERE status = 'open'",
            [],
            |row| row.get(0),
        )?;
        Ok(uint(bytes.unwrap_or(0)))
    }
}
