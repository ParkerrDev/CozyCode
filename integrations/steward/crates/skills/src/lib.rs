//! skills: every skill, plugin and MCP server the coding agents on this
//! machine load, what each costs on every turn, and the copies of a skill
//! nobody needs twice.
//!
//! A port of Agent Skills Manager by oliwier-xiao (MIT). [`inventory()`] reads
//! the skill roots of Claude Code, OpenCode, Codex, Cursor, Pi and Grok, the
//! shared `~/.agents` root and the skills inside Claude Code's plugins, the
//! configs that switch them, and the MCP servers each agent declares. It says
//! which agent sees each skill, what its listing adds to every turn, how to
//! invoke it in each agent's spelling, which agents are running, what needs
//! a look, and what agent-sync manages. No secret is ever reported: no
//! environment value, header, token or auth file content.
//!
//! [`Duplicates`] is the scanner `skills.duplicates`, which proposes moving
//! the redundant copies of a skill to the Trash.
//!
//! Everything here reads; nothing writes to any agent's config or skills.

#![expect(
    clippy::doc_markdown,
    reason = "OpenCode is the agent's name, written as it spells it, not code"
)]

pub mod classify;
pub mod claude;
pub mod duplicates;
pub mod frontmatter;
pub mod hash;
pub mod inventory;
pub mod jsonc;
pub mod mcp;
pub mod model;
pub mod read;
pub mod redact;
pub mod roots;
pub mod running;
pub mod sync;
pub mod walk;

pub use duplicates::Duplicates;
pub use inventory::{inventory, inventory_with};
pub use model::*;
pub use roots::{Environment, Options};

/// Every scanner this crate has, with the process's own options.
#[must_use]
pub fn scanners() -> Vec<Box<dyn reclaim::Scanner>> {
    vec![Box::new(Duplicates::default())]
}
