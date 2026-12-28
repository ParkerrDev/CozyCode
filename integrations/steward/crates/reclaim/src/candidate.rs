//! The shape of a finding: what it is, how big, why it is thought unused or
//! disposable, and what taking it away would do.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// What sort of thing a candidate is. The person's preferences are kept per
/// kind, so a kind is also how they say "never suggest games".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// A desktop app (a package with a launcher) that is never in front.
    App,
    /// A game in a game library.
    Game,
    /// A package with programs that are never run.
    Package,
    /// Packages nothing needs: orphaned dependencies.
    Orphans,
    /// Files a removed package left in the home folder.
    Leftover,
    /// A screenshot or recording never opened since it was taken.
    Screenshot,
    /// A download never opened since it arrived.
    Download,
    /// Any other file nobody opens.
    File,
    /// An application's cache in the home folder.
    Cache,
    /// A package manager's or toolchain's shared cache.
    DevCache,
    /// A build or dependency folder inside a project.
    ProjectCache,
    /// Models, browsers and other large assets a tool can fetch again.
    Asset,
    /// The Trash.
    Trash,
    /// A launcher or autostart entry whose program is gone.
    BrokenEntry,
    /// Containers, images and the like.
    Container,
    /// Something only root can clean: the package cache, the journal, crash
    /// dumps, snapshots.
    System,
    /// An agent's conversation: Claude Code, Codex, `OpenCode`, Cursor and the rest.
    Conversation,
    /// An agent's working copy: a worktree or scratch folder it worked in.
    Workspace,
    /// An agent skill, usually a copy of one loaded from elsewhere too.
    Skill,
    /// Copies of one file's content.
    Duplicate,
    /// A backup or editor leftover: `*.bak`, `*.orig`, `*~`.
    Backup,
}

impl Kind {
    /// Every kind, for listing and for the preferences.
    pub const ALL: [Self; 21] = [
        Self::App,
        Self::Game,
        Self::Package,
        Self::Orphans,
        Self::Leftover,
        Self::Screenshot,
        Self::Download,
        Self::File,
        Self::Cache,
        Self::DevCache,
        Self::ProjectCache,
        Self::Asset,
        Self::Trash,
        Self::BrokenEntry,
        Self::Container,
        Self::System,
        Self::Conversation,
        Self::Workspace,
        Self::Skill,
        Self::Duplicate,
        Self::Backup,
    ];

    /// The name used on the command line, in JSON and in the database.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::Game => "game",
            Self::Package => "package",
            Self::Orphans => "orphans",
            Self::Leftover => "leftover",
            Self::Screenshot => "screenshot",
            Self::Download => "download",
            Self::File => "file",
            Self::Cache => "cache",
            Self::DevCache => "dev-cache",
            Self::ProjectCache => "project-cache",
            Self::Asset => "asset",
            Self::Trash => "trash",
            Self::BrokenEntry => "broken-entry",
            Self::Container => "container",
            Self::System => "system",
            Self::Conversation => "conversation",
            Self::Workspace => "workspace",
            Self::Skill => "skill",
            Self::Duplicate => "duplicate",
            Self::Backup => "backup",
        }
    }

    /// The kind with this name, if there is one.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == text)
    }
}

/// How much is lost if this was a mistake.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Risk {
    /// Rebuilt or downloaded again on its own: a cache.
    Low,
    /// Can be had again, with some effort: a reinstall, a re-download.
    Medium,
    /// Might be the only copy: a file of the person's own.
    High,
}

/// How sure the scanner is that the thing is unused or disposable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Confidence {
    /// A guess the person should look at closely.
    Low,
    /// Likely.
    Medium,
    /// Every signal agrees.
    High,
}

/// One fact behind a candidate, in words, with when it was true where that
/// matters ("last opened", "installed").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Evidence {
    /// The fact, as a short sentence: "Never in front in 46 days of screen time".
    pub fact: String,
    /// The moment the fact is about, in seconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
}

impl Evidence {
    /// A fact with no moment.
    #[must_use]
    pub fn fact(text: impl Into<String>) -> Self {
        Self {
            fact: text.into(),
            at: None,
        }
    }

    /// A fact about a moment.
    #[must_use]
    pub fn at(text: impl Into<String>, seconds: i64) -> Self {
        Self {
            fact: text.into(),
            at: Some(seconds),
        }
    }
}

/// The one way an item is taken away.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "kebab-case")]
pub enum Action {
    /// Move to the freedesktop Trash, from where it can be put back.
    Trash { path: PathBuf },
    /// Remove what is inside, keep the folder: a cache.
    EmptyDir { path: PathBuf },
    /// Remove for good: something a tool makes again.
    Delete { path: PathBuf },
    /// Run a program, without a shell, from the home folder: a tool's own
    /// cleanup (`uv cache prune`, `docker image prune -f`).
    Run { argv: Vec<String> },
    /// One of the fixed root verbs, run through pkexec by steward's helper.
    Root { verb: String, args: Vec<String> },
}

