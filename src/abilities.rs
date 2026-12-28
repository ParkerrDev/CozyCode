//! What an agent can do in a folder beyond its own tools: the skills and
//! commands a person can call by name, and the MCP servers it starts.
//!
//! Claude and Codex are asked for their lists, as T3 Code does. The other
//! agents keep skills in folders, which are read here.
pub(crate) mod disk;
pub(crate) mod origins;
mod probe;
mod servers;
pub use servers::{ServerGroup, ServerLibrary};
mod speak;
mod stamp;
pub use stamp::Stamp;
#[cfg(test)]
mod tests;

pub(crate) use speak::speak;

use crate::Profile;
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
    sync::Mutex,
};

/// The most of one kind that is kept.
const MAX: usize = 512;

/// Where a skill comes from, in the order T3 Code names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Personal,
    Project,
    App,
    System,
    Provider,
}

impl Origin {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Personal => "Local Skill",
            Self::Project => "Project Skill",
            Self::App => "Plugin Skill",
            Self::System => "System Skill",
            Self::Provider => "Provider Skill",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skill {
    /// What a person types after `$`.
    pub name: String,
    /// What it is called where people read it, when that is not its name.
    pub title: Option<String>,
    pub detail: String,
    pub origin: Origin,
    pub path: Option<PathBuf>,
}

/// A command the agent answers to when a prompt starts with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    pub name: String,
    pub detail: String,
}

/// An MCP server an agent starts. `runs` is a program's name or a web
/// address without its path, so no key in a setting is ever shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Server {
    pub name: String,
    pub runs: String,
    pub on: bool,
    pub project: bool,
    pub source: String,
    pub other_sources: Vec<String>,
    bundled: bool,
    registration: Option<servers::Registration>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Abilities {
    pub skills: Vec<Skill>,
    pub sources: BTreeMap<String, String>,
    pub commands: Vec<Command>,
    pub servers: Vec<Server>,
    /// Why the agent's own list is missing, when it could not be read.
    pub note: Option<String>,
}

/// The skills each agent last listed. Plugins put theirs where a folder scan
/// does not look, and a prompt can name one right after it was offered.
type ListKey = (String, String, Option<PathBuf>, PathBuf);
static LISTED: Mutex<BTreeMap<ListKey, Vec<Skill>>> = Mutex::new(BTreeMap::new());

fn list_key(profile: &Profile, folder: &Path) -> ListKey {
    (
        profile.command.clone(),
        profile.name.clone(),
        profile.home.clone(),
        folder.to_owned(),
    )
}

fn listed(profile: &Profile, folder: &Path) -> Vec<Skill> {
    LISTED
        .lock()
        .ok()
        .and_then(|all| all.get(&list_key(profile, folder)).cloned())
        .unwrap_or_default()
}

/// The largest skill file that is put into a prompt.
const INSTRUCTIONS: u64 = 1024 * 1024;

impl Skill {
    /// The name a person reads.
    #[must_use]
    pub fn shown(&self) -> &str {
        self.title.as_deref().unwrap_or(&self.name)
    }

    /// How well it answers what follows `$`: the lower, the better.
    #[must_use]
    pub fn answers(&self, query: &str) -> Option<u32> {
        let own = crate::suggest::skill(&self.name, &self.detail, self.origin.label(), query);
        let title = self.title.as_deref();
        let title = title.and_then(|title| crate::suggest::title(title, query));
        own.into_iter().chain(title).min()
    }

    /// What the skill tells an agent, without the header that names it.
    /// # Errors
    /// Rejects a skill without a file, and one that is empty or too long.
    pub fn instructions(&self) -> crate::Result<String> {
        let missing =
            || crate::Error::Invalid("Choose a complete, readable local skill file.".into());
        let path = self.path.as_ref().ok_or_else(missing)?;
        let mut text = String::new();
        let read = std::fs::File::open(path)?
            .take(INSTRUCTIONS.saturating_add(1))
            .read_to_string(&mut text)?;
        let whole = u64::try_from(read).is_ok_and(|size| size <= INSTRUCTIONS);
        let body = without_header(&text).trim();
        crate::check(
            whole && !body.is_empty(),
            "Choose a complete, readable local skill file.",
        )?;
        Ok(body.to_owned())
    }
}

