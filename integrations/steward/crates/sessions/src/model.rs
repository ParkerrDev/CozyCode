//! The shapes the panel, the command line and the MCP server read: a
//! conversation, how much context it holds, how it can be taken away, and the
//! filter and sort a listing takes.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The program a conversation belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Tool {
    /// Claude Code, `~/.claude/projects`.
    ClaudeCode,
    /// Codex, `~/.codex`.
    Codex,
    /// T3 Code, `~/.t3/userdata`.
    T3Code,
    /// `OpenCode`, `~/.local/share/opencode`.
    OpenCode,
    /// Cursor: the editor and the cursor-agent command line.
    Cursor,
    /// Antigravity's command line, `~/.gemini/antigravity-cli`.
    Antigravity,
    /// Gemini's command line, `~/.gemini/tmp`.
    GeminiCli,
    /// Grok's command line, `~/.grok`.
    Grok,
    /// GitHub Copilot's command line, `~/.copilot`.
    Copilot,
    /// Qwen Code, `~/.qwen`.
    Qwen,
    /// Kimi's command line, `~/.kimi`.
    Kimi,
    /// Pi, `~/.pi/agent`.
    Pi,
    /// Zed's agent panel.
    Zed,
    /// Aider's chat history files in repositories.
    Aider,
    /// A `ChatGPT` data export in Downloads.
    ChatGpt,
}

impl Tool {
    /// Every tool, for listing.
    pub const ALL: [Self; 15] = [
        Self::ClaudeCode,
        Self::Codex,
        Self::T3Code,
        Self::OpenCode,
        Self::Cursor,
        Self::Antigravity,
        Self::GeminiCli,
        Self::Grok,
        Self::Copilot,
        Self::Qwen,
        Self::Kimi,
        Self::Pi,
        Self::Zed,
        Self::Aider,
        Self::ChatGpt,
    ];

    /// The name used in ids and JSON.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
            Self::T3Code => "t3-code",
            Self::OpenCode => "open-code",
            Self::Cursor => "cursor",
            Self::Antigravity => "antigravity",
            Self::GeminiCli => "gemini-cli",
            Self::Grok => "grok",
            Self::Copilot => "copilot",
            Self::Qwen => "qwen",
            Self::Kimi => "kimi",
            Self::Pi => "pi",
            Self::Zed => "zed",
            Self::Aider => "aider",
            Self::ChatGpt => "chat-gpt",
        }
    }

    /// The name a person reads.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
            Self::T3Code => "T3 Code",
            Self::OpenCode => "OpenCode",
            Self::Cursor => "Cursor",
            Self::Antigravity => "Antigravity",
            Self::GeminiCli => "Gemini CLI",
            Self::Grok => "Grok",
            Self::Copilot => "Copilot CLI",
            Self::Qwen => "Qwen Code",
            Self::Kimi => "Kimi",
            Self::Pi => "Pi",
            Self::Zed => "Zed",
            Self::Aider => "Aider",
            Self::ChatGpt => "ChatGPT",
        }
    }

    /// The tool with this name, if there is one.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.as_str() == text)
    }
}

/// How much context a conversation holds: what its latest turn sent to the
/// model.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextSize {
    /// Input tokens.
    pub tokens: u64,
    /// Whether this is an estimate from the length of its text (four
    /// characters a token), because the tool records no usage.
    pub estimated: bool,
}

/// How a conversation can be taken away.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "how", rename_all = "kebab-case")]
pub enum Removal {
    /// Its files go to the Trash, from where they can be put back.
    Trash,
    /// Its rows are removed from the tool's database by [`crate::forget()`],
    /// after a backup, and any files it has go to the Trash.
    Forget,
    /// Not offered: the reason says why, and where to delete it instead.
    ReportOnly { why: String },
}

/// One conversation in one tool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Conversation {
    /// The tool it is in.
    pub tool: Tool,
    /// The tool's own id for it.
    pub id: String,
    /// The tool's own title, or the first prompt cut to 80 characters.
    pub title: String,
    /// The folder it worked in, where the tool records one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// When it began, in seconds since the epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<i64>,
    /// When anything last happened in it, in seconds since the epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_activity: Option<i64>,
    /// Messages from the person and the agent (tool results not counted).
    pub messages: u64,
    /// Whether only part of it was read (a bound was hit), so `messages` is a
    /// floor.
    pub partial: bool,
    /// Bytes on disk: its files, and its rows where it lives in a database.
    pub bytes: u64,
    /// How much context it holds.
    pub context: ContextSize,
    /// The conversation it was started from, for a subagent's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Its own files and folders.
    pub files: Vec<PathBuf>,
    /// The database its rows are in, for one kept in a database.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<PathBuf>,
    /// How it can be taken away.
    pub removal: Removal,
    /// A sample of what the person asked, for similarity. Never shown.
    #[serde(skip)]
    pub prompts: String,
}

impl Conversation {
    /// `<tool>:<id>`, unique on the machine.
    #[must_use]
    pub fn key(&self) -> String {
        format!("{}:{}", self.tool.as_str(), self.id)
    }

    /// Days since anything happened in it, if that is known.
    #[must_use]
    pub fn idle_days(&self, now: i64) -> Option<i64> {
        self.last_activity
            .map(|last| now.saturating_sub(last).max(0) / 86_400)
    }
}

/// What a listing is sorted by.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Sort {
    /// Most recently active first.
    #[default]
    Activity,
    /// Longest idle first.
    Age,
    /// Biggest on disk first.
    Size,
    /// Most context first.
    Context,
    /// Most messages first.
    Messages,
}

/// Which conversations a listing shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Filter {
    /// Only this tool.
    pub tool: Option<Tool>,
    /// Only projects whose path contains this text.
    pub project: Option<String>,
    /// Only those idle at least this many days.
    pub min_idle_days: Option<i64>,
    /// Only those at least this many bytes on disk.
    pub min_bytes: Option<u64>,
    /// Only those holding at least this many tokens of context.
    pub min_context: Option<u64>,
    /// Leave out subagents' conversations.
    pub top_level_only: bool,
    /// The order.
    pub sort: Sort,
    /// At most this many.
    pub limit: Option<usize>,
}

/// What the integrator sets: where state is kept and what counts as stale.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    /// A conversation with no activity for this many days is stale.
    pub stale_days: i64,
    /// A workspace changed more recently than this many days is not offered.
    pub workspace_idle_days: i64,
    /// Two conversations at least this similar (0 to 1) are in one cluster.
    pub similarity: f64,
    /// A folder for the summary cache, so a second scan does not read every
    /// transcript again. None: no cache.
    pub state_dir: Option<PathBuf>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            stale_days: 30,
            workspace_idle_days: 7,
            similarity: 0.35,
            state_dir: None,
        }
    }
}

/// Conversations, and what could not be read.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Listing {
    pub conversations: Vec<Conversation>,
    /// Stores that were there but could not be read, or that hold something
    /// this crate does not understand.
    pub notes: Vec<String>,
}