impl Action {
    /// The path the action works on, if it works on one.
    #[must_use]
    pub fn path(&self) -> Option<&std::path::Path> {
        match self {
            Self::Trash { path } | Self::EmptyDir { path } | Self::Delete { path } => Some(path),
            Self::Run { .. } | Self::Root { .. } => None,
        }
    }

    /// Whether what it takes can be put back from the journal.
    #[must_use]
    pub fn undoable(&self) -> bool {
        matches!(self, Self::Trash { .. })
    }
}

/// One part of a candidate that the person can keep while letting the rest go:
/// one screenshot of a hundred, one cache of an app's three.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    /// Unique within its candidate; stable from one scan to the next.
    pub key: String,
    /// What to show.
    pub label: String,
    /// Bytes it frees.
    pub bytes: u64,
    /// When it last changed, in seconds since the Unix epoch, if known. A
    /// different value at the time of taking means it is in use again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<i64>,
    /// How it is taken away.
    pub action: Action,
}

/// A thing that could go, with the case for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    /// Stable from one scan to the next: `<source>:<what>`, such as
    /// `apps:org.gimp.GIMP` or `caches:/home/me/code/app/node_modules`.
    pub id: String,
    /// The scanner that found it: `apps`, `caches`, `sweep.user-cache` and so on.
    pub source: String,
    /// What sort of thing it is.
    pub kind: Kind,
    /// A short name: "GIMP", "`node_modules` in app".
    pub title: String,
    /// One line on what it is.
    pub detail: String,
    /// Bytes it frees, all items together.
    pub bytes: u64,
    /// How much is lost if it was a mistake.
    pub risk: Risk,
    /// How sure the scanner is.
    pub confidence: Confidence,
    /// Why it is thought unused or disposable.
    pub evidence: Vec<Evidence>,
    /// What it is made of, each with its action.
    pub items: Vec<Item>,
}

impl Candidate {
    /// Whether any item needs root.
    #[must_use]
    pub fn needs_root(&self) -> bool {
        self.items
            .iter()
            .any(|item| matches!(item.action, Action::Root { .. }))
    }

    /// Whether every item can be put back.
    #[must_use]
    pub fn undoable(&self) -> bool {
        !self.items.is_empty() && self.items.iter().all(|item| item.action.undoable())
    }

    /// The sum of the items' bytes, saturating: what `bytes` should be.
    #[must_use]
    pub fn item_bytes(&self) -> u64 {
        self.items
            .iter()
            .fold(0_u64, |sum, item| sum.saturating_add(item.bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_has_a_name_that_reads_back() {
        for kind in Kind::ALL {
            assert_eq!(Kind::parse(kind.as_str()), Some(kind));
            let json = serde_json::to_string(&kind).unwrap();
            assert_eq!(json, format!("\"{}\"", kind.as_str()));
        }
        assert_eq!(Kind::parse("nothing"), None);
    }

    #[test]
    fn an_action_is_tagged_in_json_and_only_the_trash_can_be_undone() {
        let action = Action::Trash {
            path: "/home/me/a.png".into(),
        };
        let json = serde_json::to_string(&action).unwrap();
        assert_eq!(json, r#"{"do":"trash","path":"/home/me/a.png"}"#);
        assert!(action.undoable());
        assert!(!Action::Delete { path: "/x".into() }.undoable());
        assert_eq!(
            Action::Run {
                argv: vec!["uv".into()]
            }
            .path(),
            None
        );
    }

    #[test]
    fn a_candidate_adds_its_items_and_says_when_it_needs_root() {
        let item = |key: &str, bytes, action| Item {
            key: key.into(),
            label: key.into(),
            bytes,
            modified: None,
            action,
        };
        let candidate = Candidate {
            id: "sweep:x".into(),
            source: "sweep".into(),
            kind: Kind::System,
            title: "x".into(),
            detail: String::new(),
            bytes: 0,
            risk: Risk::Low,
            confidence: Confidence::High,
            evidence: vec![],
            items: vec![
                item("a", u64::MAX, Action::Delete { path: "/a".into() }),
                item(
                    "b",
                    5,
                    Action::Root {
                        verb: "journal".into(),
                        args: vec![],
                    },
                ),
            ],
        };
        assert_eq!(candidate.item_bytes(), u64::MAX);
        assert!(candidate.needs_root());
        assert!(!candidate.undoable());
    }
}
