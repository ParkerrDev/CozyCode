//! The journal: one line of JSON for everything taken away, so that the
//! person can see what went and put back what went to the Trash.

use crate::trash::{self, Trashed};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

/// The most lines read back from a journal.
pub const MAX_RECORDS: usize = 100_000;

/// One thing taken away.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// When, in seconds since the epoch.
    pub at: i64,
    /// The candidate it was part of.
    pub candidate: String,
    /// The item's key within it.
    pub item: String,
    /// The action, as it is named in JSON: `trash`, `delete`, `run`, `root`.
    pub action: String,
    /// What it worked on: a path, a command, a verb.
    pub target: String,
    /// Bytes it freed, as far as is known.
    pub bytes: u64,
    /// Where it went, when it went to the Trash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trashed: Option<Trashed>,
    /// Whether it has been put back.
    #[serde(default)]
    pub restored: bool,
}

/// A journal file.
#[derive(Debug, Clone)]
pub struct Journal {
    path: PathBuf,
}

/// Why the journal could not be read or written.
#[derive(Debug, thiserror::Error)]
pub enum JournalError {
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{path}, line {line}: {source}")]
    Parse {
        path: PathBuf,
        line: usize,
        source: serde_json::Error,
    },
    #[error("nothing in the journal is {0}")]
    Unknown(String),
    #[error(transparent)]
    Trash(#[from] trash::TrashError),
}

impl Journal {
    /// The journal kept in this file.
    #[must_use]
    pub fn at(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
        }
    }

    fn io(&self) -> impl FnOnce(std::io::Error) -> JournalError + '_ {
        |source| JournalError::Io {
            path: self.path.clone(),
            source,
        }
    }

    /// Adds a record.
    ///
    /// # Errors
    /// When the file cannot be written.
    pub fn append(&self, record: &Record) -> Result<(), JournalError> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(self.io())?;
        }
        let line = serde_json::to_string(record).map_err(|source| JournalError::Parse {
            path: self.path.clone(),
            line: 0,
            source,
        })?;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(self.io())?;
        writeln!(file, "{line}").map_err(self.io())
    }

    /// Every record, oldest first. A missing journal is an empty one.
    ///
    /// # Errors
    /// When the file cannot be read or a line is not a record.
    pub fn records(&self) -> Result<Vec<Record>, JournalError> {
        let file = match std::fs::File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(source) => {
                return Err(JournalError::Io {
                    path: self.path.clone(),
                    source,
                });
            }
        };
        let mut records = Vec::new();
        for (index, line) in std::io::BufReader::new(file)
            .lines()
            .take(MAX_RECORDS)
            .enumerate()
        {
            let line = line.map_err(self.io())?;
            if line.trim().is_empty() {
                continue;
            }
            let record = serde_json::from_str(&line).map_err(|source| JournalError::Parse {
                path: self.path.clone(),
                line: index.saturating_add(1),
                source,
            })?;
            records.push(record);
        }
        Ok(records)
    }

    /// Puts back from the Trash everything of `candidate` that went there and
    /// is not back yet, and marks it restored. Returns how many came back.
    ///
    /// # Errors
    /// When nothing of `candidate` can be put back, or the journal cannot be
    /// rewritten. Items that fail to come back are left marked as they were.
    pub fn undo(&self, candidate: &str) -> Result<usize, JournalError> {
        let mut records = self.records()?;
        let mut restored = 0_usize;
        let mut any = false;
        for record in records
            .iter_mut()
            .filter(|record| record.candidate == candidate && !record.restored)
        {
            let Some(trashed) = &record.trashed else {
                continue;
            };
            any = true;
            if trash::restore(trashed).is_ok() {
                record.restored = true;
                restored = restored.saturating_add(1);
            }
        }
        if !any {
            return Err(JournalError::Unknown(candidate.to_owned()));
        }
        self.rewrite(&records)?;
        Ok(restored)
    }

    fn rewrite(&self, records: &[Record]) -> Result<(), JournalError> {
        let fresh = self.path.with_extension("new");
        let mut text = String::new();
        for record in records {
            let line = serde_json::to_string(record).map_err(|source| JournalError::Parse {
                path: fresh.clone(),
                line: 0,
                source,
            })?;
            text.push_str(&line);
            text.push('\n');
        }
        std::fs::write(&fresh, text).map_err(self.io())?;
        std::fs::rename(&fresh, &self.path).map_err(self.io())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_went_to_the_trash_is_recorded_and_comes_back_once() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("shot.png");
        std::fs::write(&file, b"png").unwrap();
        let trashed = trash::trash(&file, &dir.path().join("Trash")).unwrap();
        let journal = Journal::at(&dir.path().join("state/journal.jsonl"));
        journal
            .append(&Record {
                at: 1,
                candidate: "files:shot".into(),
                item: "shot.png".into(),
                action: "trash".into(),
                target: file.to_string_lossy().into_owned(),
                bytes: 3,
                trashed: Some(trashed),
                restored: false,
            })
            .unwrap();
        assert_eq!(journal.records().unwrap().len(), 1);
        assert_eq!(journal.undo("files:shot").unwrap(), 1);
        assert!(file.exists());
        assert!(journal.records().unwrap().first().unwrap().restored);
        assert!(matches!(
            journal.undo("files:shot"),
            Err(JournalError::Unknown(_))
        ));
    }

    #[test]
    fn a_missing_journal_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            Journal::at(&dir.path().join("none")).records().unwrap(),
            vec![]
        );
    }
}
