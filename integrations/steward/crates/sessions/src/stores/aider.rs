//! Aider: `.aider.chat.history.md` in the root of each repository it worked
//! in. Each session starts with a `# aider chat started at <time>` line; what
//! the person typed is on lines starting `#### `, and the rest is the reply.
//! One file is one conversation, found in the repositories the workspace scan
//! finds.

use crate::model::{ContextSize, Conversation, Listing, Removal, Tool};
use crate::turn::{Role, Turn};
use crate::util;
use std::path::{Path, PathBuf};

/// The file Aider writes.
pub const FILE: &str = ".aider.chat.history.md";

/// Lists the Aider histories in `repos`.
pub fn read(repos: &[PathBuf], out: &mut Listing) {
    for repo in repos {
        let file = repo.join(FILE);
        if file.is_file() {
            out.conversations.push(conversation(repo, &file));
        }
    }
}

fn conversation(repo: &Path, file: &Path) -> Conversation {
    let turns = transcript_of(file);
    let mut prompts = util::Prompts::default();
    let mut chars = 0_u64;
    for turn in &turns {
        chars = chars.saturating_add(turn.text.len() as u64);
        if turn.role == Role::User {
            prompts.push(&turn.text);
        }
    }
    let files = vec![file.to_path_buf()];
    Conversation {
        tool: Tool::Aider,
        id: repo.to_string_lossy().into_owned(),
        title: util::title(None, &prompts),
        project: Some(repo.to_string_lossy().into_owned()),
        created: None,
        last_activity: util::modified(file),
        messages: turns.len() as u64,
        partial: false,
        bytes: util::bytes_of(&files),
        context: ContextSize {
            tokens: util::estimate_tokens(chars),
            estimated: true,
        },
        parent: None,
        files,
        database: None,
        removal: Removal::Trash,
        prompts: prompts.sample,
    }
}

fn transcript_of(file: &Path) -> Vec<Turn> {
    let mut turns: Vec<Turn> = Vec::new();
    let _read = util::each_line(file, |line| {
        if line.starts_with("# aider chat started") {
            return;
        }
        let (role, text) = match line.strip_prefix("#### ") {
            Some(text) => (Role::User, text),
            None => (Role::Assistant, line),
        };
        crate::merge::push_turn(
            &mut turns,
            Turn {
                role,
                text: text.to_owned(),
                tools: Vec::new(),
            },
        );
    });
    turns
}

/// The messages of a history, for a merge.
#[must_use]
pub fn transcript(conversation: &Conversation) -> Vec<Turn> {
    conversation
        .files
        .first()
        .map(|file| transcript_of(file))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_history_alternates_prompts_and_replies() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(FILE),
            "# aider chat started at 2026-10-01 10:00:00\n\n#### add a readme\n\nAdded README.md.\nMore.\n#### thanks\n",
        )
        .unwrap();
        let mut out = Listing::default();
        read(&[dir.path().to_path_buf()], &mut out);
        let conversation = out.conversations.first().unwrap();
        assert_eq!(conversation.title, "add a readme");
        assert_eq!(conversation.messages, 3);
    }
}
