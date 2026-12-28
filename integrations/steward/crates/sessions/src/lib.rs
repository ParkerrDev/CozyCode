//! sessions: every coding agent's and chat app's conversations on this
//! machine, and the working copies agents made.
//!
//! It reads each tool's own store (Claude Code, Codex, T3 Code, `OpenCode`,
//! Cursor, Antigravity, Grok, Zed and the rest; see [`stores`]) without
//! changing it, and says for each conversation when it was last used, how
//! much disk and context it takes, and which others it is much like. It finds
//! agents' worktrees and scratch folders and what removing each would lose.
//!
//! What it offers goes through three [`reclaim::Scanner`]s
//! ([`scanners::Conversations`], [`scanners::Similar`],
//! [`scanners::Workspaces`]). Two things are done here rather than by
//! reclaim: [`merge()`] writes a cluster into one Markdown document, and
//! [`forget()`] takes a conversation's rows out of a tool's database, after a
//! backup, when the tool is not running.

pub mod cache;
pub mod db;
pub mod forget;
pub mod git;
pub mod merge;
pub mod model;
pub mod procs;
pub mod repos;
pub mod scanners;
pub mod similar;
pub mod stores;
pub mod turn;
pub mod util;
pub mod workspaces;

pub use forget::{Forgotten, forget};
pub use merge::merge;
pub use model::{ContextSize, Conversation, Filter, Listing, Options, Removal, Sort, Tool};
pub use scanners::FORGET_ARGV;
pub use similar::{Cluster, Member};
pub use workspaces::{Workspace, WorkspaceKind};

use std::cmp::Reverse;
use std::path::PathBuf;

/// Why something here could not be done.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}: {1}")]
    Io(PathBuf, std::io::Error),
    #[error(transparent)]
    Db(#[from] db::DbError),
    #[error("refused: {0}")]
    Refused(String),
}

/// Every conversation on the machine, unfiltered, in store order.
#[must_use]
pub fn conversations(context: &reclaim::Context, options: &Options) -> Listing {
    let repos = repos::find(&context.home);
    stores::read_all(context, options, &repos)
}

/// The conversations `filter` lets through, in its order.
#[must_use]
pub fn list(context: &reclaim::Context, options: &Options, filter: &Filter) -> Listing {
    let mut listing = conversations(context, options);
    listing.conversations = apply(listing.conversations, filter, context.now);
    listing
}

/// Filters and sorts conversations.
#[must_use]
pub fn apply(conversations: Vec<Conversation>, filter: &Filter, now: i64) -> Vec<Conversation> {
    let mut kept: Vec<Conversation> = conversations
        .into_iter()
        .filter(|c| filter.tool.is_none_or(|tool| c.tool == tool))
        .filter(|c| {
            filter.project.as_deref().is_none_or(|text| {
                c.project
                    .as_deref()
                    .is_some_and(|project| project.contains(text))
            })
        })
        .filter(|c| {
            filter
                .min_idle_days
                .is_none_or(|days| c.idle_days(now).is_some_and(|idle| idle >= days))
        })
        .filter(|c| filter.min_bytes.is_none_or(|bytes| c.bytes >= bytes))
        .filter(|c| {
            filter
                .min_context
                .is_none_or(|tokens| c.context.tokens >= tokens)
        })
        .filter(|c| !filter.top_level_only || c.parent.is_none())
        .collect();
    match filter.sort {
        Sort::Activity => kept.sort_by_key(|c| Reverse(c.last_activity)),
        Sort::Age => kept.sort_by_key(|c| c.last_activity),
        Sort::Size => kept.sort_by_key(|c| Reverse(c.bytes)),
        Sort::Context => kept.sort_by_key(|c| Reverse(c.context.tokens)),
        Sort::Messages => kept.sort_by_key(|c| Reverse(c.messages)),
    }
    if let Some(limit) = filter.limit {
        kept.truncate(limit);
    }
    kept
}

/// The clusters of similar conversations, biggest first.
#[must_use]
pub fn clusters(context: &reclaim::Context, options: &Options) -> Vec<Cluster> {
    similar::clusters(
        &conversations(context, options).conversations,
        options.similarity,
    )
}

/// The conversation with this `<tool>:<id>` key, read again from its store:
/// what the integrator passes to [`merge()`] or [`forget()`].
#[must_use]
pub fn find(context: &reclaim::Context, options: &Options, key: &str) -> Option<Conversation> {
    conversations(context, options)
        .conversations
        .into_iter()
        .find(|conversation| conversation.key() == key)
}

/// Every agent workspace, measured and checked.
#[must_use]
pub fn workspaces(context: &reclaim::Context, options: &Options) -> Vec<Workspace> {
    let repos = repos::find(&context.home);
    let listing = stores::read_all(context, options, &repos);
    let processes = workspaces::processes();
    let inputs = workspaces::Inputs {
        home: &context.home,
        now: context.now,
        options,
        conversations: &listing.conversations,
        processes: &processes,
    };
    workspaces::workspaces(&inputs, &repos)
}
