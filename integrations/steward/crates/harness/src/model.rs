//! What the usage report and the audit say, as the types the CLI, the MCP
//! server and the panel read. Every one is plain data and serialises to JSON
//! with `snake_case` keys; `schema` changes only when a field is removed or
//! changes meaning.

use serde::Serialize;
use skills::Agent;
use std::path::PathBuf;

/// The version of both reports' shapes.
pub const SCHEMA: u32 = 1;
/// Seconds in a day.
pub const DAY: i64 = 86_400;

/// A coding agent's harness: the program that runs the model and its tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Harness {
    Claude,
    Codex,
    Opencode,
    Cursor,
    Grok,
    Pi,
    Qwen,
    Antigravity,
    /// The T3 Code app, which runs several of the others.
    T3,
    /// An agent T3 Code runs over the Agent Client Protocol.
    Freebuff,
}

impl Harness {
    /// Every harness, in the order they are listed.
    pub const ALL: [Self; 10] = [
        Self::Claude,
        Self::Codex,
        Self::Opencode,
        Self::Cursor,
        Self::Grok,
        Self::Pi,
        Self::Qwen,
        Self::Antigravity,
        Self::T3,
        Self::Freebuff,
    ];

    /// The name used in JSON.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Opencode => "opencode",
            Self::Cursor => "cursor",
            Self::Grok => "grok",
            Self::Pi => "pi",
            Self::Qwen => "qwen",
            Self::Antigravity => "antigravity",
            Self::T3 => "t3",
            Self::Freebuff => "freebuff",
        }
    }

    /// The name to show a person.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
            Self::Opencode => "OpenCode",
            Self::Cursor => "Cursor",
            Self::Grok => "Grok",
            Self::Pi => "Pi",
            Self::Qwen => "Qwen Code",
            Self::Antigravity => "Antigravity",
            Self::T3 => "T3 Code",
            Self::Freebuff => "Freebuff",
        }
    }

    /// The agent the skills inventory knows it as, where it knows it.
    #[must_use]
    pub fn agent(self) -> Option<Agent> {
        match self {
            Self::Claude => Some(Agent::Claude),
            Self::Codex => Some(Agent::Codex),
            Self::Opencode => Some(Agent::Opencode),
            Self::Cursor => Some(Agent::Cursor),
            Self::Grok => Some(Agent::Grok),
            Self::Pi => Some(Agent::Pi),
            Self::Qwen => Some(Agent::Qwen),
            Self::Antigravity => Some(Agent::Antigravity),
            Self::T3 | Self::Freebuff => None,
        }
    }

    /// The harness with this name.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|harness| harness.as_str() == text)
    }
}

/// A count over the last 7, 30 and 90 days and over all time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Windows {
    pub d7: u64,
    pub d30: u64,
    pub d90: u64,
    pub all: u64,
}

impl Windows {
    /// Adds `n` to every window an event `age_days` old falls in.
    pub fn add(&mut self, age_days: i64, n: u64) {
        self.all = self.all.saturating_add(n);
        if age_days < 90 {
            self.d90 = self.d90.saturating_add(n);
        }
        if age_days < 30 {
            self.d30 = self.d30.saturating_add(n);
        }
        if age_days < 7 {
            self.d7 = self.d7.saturating_add(n);
        }
    }

    /// Adds another count window by window.
    pub fn merge(&mut self, other: &Self) {
        self.d7 = self.d7.saturating_add(other.d7);
        self.d30 = self.d30.saturating_add(other.d30);
        self.d90 = self.d90.saturating_add(other.d90);
        self.all = self.all.saturating_add(other.all);
    }

    /// Each window divided by the token divisor, rounded down.
    #[must_use]
    pub fn tokens(&self, divisor: u64) -> Self {
        let div = |n: u64| n.checked_div(divisor).unwrap_or(0);
        Self {
            d7: div(self.d7),
            d30: div(self.d30),
            d90: div(self.d90),
            all: div(self.all),
        }
    }
}

/// Calls, the bytes their results put into context, and the newest call.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Use {
    pub calls: Windows,
    pub result_bytes: Windows,
    /// `result_bytes` divided by the divisor.
    pub result_tokens: Windows,
    /// Seconds since the epoch.
    pub last_used: Option<i64>,
}

impl Use {
    /// Adds another use.
    pub fn merge(&mut self, other: &Self) {
        self.calls.merge(&other.calls);
        self.result_bytes.merge(&other.result_bytes);
        self.result_tokens.merge(&other.result_tokens);
        self.last_used = self.last_used.max(other.last_used);
    }
}

/// One harness's share of a server's, tool's or skill's use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ByHarness {
    pub harness: Harness,
    #[serde(flatten)]
    pub usage: Use,
}

