//! One reader per store. Each lists what it finds into a [`Listing`]; a store
//! that is not there adds nothing, and one that is there but cannot be read,
//! or is not understood, adds a note.

pub mod aider;
pub mod antigravity;
pub mod chatgpt;
pub mod claude;
pub mod codex;
pub mod cursor;
pub mod generic;
pub mod grok;
pub mod opencode;
pub mod t3;
pub mod zed;

use crate::cache::Cache;
use crate::model::{Conversation, Listing, Options, Tool};
use crate::turn::Turn;
use std::path::{Path, PathBuf};

/// Reads every store under the context's home.
#[must_use]
pub fn read_all(context: &reclaim::Context, options: &Options, repos: &[PathBuf]) -> Listing {
    let home = context.home.as_path();
    let mut out = Listing::default();
    let mut cache = Cache::open(options.state_dir.as_deref());
    claude::read(&claude::root(home), &mut cache, &mut out);
    codex::read(&home.join(".codex"), &mut cache, &mut out);
    t3::read(&home.join(".t3"), &mut out);
    opencode::read(&context.data_home, &mut out);
    cursor::read(home, &context.config_home, &mut out);
    antigravity::read(&home.join(".gemini/antigravity-cli"), &mut out);
    grok::read(&home.join(".grok"), &mut out);
    generic::read(home, &mut out);
    zed::read(&context.data_home, &mut out);
    aider::read(repos, &mut out);
    chatgpt::read(&home.join("Downloads"), &mut out);
    if let Err(error) = cache.save() {
        out.notes
            .push(format!("The summary cache was not saved: {error}"));
    }
    out
}

/// The messages of a conversation, read again from its store, for a merge.
/// Empty for a store whose transcripts this crate does not decode.
#[must_use]
pub fn transcript(conversation: &Conversation) -> Vec<Turn> {
    match conversation.tool {
        Tool::ClaudeCode => claude::transcript(conversation),
        Tool::Codex => {
            let root = conversation
                .database
                .as_deref()
                .and_then(Path::parent)
                .map(Path::to_path_buf)
                .unwrap_or_default();
            codex::transcript(conversation, &root)
        }
        Tool::T3Code => t3::transcript(conversation),
        Tool::OpenCode => opencode::transcript(conversation),
        Tool::Cursor => cursor::transcript(conversation),
        Tool::Grok => grok::transcript(conversation),
        Tool::Copilot | Tool::Qwen | Tool::GeminiCli | Tool::Kimi | Tool::Pi => {
            generic::transcript(conversation)
        }
        Tool::Aider => aider::transcript(conversation),
        Tool::ChatGpt => chatgpt::transcript(conversation),
        Tool::Antigravity | Tool::Zed => Vec::new(),
    }
}
