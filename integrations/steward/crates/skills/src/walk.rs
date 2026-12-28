//! The walk over every skill root: one [`Skill`] per folder on disk, with
//! every root and agent that reaches it.
//!
//! A folder reached from several roots, directly or through links, is one
//! skill carrying several mounts, never several skills. Two folders that
//! share a name and differ in content are told apart by their fingerprints
//! and flagged as drift where their declared versions differ too.

use crate::classify::{self, Facts};
use crate::claude::ClaudeState;
use crate::frontmatter::{self, Frontmatter};
use crate::hash;
use crate::model::{
    Agent, AgentState, Argument, Attention, Invocation, Mount, Note, PluginOrigin, Scope, Skill,
    Tokens,
};
use crate::read::{self, ReadError};
use crate::roots::{self, Options, Root};
use crate::sync::SyncState;
use reclaim::Context;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The most entries read from one root.
pub const MAX_ROOT_ENTRIES: usize = 2000;
/// The most skills in one inventory.
pub const MAX_SKILLS: usize = 2000;

/// The walk's inputs and what it has found so far.
pub struct Walk<'a> {
    pub context: &'a Context,
    pub options: &'a Options,
    pub claude: &'a ClaudeState,
    pub sync: &'a SyncState,
    pub skills: BTreeMap<PathBuf, Skill>,
    pub notes: Vec<Note>,
}

fn note(path: &Path, detail: impl Into<String>) -> Note {
    Note {
        what: path.display().to_string(),
        detail: detail.into(),
    }
}

impl Walk<'_> {
    /// Walks every root in order.
    pub fn run(&mut self, roots: &[Root]) {
        for root in roots {
            self.root(root);
        }
    }

    fn root(&mut self, root: &Root) {
        let Ok(listing) = std::fs::read_dir(&root.path) else {
            return;
        };
        let mut names: Vec<PathBuf> = listing
            .flatten()
            .take(MAX_ROOT_ENTRIES.saturating_add(1))
            .map(|entry| entry.path())
            .collect();
        if names.len() > MAX_ROOT_ENTRIES {
            self.notes.push(note(
                &root.path,
                format!("reading the first {MAX_ROOT_ENTRIES} entries"),
            ));
            names.truncate(MAX_ROOT_ENTRIES);
        }
        names.sort();
        for path in names {
            if self.skills.len() >= MAX_SKILLS {
                self.notes
                    .push(note(&root.path, format!("capped at {MAX_SKILLS} skills")));
                return;
            }
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if name == ".system" {
                self.system(&path, root);
            } else if !name.starts_with('.') && path.is_dir() {
                self.ingest(&path, root, false);
            } else if !name.starts_with('.') && path.is_symlink() && !path.exists() {
                self.notes.push(note(&path, "broken symlink"));
            }
        }
    }

    /// Codex's `.system`: the skills it ships, one level down.
    fn system(&mut self, path: &Path, root: &Root) {
        let Ok(listing) = std::fs::read_dir(path) else {
            self.notes.push(note(path, "unreadable"));
            return;
        };
        let mut children: Vec<PathBuf> = listing
            .flatten()
            .take(MAX_ROOT_ENTRIES)
            .map(|entry| entry.path())
            .filter(|child| child.is_dir())
            .collect();
        children.sort();
        for child in children {
            self.ingest(&child, root, true);
        }
    }

    fn ingest(&mut self, path: &Path, root: &Root, bundled: bool) {
        let real = match std::fs::canonicalize(path) {
            Ok(real) => real,
            Err(error) => {
                self.notes.push(note(path, format!("unreadable, {error}")));
                return;
            }
        };
        if let Some(existing) = self.skills.get_mut(&real) {
            merge(existing, path, root, self.claude, self.context);
            return;
        }
        let text = match read::text(&path.join("SKILL.md"), read::MAX_READ) {
            Ok(text) => text,
            Err(ReadError::Absent) => {
                self.notes.push(note(path, "directory without SKILL.md"));
                return;
            }
            Err(error) => {
                self.notes
                    .push(note(&path.join("SKILL.md"), error.to_string()));
                return;
            }
        };
        let skill = self.build(&Found {
            path,
            real: &real,
            root,
            bundled,
            text: &text,
        });
        self.skills.insert(real, skill);
    }
}

