//! `prune.db`: the proposals, and everything the person said about them.
//!
//! Its own file beside `steward.db`: the daemon is the one writer of that
//! one, and prune never writes there. The tables:
//!
//! - `proposal`: one per candidate id, with the candidate as JSON, its
//!   status, when it was first and last seen, its bytes then and now, and who
//!   decided and when.
//! - `exclusion`: items the person left out of a proposal.
//! - `note`: notes from the person and from agents, marked by author.
//! - `keep_rule`: paths (globs) and candidate ids kept for good.
//! - `decision`: every decision, appended and never changed, for learning.
//! - `setting`: per-source settings, such as when learning was reset.
//! - `scan`: the last scan of each source.
//! - `summary`: the latest disk, agents, skills and memory summaries, as
//!   JSON, so the panel never has to scan.

use reclaim::Candidate;
use rusqlite::{Connection, OptionalExtension as _, params};
use serde::Serialize;
use std::path::Path;

/// The most rows one listing returns.
pub const MAX_ROWS: usize = 10_000;
/// A denied proposal is offered again after this many days.
pub const DENY_RETURN_DAYS: i64 = 90;
/// Seconds in a day.
const DAY: i64 = 86_400;

/// Why the database could not be used.
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("prune.db: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("prune.db: a stored candidate is not valid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}: cannot create its folder: {1}")]
    Folder(std::path::PathBuf, std::io::Error),
    #[error("{0}: cannot make it private: {1}")]
    Private(std::path::PathBuf, std::io::Error),
    #[error("no proposal {0}")]
    Unknown(String),
    #[error("{id} is {status}: {why}")]
    State {
        id: String,
        status: Status,
        why: &'static str,
    },
    #[error("{0} is not an item of {1}")]
    NoItem(String, String),
}

/// Where a proposal stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Open,
    Approved,
    Denied,
    Kept,
    Applied,
    Partial,
    Failed,
    Gone,
}

impl Status {
    /// Every status, in the order a panel lists them.
    pub const ALL: [Self; 8] = [
        Self::Open,
        Self::Approved,
        Self::Denied,
        Self::Kept,
        Self::Applied,
        Self::Partial,
        Self::Failed,
        Self::Gone,
    ];

    /// Its name in the database and in JSON.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Approved => "approved",
            Self::Denied => "denied",
            Self::Kept => "kept",
            Self::Applied => "applied",
            Self::Partial => "partial",
            Self::Failed => "failed",
            Self::Gone => "gone",
        }
    }

    /// The status with this name.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|status| status.as_str() == text)
    }
}

impl std::fmt::Display for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One proposal, as stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Proposal {
    pub id: String,
    pub source: String,
    pub kind: String,
    pub status: Status,
    pub candidate: Candidate,
    pub first_seen: i64,
    pub last_seen: i64,
    /// Bytes when it was first offered, or when the person last decided.
    pub bytes_then: u64,
    /// Bytes at the last scan.
    pub bytes_now: u64,
    pub decided_by: Option<String>,
    pub decided_at: Option<i64>,
    /// Why a denied proposal is offered again, when it is.
    pub returned: Option<String>,
    /// What applying it did, item by item.
    pub outcome: Option<serde_json::Value>,
    /// The item keys the person left out.
    pub excluded: Vec<String>,
    /// The highest priority an agent gave it, 1 to 5.
    pub priority: Option<u8>,
}

/// A note on a proposal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Note {
    pub id: i64,
    pub proposal: String,
    /// `cli`, `panel`, or `agent:<name>`.
    pub author: String,
    pub agent: bool,
    pub text: String,
    pub priority: Option<u8>,
    pub at: i64,
}

/// A rule of what is kept for good.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct KeepRule {
    pub id: i64,
    /// `path` (a glob) or `id` (a candidate id).
    pub kind: String,
    pub pattern: String,
    pub at: i64,
}