/// The text after the block between two `---` lines that a file opens with.
fn without_header(text: &str) -> &str {
    let whole = text.trim_start_matches('\u{feff}');
    let mut from = 0_usize;
    for (at, line) in whole.split_inclusive('\n').enumerate().take(65_536) {
        from = from.saturating_add(line.len());
        match (at, line.trim_end()) {
            (0, "---") => (),
            (0, _) => return whole,
            (_, "---" | "...") => return whole.get(from..).unwrap_or_default(),
            _ => (),
        }
    }
    whole
}

impl Abilities {
    pub(crate) fn identify(&mut self, command: &str) {
        let mut seen = std::collections::BTreeSet::new();
        let origins = origins::Origins::load();
        self.skills.retain(|s| seen.insert(s.name.to_lowercase()));
        for skill in &self.skills {
            let fallback = match (skill.origin, command) {
                (Origin::Project, _) => "Project",
                (Origin::Personal, _) => "User",
                (_, "claude") => "Claude",
                (_, "codex") => "Codex",
                (_, "opencode") => "OpenCode",
                (_, "agy") => "Antigravity",
                _ => skill.origin.label().trim_end_matches(" Skill"),
            };
            let label = skill.path.as_ref().map_or_else(
                || fallback.into(),
                |path| {
                    let real = path.canonicalize().unwrap_or_else(|_| path.clone());
                    let base = if skill.origin == Origin::Personal {
                        origins::location(path)
                    } else {
                        fallback
                    };
                    origins.label(&real, base)
                },
            );
            self.sources.insert(skill.name.clone(), label);
        }
    }
}

impl Profile {
    /// Local discovery only. A turn must never launch a second provider.
    pub(crate) fn local_abilities(&self, folder: &Path) -> Abilities {
        Abilities {
            skills: disk::skills(self, folder),
            servers: servers::read(self, folder),
            ..Abilities::default()
        }
    }

    /// The names of the servers in the agent's own settings, on or off.
    pub(crate) fn own_servers(&self, folder: &Path) -> Vec<String> {
        let all = servers::read(self, folder);
        all.into_iter().map(|s| s.name).collect()
    }

    /// What this account's agent offers in `folder`. It starts the agent's
    /// own list request where there is one, so call it on a worker thread.
    #[must_use]
    pub fn abilities(&self, folder: &Path) -> Abilities {
        let mut found = Abilities {
            servers: servers::read(self, folder),
            ..Abilities::default()
        };
        let asked = match self.command.as_str() {
            "claude" => Some(probe::claude(self, folder)),
            "codex" => Some(probe::codex(self, folder).map(|skills| (skills, Vec::new()))),
            _ => None,
        };
        match asked {
            Some(Ok((skills, commands))) => {
                found.skills = skills;
                found.commands = commands;
            }
            other => {
                found.skills = disk::skills(self, folder);
                found.note = other.and_then(Result::err).map(|e| e.to_string());
            }
        }
        found
            .servers
            .retain(|server| !crate::tools::CREDENTIAL_TOOLS.contains(&server.name.as_str()));
        found
            .skills
            .retain(|skill| !crate::tools::CREDENTIAL_TOOLS.contains(&skill.name.as_str()));
        found.identify(&self.command);
        found.skills.truncate(MAX);
        found.commands.truncate(MAX);
        if let Ok(mut all) = LISTED.lock() {
            let key = list_key(self, folder);
            if all.len() >= 32 && !all.contains_key(&key) {
                all.pop_first();
            }
            all.insert(key, found.skills.clone());
        }
        found
    }
}