/// One folder found in a root, with its `SKILL.md` read.
struct Found<'a> {
    path: &'a Path,
    real: &'a Path,
    root: &'a Root,
    bundled: bool,
    text: &'a str,
}

/// What the frontmatter says, in the shape the record needs.
struct Declared {
    dir_name: String,
    display: String,
    version: Option<String>,
    description: String,
    when_to_use: String,
    hint: Option<String>,
}

fn declared(fm: &Frontmatter, path: &Path) -> Declared {
    let dir_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let one_line = |key: &str| {
        fm.text(key)
            .unwrap_or("")
            .replace('\n', " ")
            .trim()
            .to_owned()
    };
    let display = fm
        .text("name")
        .filter(|name| !name.is_empty())
        .unwrap_or(&dir_name)
        .to_owned();
    let version = fm
        .text("version")
        .or_else(|| fm.nested("metadata", "version"))
        .filter(|version| !version.is_empty())
        .map(|version| read::clip(version, 32));
    Declared {
        display: read::clip(&display, 128),
        version,
        description: one_line("description"),
        when_to_use: one_line("when_to_use"),
        hint: fm
            .text("argument-hint")
            .filter(|hint| !hint.is_empty())
            .map(|hint| read::clip(hint, 400)),
        dir_name: read::clip(&dir_name, 128),
    }
}

impl Walk<'_> {
    fn build(&self, found: &Found<'_>) -> Skill {
        let fm = frontmatter::parse(found.text);
        let names = declared(&fm, found.path);
        let plugin = found.root.plugin.as_ref();
        let scope = if found.bundled {
            Scope::Bundled
        } else {
            found.root.scope
        };
        let measure = reclaim::size::measure(found.real).ok();
        let real_text = found.real.to_string_lossy();
        let taxonomy = classify::classify(&Facts {
            name: &names.display,
            description: &names.description,
            path: &real_text,
            official: self.claude.official_category(&names.dir_name),
            authored: fm.nested("metadata", "agent-skills.category"),
        });
        let mut skill = Skill {
            key: format!("skill:{}", found.real.display()),
            real_path: found.real.to_path_buf(),
            declared_version: names.version.clone(),
            description: read::clip(&names.description, 1024),
            content_hash: hash::folder(found.real),
            bytes: measure.map_or(0, |m| m.bytes),
            modified: measure.map(|m| m.newest_change).filter(|at| *at > 0),
            scope,
            mounts: Vec::new(),
            agents: Vec::new(),
            state: Vec::new(),
            invocation: Vec::new(),
            arguments: names.hint.as_deref().map(arguments).unwrap_or_default(),
            argument_hint: names.hint.clone(),
            tokens: tokens(&names, self.options.divisor),
            usage: self.claude.usage(&names.dir_name, &names.display),
            taxonomy,
            origin: plugin.map(|plugin| PluginOrigin {
                plugin: plugin.name.clone(),
                marketplace: plugin.marketplace.clone(),
                installed_sha: plugin.sha.clone(),
            }),
            attention: attention(&fm, &names),
            drift_peers: Vec::new(),
            variant_peers: Vec::new(),
            builtin: found.bundled || scope == Scope::Bundled,
            synced_from: self.sync.synced_from(&names.dir_name),
            display_name: names.display,
            dir_name: names.dir_name,
        };
        merge(
            &mut skill,
            found.path,
            found.root,
            self.claude,
            self.context,
        );
        skill
    }
}

fn attention(fm: &Frontmatter, names: &Declared) -> Vec<Attention> {
    let mut out = Vec::new();
    if names.display != names.dir_name {
        out.push(Attention::NameMismatch);
    }
    if names.description.is_empty() {
        out.push(Attention::NoDescription);
    }
    if names.description.chars().count() > 1024 {
        out.push(Attention::LongDescription);
    }
    if fm.unquoted_colon {
        out.push(Attention::InvalidYaml);
    }
    out
}

