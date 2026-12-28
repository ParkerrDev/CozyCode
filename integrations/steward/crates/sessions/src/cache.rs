//! What reading a transcript found, kept between scans so the next scan reads
//! only the transcripts that changed.
//!
//! Each summary is keyed by the file's path, and is used again only while the
//! file's modification time and length are what they were. The cache is one
//! JSON file in the state folder the integrator names, replaced whole (written
//! beside it, then renamed) and holding only the files seen in the last scan.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The cache's file in the state folder.
pub const FILE: &str = "sessions-cache-v1.json";
/// The most summaries kept.
const MAX_ENTRIES: usize = 50_000;
/// The largest cache file read.
const MAX_BYTES: u64 = 64 * 1024 * 1024;

/// What one transcript holds, as far as listing it needs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    /// The title the tool wrote into the transcript, if it did.
    pub title: Option<String>,
    /// The first prompt, cut for a title.
    pub first_prompt: Option<String>,
    /// A sample of the prompts, for similarity.
    pub prompts: String,
    /// The folder it worked in.
    pub cwd: Option<String>,
    pub created: Option<i64>,
    pub last: Option<i64>,
    pub messages: u64,
    pub partial: bool,
    /// The input tokens of its latest turn, where the tool records usage.
    pub context: Option<u64>,
    /// Characters of message text, for an estimate when there is no usage.
    pub chars: u64,
    /// The conversation it was started from.
    pub parent: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    mtime: i64,
    size: u64,
    summary: Summary,
}

/// Summaries by path, read from and written to the state folder.
#[derive(Debug, Default)]
pub struct Cache {
    file: Option<PathBuf>,
    old: BTreeMap<String, Entry>,
    new: BTreeMap<String, Entry>,
    changed: bool,
}

impl Cache {
    /// The cache in `state_dir`, or one kept only in memory.
    #[must_use]
    pub fn open(state_dir: Option<&Path>) -> Self {
        let file = state_dir.map(|dir| dir.join(FILE));
        let old = file
            .as_deref()
            .and_then(|path| crate::util::read_capped(path, MAX_BYTES).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        Self {
            file,
            old,
            new: BTreeMap::new(),
            changed: false,
        }
    }

    /// The summary of `path`: the kept one while the file is unchanged,
    /// otherwise what `read` makes of it.
    pub fn summary(&mut self, path: &Path, read: impl FnOnce(&Path) -> Summary) -> Summary {
        let key = path.to_string_lossy().into_owned();
        let Ok(meta) = std::fs::metadata(path) else {
            return read(path);
        };
        let (mtime, size) = (meta.mtime(), meta.len());
        let kept = self
            .old
            .get(&key)
            .filter(|entry| entry.mtime == mtime && entry.size == size)
            .cloned();
        let entry = kept.unwrap_or_else(|| {
            self.changed = true;
            Entry {
                mtime,
                size,
                summary: read(path),
            }
        });
        let summary = entry.summary.clone();
        if self.new.len() < MAX_ENTRIES {
            self.new.insert(key, entry);
        }
        summary
    }

    /// Writes the summaries seen in this scan, if anything changed.
    ///
    /// # Errors
    /// When the state folder cannot be written.
    pub fn save(&self) -> std::io::Result<()> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        if !self.changed && self.new.len() == self.old.len() {
            return Ok(());
        }
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_string(&self.new).map_err(std::io::Error::other)?;
        let partial = file.with_extension("json.partial");
        std::fs::write(&partial, text)?;
        std::fs::rename(&partial, file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unchanged_file_is_not_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let transcript = dir.path().join("t.jsonl");
        std::fs::write(&transcript, "x\n").unwrap();
        let reader = |_: &Path| Summary {
            messages: 3,
            ..Summary::default()
        };
        let mut cache = Cache::open(Some(dir.path()));
        assert_eq!(cache.summary(&transcript, reader).messages, 3);
        cache.save().unwrap();

        let mut cache = Cache::open(Some(dir.path()));
        let summary = cache.summary(&transcript, |_| panic!("read again"));
        assert_eq!(summary.messages, 3);

        std::fs::write(&transcript, "xy\n").unwrap();
        let summary = cache.summary(&transcript, |_| Summary::default());
        assert_eq!(summary.messages, 0);
    }
}