/// One decision, as it was made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Decision {
    pub id: i64,
    pub at: i64,
    pub proposal: String,
    pub source: String,
    pub kind: String,
    /// `approve`, `deny`, `keep`, `exclude`, `include`, `apply`, `undo`.
    pub decision: String,
    pub by: String,
    pub bytes: u64,
    pub detail: String,
}

/// The last scan of one source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScanRecord {
    pub source: String,
    pub at: i64,
    pub took_ms: u64,
    pub budget_ms: u64,
    pub over_budget: bool,
    pub candidates: u64,
    pub bytes: u64,
    pub refused: u64,
    pub notes: Vec<String>,
    pub error: Option<String>,
}

/// What a rescan of a source did to its proposals.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Upserted {
    pub new: u64,
    pub updated: u64,
    /// Denied ones offered again.
    pub returned: u64,
    /// Ones that are not found any more.
    pub gone: u64,
    /// Ones still denied or kept, not offered.
    pub held: u64,
    /// Ones a keep rule took out whole.
    pub kept_out: u64,
}

/// What a listing is limited to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filter {
    pub status: Option<Status>,
    pub kind: Option<String>,
    pub source: Option<String>,
    pub offset: usize,
    pub limit: Option<usize>,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS proposal (
  id TEXT PRIMARY KEY, source TEXT NOT NULL, kind TEXT NOT NULL,
  status TEXT NOT NULL, candidate TEXT NOT NULL,
  first_seen INTEGER NOT NULL, last_seen INTEGER NOT NULL,
  bytes_then INTEGER NOT NULL, bytes_now INTEGER NOT NULL,
  decided_by TEXT, decided_at INTEGER, returned TEXT, outcome TEXT);
CREATE INDEX IF NOT EXISTS proposal_source ON proposal(source, status);
CREATE TABLE IF NOT EXISTS exclusion (
  proposal TEXT NOT NULL, item TEXT NOT NULL, at INTEGER NOT NULL,
  PRIMARY KEY (proposal, item));