/// The listing's cost: name, description and `when_to_use` joined by spaces,
/// divided by `divisor`, rounded half up.
#[must_use]
fn tokens(names: &Declared, divisor: u32) -> Tokens {
    let parts = [
        names.dir_name.as_str(),
        names.description.as_str(),
        names.when_to_use.as_str(),
    ];
    let joined: Vec<&str> = parts.into_iter().filter(|part| !part.is_empty()).collect();
    let chars = u64::try_from(joined.join(" ").chars().count()).unwrap_or(u64::MAX);
    let divisor = divisor.max(1);
    let doubled = chars.saturating_mul(2).saturating_add(u64::from(divisor));
    Tokens {
        always_on: doubled
            .checked_div(u64::from(divisor).saturating_mul(2))
            .unwrap_or(0),
        chars,
        divisor,
    }
}

/// Adds the mounts, agents, states and invocations `root` gives a skill.
fn merge(skill: &mut Skill, path: &Path, root: &Root, claude: &ClaudeState, context: &Context) {
    let link = path.is_symlink();
    for agent in &root.agents {
        let mount = Mount {
            agent: *agent,
            path: path.to_path_buf(),
            link,
        };
        if !skill.mounts.contains(&mount) {
            skill.mounts.push(mount);
        }
        if skill.agents.contains(agent) {
            continue;
        }
        skill.agents.push(*agent);
        let plugin = root.plugin.as_ref().map(|plugin| plugin.id.as_str());
        skill
            .state
            .push(state(*agent, skill, plugin, claude, context));
        if let Some(text) = invocation(*agent, skill, root) {
            skill.invocation.push(Invocation {
                agent: *agent,
                text,
            });
        }
    }
}

fn state(
    agent: Agent,
    skill: &Skill,
    plugin: Option<&str>,
    claude: &ClaudeState,
    context: &Context,
) -> AgentState {
    let (value, file) = match agent {
        Agent::Claude => (
            claude.skill_value(&skill.dir_name, &skill.display_name, plugin),
            Some(claude.settings_file.clone()),
        ),
        Agent::Opencode => ("allow".to_owned(), Some(opencode_file(context))),
        Agent::Codex => (
            "enabled".to_owned(),
            Some(context.home.join(".codex/config.toml")),
        ),
        Agent::Pi => (
            "enabled".to_owned(),
            Some(context.home.join(".pi/agent/settings.json")),
        ),
        Agent::Cursor | Agent::Grok | Agent::Qwen | Agent::Antigravity => {
            ("enabled".to_owned(), None)
        }
    };
    AgentState { agent, value, file }
}

/// The config file OpenCode loads: `opencode.jsonc` where it is there,
/// since it wins over `opencode.json` beside it.
#[must_use]
pub fn opencode_file(context: &Context) -> PathBuf {
    let dir = roots::opencode_dir(context);
    let jsonc = dir.join("opencode.jsonc");
    if jsonc.symlink_metadata().is_ok() {
        jsonc
    } else {
        dir.join("opencode.json")
    }
}

/// The command in each agent's spelling. Only Claude Code keys by the
/// directory, and a plugin's skill is addressed through its plugin.
fn invocation(agent: Agent, skill: &Skill, root: &Root) -> Option<String> {
    let name = &skill.display_name;
    match (agent, root.plugin.as_ref()) {
        (Agent::Claude, Some(plugin)) => Some(format!("/{}:{}", plugin.name, skill.dir_name)),
        (Agent::Claude, None) => Some(format!("/{}", skill.dir_name)),
        (Agent::Opencode | Agent::Cursor, _) => Some(format!("/{name}")),
        (Agent::Codex, _) => Some(format!("${name}")),
        (Agent::Pi, _) => Some(format!("/skill:{name}")),
        (Agent::Grok | Agent::Qwen | Agent::Antigravity, _) => None,
    }
}

