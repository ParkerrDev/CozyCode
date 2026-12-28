//! What the inventory says, as the types the CLI, the MCP server and the
//! panel read. Every one is plain data and serialises to JSON with
//! `snake_case` keys.

use serde::Serialize;
use std::path::PathBuf;

/// A coding agent that loads skills or MCP servers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Agent {
    Claude,
    Opencode,
    Codex,
    Cursor,
    Pi,
    Grok,
    Qwen,
    Antigravity,
}

impl Agent {
    /// Every agent, in the order they are listed.
    pub const ALL: [Self; 8] = [
        Self::Claude,
        Self::Opencode,
        Self::Codex,
        Self::Cursor,
        Self::Pi,
        Self::Grok,
        Self::Qwen,
        Self::Antigravity,
    ];

    /// The name used in JSON and on the command line.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Opencode => "opencode",
            Self::Codex => "codex",
            Self::Cursor => "cursor",
            Self::Pi => "pi",
            Self::Grok => "grok",
            Self::Qwen => "qwen",
            Self::Antigravity => "antigravity",
        }
    }

    /// The name to show a person.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Opencode => "OpenCode",
            Self::Codex => "Codex",
            Self::Cursor => "Cursor",
            Self::Pi => "Pi",
            Self::Grok => "Grok",
            Self::Qwen => "Qwen Code",
            Self::Antigravity => "Antigravity",
        }
    }

    /// What its process calls itself in `/proc/<pid>/comm`.
    #[must_use]
    pub fn comm(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Opencode => "opencode",
            Self::Codex => "codex",
            Self::Cursor => "cursor-agent",
            Self::Pi => "pi",
            Self::Grok => "grok",
            Self::Qwen => "qwen",
            Self::Antigravity => "agy",
        }
    }

    /// The agent with this name, if there is one.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|agent| agent.as_str() == text)
    }
}

/// Who put a skill root's contents there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Scope {
    /// The person, in one agent's own folder.
    User,
    /// The person, in `~/.agents`, which several agents read.
    Shared,
    /// An agent fetched it: OpenCode's `skills.urls`, Cursor's cloud skills.
    Fetched,
    /// The agent shipped it: Codex's `.system`, Cursor's `skills-cursor`.
    Bundled,
    /// A Claude Code plugin brought it.
    Plugin,
}

/// One place a skill is reached from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Mount {
    pub agent: Agent,
    /// The entry in the root: the folder itself, or a link to it.
    pub path: PathBuf,
    /// Whether that entry is a symbolic link.
    pub link: bool,
}

/// What one agent has a skill set to, and in which file that is said.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentState {
    pub agent: Agent,
    /// `on`, `off`, `name-only` or `user-invocable-only` for Claude Code;
    /// `allow` for OpenCode; `enabled` for the agents with no switch.
    pub value: String,
    /// The file the state is kept in, where the agent has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<PathBuf>,
}

impl AgentState {
    /// Whether the skill's listing is in this agent's prompt.
    #[must_use]
    pub fn loaded(&self) -> bool {
        self.value != "off"
    }
}

/// The command that invokes a skill, in one agent's spelling.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Invocation {
    pub agent: Agent,
    pub text: String,
}

/// One positional argument a skill documents in `argument-hint`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Argument {
    /// A value to pick from these.
    Choice { options: Vec<String> },
    /// A placeholder to type: `[issue-number]`.
    Value { label: String },
}

/// What a skill's listing adds to every turn, estimated the way Claude
/// Code's extensions browser does: the name, description and `when_to_use`
/// joined by spaces, divided by the divisor, rounded half up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Tokens {
    pub always_on: u64,
    pub chars: u64,
    pub divisor: u32,
}

/// How often Claude Code says a skill was used, from `~/.claude.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct Usage {
    pub count: u64,
    /// Seconds since the epoch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<i64>,
    /// Whether Claude Code keeps a record for it at all.
    pub tracked: bool,
}

/// Which shelf a skill was guessed onto, and how.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Taxonomy {
    pub category: String,
    /// `high`, `medium`, `low`, `authored` or `unclassified`.
    pub confidence: String,
    /// `marketplace`, `path`, `frontmatter`, `keywords` or `none`.
    pub classifier: String,
    pub tags: Vec<String>,
}

/// Something about a row worth a person's look.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Attention {
    /// Another copy of the name has different content and another version.
    Drift,
    /// The frontmatter has an unquoted colon.
    InvalidYaml,
    /// The directory and the declared name differ.
    NameMismatch,
    /// No description.
    NoDescription,
    /// The description is over 1024 characters.
    LongDescription,
    /// An MCP server's stored token has expired.
    NeedsAuth,
    /// A skill is installed more than once and costs tokens twice.
    Duplicate,
}

impl Attention {
    /// How much it matters: 3 two agents run different code, 2 something is
    /// wrong, 1 cosmetic. The panel's "needs attention" filter is 2 and up.
    #[must_use]
    pub fn severity(self) -> u8 {
        match self {
            Self::Drift | Self::InvalidYaml => 3,
            Self::NameMismatch | Self::NoDescription | Self::NeedsAuth | Self::Duplicate => 2,
            Self::LongDescription => 1,
        }
    }