CREATE TABLE IF NOT EXISTS note (
  id INTEGER PRIMARY KEY, proposal TEXT NOT NULL, author TEXT NOT NULL,
  agent INTEGER NOT NULL, text TEXT NOT NULL, priority INTEGER, at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS note_proposal ON note(proposal);
CREATE TABLE IF NOT EXISTS keep_rule (
  id INTEGER PRIMARY KEY, kind TEXT NOT NULL CHECK (kind IN ('path', 'id')),
  pattern TEXT NOT NULL, at INTEGER NOT NULL, UNIQUE (kind, pattern));
CREATE TABLE IF NOT EXISTS decision (
  id INTEGER PRIMARY KEY, at INTEGER NOT NULL, proposal TEXT NOT NULL,
  source TEXT NOT NULL, kind TEXT NOT NULL, decision TEXT NOT NULL,
  by TEXT NOT NULL, bytes INTEGER NOT NULL, detail TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS decision_source ON decision(source, kind, at);
CREATE TABLE IF NOT EXISTS setting (
  source TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL,
  PRIMARY KEY (source, key));
CREATE TABLE IF NOT EXISTS scan (
  source TEXT PRIMARY KEY, at INTEGER NOT NULL, took_ms INTEGER NOT NULL,
  budget_ms INTEGER NOT NULL, over_budget INTEGER NOT NULL,
  candidates INTEGER NOT NULL, bytes INTEGER NOT NULL, refused INTEGER NOT NULL,
  notes TEXT NOT NULL, error TEXT);
CREATE TABLE IF NOT EXISTS summary (
  name TEXT PRIMARY KEY, at INTEGER NOT NULL, json TEXT NOT NULL);
";

const PROPOSAL_COLUMNS: &str = "id, source, kind, status, candidate, first_seen, last_seen, \
     bytes_then, bytes_now, decided_by, decided_at, returned, outcome";

/// A count or size as SQLite stores it.
fn int(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

/// A count or size read back.
fn uint(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

/// The database.
#[derive(Debug)]
pub struct Db {
    conn: Connection,
}

/// One row of `proposal`, before the candidate's JSON is read.
struct Row {
    id: String,
    source: String,
    kind: String,
    status: String,
    candidate: String,
    seen: (i64, i64),
    bytes: (i64, i64),
    decided_by: Option<String>,
    decided_at: Option<i64>,
    returned: Option<String>,
    outcome: Option<String>,
}

fn read_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    Ok(Row {
        id: row.get(0)?,
        source: row.get(1)?,
        kind: row.get(2)?,
        status: row.get(3)?,
        candidate: row.get(4)?,
        seen: (row.get(5)?, row.get(6)?),
        bytes: (row.get(7)?, row.get(8)?),
        decided_by: row.get(9)?,
        decided_at: row.get(10)?,
        returned: row.get(11)?,
        outcome: row.get(12)?,
    })
}

/// The usage sources were `tidy.*` before steward was renamed; their rows
/// become `usage.*`. Idempotent: once nothing starts with `tidy.`, it does
/// nothing. A proposal already found again under its new id wins.
const RENAME_USAGE: &str = "
BEGIN;
UPDATE OR IGNORE proposal SET
  id = 'usage.' || substr(id, 6),
  source = 'usage.' || substr(source, 6),
  candidate = replace(replace(candidate,
    '\"id\":\"tidy.', '\"id\":\"usage.'),
    '\"source\":\"tidy.', '\"source\":\"usage.')
  WHERE source LIKE 'tidy.%';
DELETE FROM proposal WHERE source LIKE 'tidy.%';
UPDATE OR IGNORE exclusion SET proposal = 'usage.' || substr(proposal, 6)
  WHERE proposal LIKE 'tidy.%';
DELETE FROM exclusion WHERE proposal LIKE 'tidy.%';
UPDATE note SET proposal = 'usage.' || substr(proposal, 6) WHERE proposal LIKE 'tidy.%';
UPDATE decision SET proposal = 'usage.' || substr(proposal, 6) WHERE proposal LIKE 'tidy.%';
UPDATE decision SET source = 'usage.' || substr(source, 6) WHERE source LIKE 'tidy.%';
UPDATE OR IGNORE keep_rule SET pattern = 'usage.' || substr(pattern, 6)
  WHERE kind = 'id' AND pattern LIKE 'tidy.%';
DELETE FROM keep_rule WHERE kind = 'id' AND pattern LIKE 'tidy.%';
UPDATE OR IGNORE setting SET source = 'usage.' || substr(source, 6) WHERE source LIKE 'tidy.%';
DELETE FROM setting WHERE source LIKE 'tidy.%';
UPDATE OR IGNORE scan SET source = 'usage.' || substr(source, 6) WHERE source LIKE 'tidy.%';
DELETE FROM scan WHERE source LIKE 'tidy.%';
COMMIT;
";

impl Db {
    /// Opens `path`, making it and its folder when they are missing.
    ///
    /// # Errors
    /// When the folder cannot be made or the database opened.
    pub fn open(path: &Path) -> Result<Self, DbError> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|why| DbError::Folder(dir.to_path_buf(), why))?;
        }
        let conn = Connection::open(path)?;
        // What a person keeps and throws away is theirs alone.
        std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o600))
            .map_err(|why| DbError::Private(path.to_path_buf(), why))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        Self::with(conn)
    }

    /// Opens `path` to read, without making anything: what the panel uses.
    /// A missing file is `None`.
    ///
    /// # Errors
    /// When it is there and cannot be opened.
    pub fn open_existing(path: &Path) -> Result<Option<Self>, DbError> {
        if !path.is_file() {
            return Ok(None);
        }
        Self::open(path).map(Some)
    }

    /// A database in memory, for tests.
    ///
    /// # Errors
    /// When SQLite cannot make one.
    pub fn in_memory() -> Result<Self, DbError> {
        Self::with(Connection::open_in_memory()?)
    }

    fn with(conn: Connection) -> Result<Self, DbError> {
        conn.execute_batch(SCHEMA)?;
        conn.execute_batch(RENAME_USAGE)?;
        Ok(Self { conn })
    }

    fn proposal_from(&self, row: Row) -> Result<Proposal, DbError> {
        let candidate: Candidate = serde_json::from_str(&row.candidate)?;
        let excluded = self.excluded(&row.id)?;
        let priority = self.priority(&row.id)?;
        Ok(Proposal {
            status: Status::parse(&row.status).unwrap_or(Status::Gone),
            candidate,
            first_seen: row.seen.0,
            last_seen: row.seen.1,
            bytes_then: uint(row.bytes.0),
            bytes_now: uint(row.bytes.1),
            decided_by: row.decided_by,
            decided_at: row.decided_at,
            returned: row.returned,
            outcome: row
                .outcome
                .as_deref()
                .and_then(|text| serde_json::from_str(text).ok()),
            excluded,
            priority,
            id: row.id,
            source: row.source,
            kind: row.kind,
        })
    }

    /// The proposal `id`.
    ///
    /// # Errors
    /// When the database cannot be read.
    pub fn proposal(&self, id: &str) -> Result<Option<Proposal>, DbError> {
        let sql = format!("SELECT {PROPOSAL_COLUMNS} FROM proposal WHERE id = ?1");
        let row = self
            .conn
            .query_row(&sql, params![id], read_row)
            .optional()?;
        row.map(|row| self.proposal_from(row)).transpose()
    }

    /// The proposal `id`, or an error naming it.
    ///
    /// # Errors
    /// When there is none, or the database cannot be read.
    pub fn get(&self, id: &str) -> Result<Proposal, DbError> {
        self.proposal(id)?
            .ok_or_else(|| DbError::Unknown(id.to_owned()))
    }

    /// The proposals `filter` lets through, the biggest first.
    ///
    /// # Errors
    /// When the database cannot be read.
    pub fn list(&self, filter: &Filter) -> Result<Vec<Proposal>, DbError> {
        let sql = format!(
            "SELECT {PROPOSAL_COLUMNS} FROM proposal
             WHERE (?1 IS NULL OR status = ?1) AND (?2 IS NULL OR kind = ?2)
               AND (?3 IS NULL OR source = ?3)
             ORDER BY bytes_now DESC, id LIMIT ?4 OFFSET ?5"
        );
        let limit = filter.limit.unwrap_or(MAX_ROWS).min(MAX_ROWS);
        let mut statement = self.conn.prepare(&sql)?;
        let rows = statement.query_map(
            params![
                filter.status.map(Status::as_str),
                filter.kind,
                filter.source,
                int(limit as u64),
                int(filter.offset as u64)
            ],
            read_row,
        )?;
        let mut out = Vec::new();
        for row in rows {
            out.push(self.proposal_from(row?)?);
        }
        Ok(out)
    }

    /// How many proposals `filter` lets through, paging aside.
    ///
    /// # Errors
    /// When the database cannot be read.
    pub fn count(&self, filter: &Filter) -> Result<u64, DbError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM proposal
             WHERE (?1 IS NULL OR status = ?1) AND (?2 IS NULL OR kind = ?2)
               AND (?3 IS NULL OR source = ?3)",
            params![
                filter.status.map(Status::as_str),
                filter.kind,
                filter.source
            ],
            |row| row.get(0),
        )?;
        Ok(uint(count))
    }

    fn excluded(&self, id: &str) -> Result<Vec<String>, DbError> {
        let mut statement = self
            .conn
            .prepare_cached("SELECT item FROM exclusion WHERE proposal = ?1 ORDER BY item")?;
        let rows = statement.query_map(params![id], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    fn priority(&self, id: &str) -> Result<Option<u8>, DbError> {
        let priority: Option<i64> = self.conn.query_row(
            "SELECT MAX(priority) FROM note WHERE proposal = ?1",
            params![id],
            |row| row.get(0),
        )?;
        Ok(priority.and_then(|value| u8::try_from(value).ok()))
    }
}

pub mod decide;
pub mod rest;
pub mod upsert;

pub use decide::By;
pub use rest::{Count, Counts, Summary};
pub use upsert::{matches_keep, return_reason};

#[cfg(test)]
mod tests;