/// One MCP tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ToolUse {
    pub tool: String,
    #[serde(flatten)]
    pub usage: Use,
    pub by_harness: Vec<ByHarness>,
}

/// What a server's tool definitions cost on a turn that loads them.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct Definitions {
    /// Tools known.
    pub tools: u32,
    /// Of those, the ones whose definition's length is known; a harness that
    /// loads tools on demand may have written down only the others' names.
    pub measured: u32,
    /// Characters of the definitions (name, description and input schema as
    /// JSON).
    pub chars: u64,
    /// `chars` divided by the divisor: what every turn pays when the
    /// harness loads the definitions up front.
    pub tokens: u64,
    /// What a turn pays when the harness lists only the names and loads a
    /// definition on demand, as Claude Code's tool search does.
    pub deferred_tokens: u64,
    /// `tools/list` (asked of the server), `transcripts` (definitions a
    /// harness wrote into its transcripts, maybe not all of them) or `none`.
    pub source: String,
    /// When `tools/list` last answered, in seconds since the epoch.
    pub fetched_at: Option<i64>,
    /// Why `tools/list` gave nothing, where it was asked.
    pub error: Option<String>,
}

/// One MCP server: its calls, by tool and by harness, and its cost.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ServerUse {
    pub server: String,
    /// Whether some agent's config declares it; `false` for a server seen
    /// only in transcripts (one since removed, or one a harness adds itself).
    pub configured: bool,
    /// The agents whose configs declare it.
    pub agents: Vec<Agent>,
    #[serde(flatten)]
    pub usage: Use,
    pub by_harness: Vec<ByHarness>,
    pub tools: Vec<ToolUse>,
    pub definitions: Definitions,
}

/// How a skill was invoked, counted per source.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Invocations {
    /// The harness's skill tool: Claude Code's `Skill`, OpenCode's `skill`.
    pub tool: Windows,
    /// Its `SKILL.md` read through a file or shell tool.
    pub read: Windows,
    /// `/name` or `$name` typed in a prompt.
    pub mention: Windows,
    pub total: Windows,
    pub last_used: Option<i64>,
}

impl Invocations {
    /// Adds another harness's or source's count.
    pub fn merge(&mut self, other: &Self) {
        self.tool.merge(&other.tool);
        self.read.merge(&other.read);
        self.mention.merge(&other.mention);
        self.total.merge(&other.total);
        self.last_used = self.last_used.max(other.last_used);
    }
}

/// One harness's invocations of a skill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SkillByHarness {
    pub harness: Harness,
    #[serde(flatten)]
    pub invocations: Invocations,
}

/// A file beside a skill's `SKILL.md` that a harness read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reference {
    /// The path inside the skill's folder.
    pub path: String,
    pub reads: u64,
    /// Its size on disk divided by the divisor, where it is still there.
    pub tokens: Option<u64>,
}

/// What a skill costs in context.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct SkillCost {
    /// Its listing, on every turn of every agent that loads it.
    pub always_on_tokens: u64,
    /// `SKILL.md`, each time it is invoked.
    pub body_tokens: u64,
    /// The reference files it was seen to pull in, each counted once.
    pub reference_tokens: u64,
    pub references: Vec<Reference>,
}

/// Claude Code's own record of a skill's use, from `~/.claude.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct ClaudeCounter {
    pub count: u64,
    pub last_used_at: Option<i64>,
}

/// One skill by name, over every copy of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SkillUse {
    pub skill: String,
    /// Whether a skill of this name is installed now.
    pub installed: bool,
    pub agents: Vec<Agent>,
    #[serde(flatten)]
    pub invocations: Invocations,
    pub by_harness: Vec<SkillByHarness>,
    pub claude_counter: ClaudeCounter,
    pub cost: SkillCost,
}

/// What was read from one harness's transcripts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HarnessRead {
    pub harness: Harness,
    /// Transcripts or databases found.
    pub sources: u64,
    /// Of those, read again because they changed since the last scan.
    pub reread: u64,
    pub tool_calls: Windows,
    pub mcp_calls: Windows,
    pub skill_invocations: Windows,
    pub first_event: Option<i64>,
    pub last_event: Option<i64>,
    /// What this harness's format does not say, so is not counted.
    pub gaps: Vec<String>,
}

/// One harness's always-on cost: what every turn pays before any work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct AlwaysOn {
    pub harness: Harness,
    /// The listings of the skills it loads.
    pub skills: u64,
    /// The tool definitions of the MCP servers it has, loaded up front.
    pub mcp_definitions: u64,
    /// The same servers' tools listed by name only, as a harness that loads
    /// definitions on demand (Claude Code's tool search) pays instead.
    pub mcp_deferred: u64,
    /// Its global instructions file.
    pub instructions: u64,
    /// Skills, definitions loaded up front and instructions: the most a
    /// turn pays.
    pub total: u64,
}

