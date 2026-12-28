//! What the daemon has to say about itself.
//!
//! The library never prints. Where it has something to tell, it hands the
//! person's terminal or journal a [`Note`] through a [`Reporter`], and the
//! program decides how to write it down.

use std::fmt;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

/// Something worth saying about the daemon or one of its sources. Never about
/// what the person is doing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    /// The daemon is recording to this database.
    Started { database: PathBuf },
    /// A source reached what it watches.
    Connected {
        source: &'static str,
        detail: String,
    },
    /// A source cannot reach what it watches, or lost it, and will try again.
    Lost {
        source: &'static str,
        why: String,
        retry_in: Duration,
    },
    /// A source cannot work here. Said once, with what follows from it.
    Unavailable {
        source: &'static str,
        why: String,
        instead: &'static str,
    },
    /// A daily limit was passed and a notification was sent.
    LimitPassed {
        app: String,
        used_seconds: u64,
        limit_minutes: u32,
    },
    /// Something failed that does not stop the daemon, such as a write that
    /// the disk refused.
    Trouble { what: String },
    /// The daemon is stopping.
    Stopping,
}

impl fmt::Display for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Started { database } => write!(f, "recording to {}", database.display()),
            Self::Connected { source, detail } => write!(f, "{source}: connected ({detail})"),
            Self::Lost {
                source,
                why,
                retry_in,
            } => write!(
                f,
                "{source}: not reachable ({why}); trying again in {} s",
                retry_in.as_secs()
            ),
            Self::Unavailable {
                source,
                why,
                instead,
            } => write!(f, "{source}: {why}; {instead}"),
            Self::LimitPassed {
                app,
                used_seconds,
                limit_minutes,
            } => write!(
                f,
                "{app} passed its limit of {limit_minutes} min ({} min today)",
                used_seconds / 60
            ),
            Self::Trouble { what } => write!(f, "{what}"),
            Self::Stopping => write!(f, "stopping"),
        }
    }
}

/// Somewhere to send notes.
pub trait Reporter: Send + Sync {
    /// Take note of `note`.
    fn note(&self, note: &Note);
}

/// A reporter that says nothing.
#[derive(Clone, Copy, Debug, Default)]
pub struct Silent;

impl Reporter for Silent {
    fn note(&self, _: &Note) {}
}

/// A reporter that keeps what it is told, for tests.
#[derive(Debug, Default)]
pub struct Collected {
    notes: Mutex<Vec<Note>>,
}

impl Collected {
    /// Everything reported so far.
    #[must_use]
    pub fn notes(&self) -> Vec<Note> {
        self.notes
            .lock()
            .map(|notes| notes.clone())
            .unwrap_or_default()
    }
}

impl Reporter for Collected {
    fn note(&self, note: &Note) {
        if let Ok(mut notes) = self.notes.lock() {
            notes.push(note.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_read_as_plain_sentences() {
        let lost = Note::Lost {
            source: "hyprland",
            why: "the socket closed".into(),
            retry_in: Duration::from_secs(4),
        };
        assert_eq!(
            lost.to_string(),
            "hyprland: not reachable (the socket closed); trying again in 4 s"
        );
        let unavailable = Note::Unavailable {
            source: "presence",
            why: "the compositor does not offer ext-idle-notify-v1".into(),
            instead: "you are counted as present while a window has focus",
        };
        assert!(
            unavailable
                .to_string()
                .starts_with("presence: the compositor")
        );
        let limit = Note::LimitPassed {
            app: "firefox".into(),
            used_seconds: 3_700,
            limit_minutes: 60,
        };
        assert_eq!(
            limit.to_string(),
            "firefox passed its limit of 60 min (61 min today)"
        );
    }

    #[test]
    fn a_collecting_reporter_keeps_notes_in_order() {
        let collected = Collected::default();
        collected.note(&Note::Stopping);
        collected.note(&Note::Trouble { what: "x".into() });
        assert_eq!(
            collected.notes(),
            vec![Note::Stopping, Note::Trouble { what: "x".into() }]
        );
        Silent.note(&Note::Stopping);
    }
}