    /// What it means, in a sentence.
    #[must_use]
    pub fn phrase(self) -> &'static str {
        match self {
            Self::Drift => {
                "Another copy of this skill has different content, so two agents are running different code"
            }
            Self::InvalidYaml => "The frontmatter has an unquoted colon",
            Self::NameMismatch => {
                "The frontmatter name and the directory name disagree, so the agents call it two things"
            }
            Self::NoDescription => "No description, so the agent has nothing to match on",
            Self::LongDescription => "The description is over 1024 characters",
            Self::NeedsAuth => "The stored token has expired",
            Self::Duplicate => "Installed more than once, so some agent reads it twice",
        }
    }
}

/// Where a skill came from, on the one kind of row that can say: a skill
/// inside a Claude Code plugin, whose install commit Claude Code records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PluginOrigin {
    pub plugin: String,
    pub marketplace: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed_sha: Option<String>,
}

/// One skill: one folder on disk, however many roots reach it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Skill {
    /// `skill:<real path>`, stable from one scan to the next.
    pub key: String,
    pub real_path: PathBuf,
    pub dir_name: String,
    pub display_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub declared_version: Option<String>,
    /// The description the agents read, at most 1024 characters.
    pub description: String,
    /// `sha256:` and 16 hex digits over `SKILL.md` and every file beside it.
    pub content_hash: String,
    /// Bytes the folder takes on disk.
    pub bytes: u64,
    /// The newest change to anything in it, in seconds since the epoch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified: Option<i64>,
    pub scope: Scope,
    pub mounts: Vec<Mount>,
    pub agents: Vec<Agent>,
    pub state: Vec<AgentState>,
    pub invocation: Vec<Invocation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub argument_hint: Option<String>,
    pub arguments: Vec<Argument>,
    pub tokens: Tokens,
    pub usage: Usage,
    pub taxonomy: Taxonomy,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<PluginOrigin>,
    pub attention: Vec<Attention>,
    /// Other copies of the name whose content and version differ.
    pub drift_peers: Vec<PathBuf>,
    /// Other copies of the name with the same version and other content: one
    /// release built for several agents.
    pub variant_peers: Vec<PathBuf>,
    /// Shipped with an agent: read-only, and hidden by default in the panel.
    pub builtin: bool,
    /// The machine whose copy agent-sync links here, or `each` where every
    /// machine keeps its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub synced_from: Option<String>,
}

/// Whether an MCP server's stored sign-in is still good.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Auth {
    Connected,
    Expired,
    Unknown,
}

/// One agent's entry for an MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct McpEntry {
    pub agent: Agent,
    /// `stdio`, `local`, `remote`, `http`, `sse`.
    pub transport: String,
    /// The command line or URL, with anything secret-shaped hidden.
    pub target: String,
    /// `None` where nothing on disk says: Claude Code's account connectors.
    pub enabled: Option<bool>,
    pub auth: Auth,
    /// `user` for a config file, `account` for a claude.ai connector.
    pub scope: String,
    /// The file it is declared in.
    pub source: PathBuf,
}

/// An MCP server by name, with every agent that loads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct McpServer {
    pub name: String,
    pub agents: Vec<Agent>,
    pub entries: Vec<McpEntry>,
    pub attention: Vec<Attention>,
    /// Whether agent-sync's hub lists it.
    pub synced: bool,
}

/// A Claude Code plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Plugin {
    /// `plugin@marketplace`, as `installed_plugins.json` keys it.
    pub id: String,
    pub name: String,
    pub marketplace: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub scope: String,
    pub enabled: bool,
    pub install_path: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed_sha: Option<String>,
    /// How many skills it brings.
    pub skills: u32,
}

/// One agent's share of it all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct AgentTotal {
    pub agent: Agent,
    /// Skills it can see.
    pub skills: u32,
    /// Of those, the ones whose listing is in its prompt.
    pub loaded: u32,
    pub mcp_servers: u32,
    /// What its skill listings add to every turn.
    pub tokens_per_turn: u64,
    /// Whether a process of it is running now.
    pub running: bool,
}

/// One row that needs a look, by its key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Flag {
    /// A skill's `key`, or `mcp:<name>`.
    pub subject: String,
    pub code: Attention,
    pub severity: u8,
    pub phrase: &'static str,
}

/// A file or folder that was looked at and could not be read, or anything
/// else worth saying about the scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Note {
    pub what: String,
    pub detail: String,
}

/// How agent-sync places one skill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SyncedSkill {
    pub name: String,
    /// The machine whose copy is the real one, where one machine owns it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// The owner's path, as the manifest writes it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The machines that keep their own copy, where each one does.
    pub each: Vec<String>,
    /// The machines it is linked on, where the manifest limits them.
    pub machines: Vec<String>,
}

/// How agent-sync places one MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SyncedMcp {
    pub name: String,
    /// `linux`, `macos` or `any`: the systems it has a way to start on.
    pub platforms: Vec<String>,
    /// The agents it is given to; empty means every agent.
    pub agents: Vec<String>,
    /// Left out quietly where its program is not installed.
    pub optional: bool,
}

/// What agent-sync manages on this machine.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct SyncReport {
    /// Whether agent-sync's hub is on this machine.
    pub present: bool,
    /// This machine's name in the manifests.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    pub skills: Vec<SyncedSkill>,
    pub mcp: Vec<SyncedMcp>,
}

/// Everything every agent loads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Inventory {
    /// When it was read, in seconds since the epoch.
    pub generated_at: i64,
    pub skills: Vec<Skill>,
    pub plugins: Vec<Plugin>,
    pub mcp: Vec<McpServer>,
    pub totals: Vec<AgentTotal>,
    pub running: Vec<Agent>,
    pub attention: Vec<Flag>,
    pub sync: SyncReport,
    pub notes: Vec<Note>,
}
