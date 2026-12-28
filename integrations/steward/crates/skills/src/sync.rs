//! What agent-sync manages here, read from its hub's manifests.
//!
//! agent-sync keeps the same skills and MCP servers for every agent on every
//! machine: `skills.json` names each skill and the machine whose copy is the
//! real one, `mcp.json` each server and how it starts, and `state.json` the
//! links its last run made. A copy it manages would be put back by the next
//! sync, so it is never offered for removal.

use crate::model::{Note, SyncReport, SyncedMcp, SyncedSkill};
use crate::read::{self, ReadError};
use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Why a copy agent-sync manages is not offered.
pub const MANAGED: &str =
    "managed by agent-sync: change the hub's skills.json on its owner machine";

/// The folders agent-sync links skills into, under the home.
const LINKED_INTO: [&str; 5] = [
    ".claude/skills",
    ".codex/skills",
    ".config/opencode/skills",
    ".grok/skills",
    ".cursor/skills",
];

/// The most entries read from one manifest.
const MAX_ENTRIES: usize = 2000;

/// agent-sync's manifests, as the report shows them and as the duplicates
/// scanner asks them.
#[derive(Debug, Clone, Default)]
pub struct SyncState {
    pub report: SyncReport,
    names: BTreeSet<String>,
    sources: BTreeSet<PathBuf>,
    links: BTreeSet<PathBuf>,
    dirs: Vec<PathBuf>,
}

fn data_dir(home: &Path) -> PathBuf {
    home.join(".local/share/agent-sync")
}

fn expand(home: &Path, path: &str) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(path),
    }
}

fn strings(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .take(64)
                .filter_map(Value::as_str)
                .map(|text| read::clip(text, 64))
                .collect()
        })
        .unwrap_or_default()
}

fn object(path: &Path, notes: &mut Vec<Note>) -> Option<Map<String, Value>> {
    match read::json(path, read::MAX_READ, false) {
        Ok(Value::Object(map)) => Some(map),
        Ok(_) => {
            notes.push(note(path, "not an object"));
            None
        }
        Err(error) if error.worth_saying() => {
            notes.push(note(path, &error.to_string()));
            None
        }
        Err(_) => None,
    }
}

fn note(path: &Path, detail: &str) -> Note {
    Note {
        what: path.display().to_string(),
        detail: detail.to_owned(),
    }
}

impl SyncState {
    /// Reads agent-sync's hub under `home`, or says it is not there.
    #[must_use]
    pub fn read(home: &Path, notes: &mut Vec<Note>) -> Self {
        let hub = data_dir(home).join("hub");
        let Some(skills) = object(&hub.join("skills.json"), notes) else {
            return Self::default();
        };
        let machine = match read::json(
            &home.join(".config/agent-sync/config.json"),
            read::MAX_READ,
            false,
        ) {
            Ok(value) => value
                .get("machine")
                .and_then(Value::as_str)
                .map(|name| read::clip(name, 64)),
            Err(_) => None,
        };
        let mut state = Self {
            report: SyncReport {
                present: true,
                machine,
                skills: Vec::new(),
                mcp: Vec::new(),
            },
            dirs: LINKED_INTO.iter().map(|dir| home.join(dir)).collect(),
            ..Self::default()
        };
        for (name, entry) in skills
            .iter()
            .filter(|(name, _)| !name.starts_with('/'))
            .take(MAX_ENTRIES)
        {
            state.add_skill(home, &hub, name, entry);
        }
        if let Some(mcp) = object(&hub.join("mcp.json"), notes) {
            state.report.mcp = mcp
                .iter()
                .filter(|(name, entry)| !name.starts_with('/') && entry.is_object())
                .take(MAX_ENTRIES)
                .map(|(name, entry)| synced_mcp(name, entry))
                .collect();
        }
        state.links = links(home, notes);
        state
    }