/// The arguments documented in `argument-hint`: each bracketed run is one,
/// and `|`, `·` or `,` separate its choices. Offered only where at least one
/// argument is a choice.
#[must_use]
pub fn arguments(hint: &str) -> Vec<Argument> {
    let mut groups: Vec<&str> = hint
        .split(['[', '<'])
        .skip(1)
        .filter_map(|run| run.split_once([']', '>']).map(|(inside, _)| inside))
        .take(6)
        .collect();
    if groups.is_empty() {
        groups.push(hint);
    }
    let mut out = Vec::new();
    for group in groups {
        let mut options: Vec<String> = Vec::new();
        for piece in group.split(['|', '\u{b7}', ',']).take(64) {
            let piece = piece.trim().trim_matches(['*', '`', '"', '\'']);
            let token = piece.len() <= 32
                && piece.starts_with(|ch: char| ch.is_ascii_alphanumeric())
                && piece
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || "._-".contains(ch));
            if token && !options.iter().any(|known| known == piece) {
                options.push(piece.to_owned());
            }
        }
        match options.len() {
            0 => {}
            1 => out.push(Argument::Value {
                label: options.remove(0),
            }),
            _ => out.push(Argument::Choice { options }),
        }
    }
    if out
        .iter()
        .any(|argument| matches!(argument, Argument::Choice { .. }))
    {
        out
    } else {
        Vec::new()
    }
}

/// Marks copies of one name that differ: the same declared version is one
/// release built two ways (`variant_peers`), anything else is drift.
pub fn mark_drift(skills: &mut [Skill]) {
    let mut by_name: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (index, skill) in skills.iter().enumerate() {
        by_name
            .entry(skill.dir_name.clone())
            .or_default()
            .push(index);
    }
    for group in by_name.values().filter(|group| group.len() > 1) {
        let members: Vec<&Skill> = group
            .iter()
            .filter_map(|index| skills.get(*index))
            .collect();
        let first = members.first().map(|skill| skill.content_hash.clone());
        if members
            .iter()
            .all(|skill| Some(&skill.content_hash) == first.as_ref())
        {
            continue;
        }
        let version = members
            .first()
            .and_then(|skill| skill.declared_version.clone());
        let same_release = version.is_some()
            && members
                .iter()
                .all(|skill| skill.declared_version == version);
        let paths: Vec<PathBuf> = members
            .iter()
            .map(|skill| skill.real_path.clone())
            .collect();
        for index in group {
            let Some(skill) = skills.get_mut(*index) else {
                continue;
            };
            let peers: Vec<PathBuf> = paths
                .iter()
                .filter(|path| **path != skill.real_path)
                .cloned()
                .collect();
            if same_release {
                skill.variant_peers = peers;
            } else {
                if !skill.attention.contains(&Attention::Drift) {
                    skill.attention.push(Attention::Drift);
                }
                skill.drift_peers = peers;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argument_hints_become_choices_only_where_there_is_a_choice() {
        let found = arguments("[shape \u{b7} audit|critique] [target]");
        assert_eq!(
            found,
            vec![
                Argument::Choice {
                    options: vec!["shape".into(), "audit".into(), "critique".into()]
                },
                Argument::Value {
                    label: "target".into()
                },
            ]
        );
        assert_eq!(arguments("[issue-number]"), Vec::<Argument>::new());
        assert_eq!(arguments("add|remove").len(), 1);
    }

    #[test]
    fn the_estimate_rounds_half_up() {
        let names = Declared {
            dir_name: "ab".into(),
            display: "ab".into(),
            version: None,
            description: "cdefg".into(),
            when_to_use: String::new(),
            hint: None,
        };
        assert_eq!(
            tokens(&names, 4),
            Tokens {
                always_on: 2,
                chars: 8,
                divisor: 4
            }
        );
        let names = Declared {
            description: "cdefgh".into(),
            ..names
        };
        assert_eq!(tokens(&names, 4).always_on, 2);
        let names = Declared {
            description: "cdefghij".into(),
            ..names
        };
        assert_eq!(tokens(&names, 4).always_on, 3);
    }
}
