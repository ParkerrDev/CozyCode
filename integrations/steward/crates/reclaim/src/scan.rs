//! What every scanner is handed, and what it hands back.
//!
//! A scanner looks and never changes anything. The same scanner is run again
//! just before anything it found is taken away, and what it finds then must
//! still match what the person approved (the same ids, keys and sizes within
//! reason), so its ids and keys must be stable from one run to the next.

use crate::candidate::Candidate;
use crate::guard::Guard;
use serde::Serialize;
use std::path::PathBuf;

/// Where things are, and when "now" is.
#[derive(Debug, Clone)]
pub struct Context {
    /// The person's home folder.
    pub home: PathBuf,
    /// `$XDG_CONFIG_HOME`, or `~/.config`.
    pub config_home: PathBuf,
    /// `$XDG_DATA_HOME`, or `~/.local/share`.
    pub data_home: PathBuf,
    /// `$XDG_CACHE_HOME`, or `~/.cache`.
    pub cache_home: PathBuf,
    /// `$XDG_STATE_HOME`, or `~/.local/state`.
    pub state_home: PathBuf,
    /// Now, in seconds since the epoch. Scanners read this, never the clock,
    /// so tests can say when now is.
    pub now: i64,
    /// What may be taken away at all. A scanner should not offer what the
    /// guard refuses.
    pub guard: Guard,
}

impl Context {
    /// A context under `home` with the XDG folders at their defaults.
    ///
    /// # Errors
    /// When `home` is not an absolute, plain path.
    pub fn under(home: &std::path::Path, now: i64) -> Result<Self, crate::Refusal> {
        Ok(Self {
            home: home.to_path_buf(),
            config_home: home.join(".config"),
            data_home: home.join(".local/share"),
            cache_home: home.join(".cache"),
            state_home: home.join(".local/state"),
            now,
            guard: Guard::new(home)?,
        })
    }

    /// The home Trash.
    #[must_use]
    pub fn trash(&self) -> PathBuf {
        crate::trash::home_trash(&self.data_home)
    }
}

/// Something a scanner looked at and would not offer, with why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Refused {
    pub what: String,
    pub why: String,
}

/// What a scanner hands back.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Findings {
    /// What could go.
    pub candidates: Vec<Candidate>,
    /// What was looked at and kept back, with why: the person sees these too.
    pub refused: Vec<Refused>,
    /// Anything else worth saying: a tool that is not installed, a folder
    /// that could not be read.
    pub notes: Vec<String>,
}

/// A source of candidates.
pub trait Scanner {
    /// Its name, which is also the `source` of what it finds and the first
    /// part of their ids: `caches`, `sweep.user-cache`, `sessions`.
    fn name(&self) -> &'static str;

    /// Looks, and changes nothing.
    fn scan(&self, context: &Context) -> Findings;
}