    fn add_skill(&mut self, home: &Path, hub: &Path, name: &str, entry: &Value) {
        let text = |key: &str| {
            entry
                .get(key)
                .and_then(Value::as_str)
                .map(|v| read::clip(v, 512))
        };
        let each: Vec<(String, String)> = entry
            .get("each")
            .and_then(Value::as_object)
            .map(|map| {
                map.iter()
                    .take(64)
                    .filter_map(|(machine, path)| {
                        Some((machine.clone(), path.as_str()?.to_owned()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let owner = text("owner");
        let path = text("path");
        let mine = self.report.machine.clone();
        if let (Some(owner), Some(path)) = (&owner, &path)
            && mine.as_ref() == Some(owner)
        {
            self.sources.insert(expand(home, path));
        }
        if let Some((_, own)) = each
            .iter()
            .find(|(machine, _)| Some(machine) == mine.as_ref())
        {
            self.sources.insert(expand(home, own));
        }
        self.sources.insert(hub.join("content/skills").join(name));
        self.names.insert(name.to_owned());
        self.report.skills.push(SyncedSkill {
            name: read::clip(name, 128),
            owner,
            path,
            each: each.into_iter().map(|(machine, _)| machine).collect(),
            machines: strings(entry.get("machines")),
        });
    }

    /// Whether agent-sync manages the copy of skill `name` reached at `path`
    /// whose folder is really `real`: a link it made, a folder it links
    /// from, or the name it links into one of the folders it links into.
    #[must_use]
    pub fn manages(&self, name: &str, path: &Path, real: &Path) -> bool {
        if !self.report.present {
            return false;
        }
        let linked_here = self.names.contains(name)
            && path
                .parent()
                .is_some_and(|parent| self.dirs.iter().any(|dir| dir == parent));
        linked_here
            || self.links.contains(path)
            || self.sources.contains(path)
            || self.sources.contains(real)
            || self
                .sources
                .iter()
                .any(|source| std::fs::canonicalize(source).is_ok_and(|resolved| resolved == real))
    }

    /// The machine a skill of this name is synced from, or `each`.
    #[must_use]
    pub fn synced_from(&self, name: &str) -> Option<String> {
        let skill = self.report.skills.iter().find(|skill| skill.name == name)?;
        skill
            .owner
            .clone()
            .or_else(|| (!skill.each.is_empty()).then(|| "each".to_owned()))
    }

    /// Whether the hub lists an MCP server of this name.
    #[must_use]
    pub fn has_mcp(&self, name: &str) -> bool {
        self.report.mcp.iter().any(|server| server.name == name)
    }
}

fn synced_mcp(name: &str, entry: &Value) -> SyncedMcp {
    let keys: Vec<&String> = entry
        .as_object()
        .map(|map| map.keys().take(64).collect())
        .unwrap_or_default();
    SyncedMcp {
        name: read::clip(name, 128),
        platforms: keys
            .iter()
            .filter(|key| matches!(key.as_str(), "linux" | "macos" | "any"))
            .map(|key| (*key).clone())
            .collect(),
        agents: strings(entry.get("agents")),
        optional: entry
            .get("optional")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    }
}

/// The links agent-sync's last run made, from `state.json`. Only the paths
/// are read.
fn links(home: &Path, notes: &mut Vec<Note>) -> BTreeSet<PathBuf> {
    let path = data_dir(home).join("state.json");
    let value = match read::json(&path, read::MAX_READ, false) {
        Ok(value) => value,
        Err(ReadError::Absent) => return BTreeSet::new(),
        Err(error) => {
            notes.push(note(&path, &error.to_string()));
            return BTreeSet::new();
        }
    };
    value
        .get("links")
        .and_then(Value::as_object)
        .map(|map| {
            map.keys()
                .take(MAX_ENTRIES * 8)
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_hub_and_knows_what_it_manages() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let hub = home.join(".local/share/agent-sync/hub");
        std::fs::create_dir_all(&hub).unwrap();
        std::fs::create_dir_all(home.join(".config/agent-sync")).unwrap();
        std::fs::write(
            home.join(".config/agent-sync/config.json"),
            r#"{"machine":"box","remotes":{"a":"secret-url"}}"#,
        )
        .unwrap();
        std::fs::write(
            hub.join("skills.json"),
            r#"{"//":"note","mine":{"owner":"box","path":"~/src/mine"},"theirs":{"owner":"mac","path":"~/x"},"own":{"each":{"box":"~/own","mac":"~/o"}}}"#,
        )
        .unwrap();
        std::fs::write(hub.join("mcp.json"), r#"{"//":"x","gh":{"any":{"command":"gh","env":{"T":{"secret":"T"}}},"agents":["claude"]}}"#).unwrap();
        let mut notes = Vec::new();
        let state = SyncState::read(home, &mut notes);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(state.report.machine.as_deref(), Some("box"));
        assert_eq!(state.report.skills.len(), 3);
        assert_eq!(state.report.mcp[0].platforms, vec!["any".to_owned()]);
        assert_eq!(state.report.mcp[0].agents, vec!["claude".to_owned()]);
        let json = serde_json::to_string(&state.report).unwrap();
        assert!(!json.contains("secret"));
        let real = home.join("src/mine");
        assert!(state.manages("mine", &real, &real));
        let linked = home.join(".claude/skills/theirs");
        assert!(state.manages("theirs", &linked, &linked));
        let shared = home.join(".agents/skills/theirs");
        assert!(!state.manages("theirs", &shared, &shared));
        assert_eq!(state.synced_from("own").as_deref(), Some("each"));
        assert_eq!(state.synced_from("theirs").as_deref(), Some("mac"));
        assert!(state.has_mcp("gh"));
    }
}