/// The usage report's headline numbers.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct UsageTotals {
    /// Harnesses with at least one transcript read.
    pub harnesses: u32,
    /// MCP servers configured, and seen in transcripts.
    pub mcp_servers: u32,
    pub mcp_servers_used: Windows,
    pub mcp_calls: Windows,
    pub mcp_result_tokens: Windows,
    /// Skills installed.
    pub skills: u32,
    pub skills_used: Windows,
    pub skill_invocations: Windows,
    pub always_on: Vec<AlwaysOn>,
}

/// Something that was not read, or not read whole.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Note {
    pub what: String,
    pub detail: String,
}

/// Every harness's use of MCP servers and skills, from its transcripts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UsageReport {
    pub schema: u32,
    pub generated_at: i64,
    /// The token estimate's divisor.
    pub divisor: u32,
    pub totals: UsageTotals,
    /// Most called first; servers never called are last.
    pub mcp: Vec<ServerUse>,
    /// Most invoked first; skills never invoked are last.
    pub skills: Vec<SkillUse>,
    pub harnesses: Vec<HarnessRead>,
    pub notes: Vec<Note>,
}

/// A global instructions file, and where it really is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Instructions {
    /// The file the harness reads.
    pub path: PathBuf,
    pub exists: bool,
    pub symlink: bool,
    /// Where it resolves to.
    pub resolves_to: Option<PathBuf>,
    /// Whether it resolves to the shared file.
    pub shared: bool,
    pub bytes: u64,
    pub tokens: u64,
}

/// One provider T3 Code is set up to run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct T3Provider {
    pub id: String,
    pub driver: String,
    pub enabled: bool,
    /// The program it starts, where the settings name one.
    pub program: Option<PathBuf>,
}

/// A file in T3 Code's own config folder for a provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct T3Copy {
    pub path: PathBuf,
    pub symlink: bool,
    pub target: Option<PathBuf>,
    /// The harness's own file of that name.
    pub system_copy: Option<PathBuf>,
    /// Whether it is a link to `system_copy`.
    pub linked: bool,
}

/// One installed harness, as it is set up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HarnessSetup {
    pub harness: Harness,
    pub label: &'static str,
    pub installed: bool,
    pub binary: Option<PathBuf>,
    pub binary_resolves_to: Option<PathBuf>,
    pub config_dir: Option<PathBuf>,
    pub config_present: bool,
    pub instructions: Option<Instructions>,
    /// Its MCP servers, by name.
    pub mcp_servers: Vec<String>,
    /// Its skills, by name.
    pub skills: Vec<String>,
    /// Of those, the ones whose listing is in its prompt.
    pub skills_loaded: u32,
    pub always_on: AlwaysOn,
    pub running: bool,
    /// For T3 Code: the providers it runs.
    pub providers: Vec<T3Provider>,
    /// For T3 Code: its own config copies.
    pub copies: Vec<T3Copy>,
    /// What steward does not know about this harness's setup.
    pub unknown: Vec<String>,
}

/// One way the harnesses differ.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Drift {
    /// Some harnesses have this MCP server and others do not.
    McpMissing {
        subject: String,
        has: Vec<Harness>,
        lacks: Vec<Harness>,
    },
    /// Some harnesses have this skill and others do not.
    SkillMissing {
        subject: String,
        has: Vec<Harness>,
        lacks: Vec<Harness>,
    },
    /// A harness's instructions file is not the shared one.
    InstructionsNotShared {
        harness: Harness,
        path: PathBuf,
        resolves_to: Option<PathBuf>,
    },
    /// A harness has no global instructions file.
    InstructionsMissing { harness: Harness, path: PathBuf },
    /// A file in T3 Code's config copy is not a link to the harness's own.
    T3CopyNotLinked {
        path: PathBuf,
        system_copy: Option<PathBuf>,
    },
}

/// The audit's headline numbers.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct AuditTotals {
    /// Harnesses steward knows of.
    pub harnesses: u32,
    pub installed: u32,
    /// MCP servers in any config.
    pub mcp_servers: u32,
    /// Skills installed, by name.
    pub skills: u32,
    pub drift: u32,
    pub always_on: Vec<AlwaysOn>,
}

/// Every harness on the machine, as it is set up, and where they drift.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AuditReport {
    pub schema: u32,
    pub generated_at: i64,
    pub divisor: u32,
    /// The instructions file the harnesses are meant to share.
    pub shared_instructions: PathBuf,
    pub totals: AuditTotals,
    pub harnesses: Vec<HarnessSetup>,
    pub drift: Vec<Drift>,
    pub notes: Vec<Note>,
}
