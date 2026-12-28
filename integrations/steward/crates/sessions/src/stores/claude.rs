//! Claude Code: one JSON-lines transcript per session in
//! `~/.claude/projects/<project>/<session>.jsonl`, with a folder of the same
//! name beside it for its subagents' transcripts and saved tool results.
//!
//! Each line has a `type`. `user` and `assistant` lines carry a `message`;
//! an assistant message is split over several lines that share its `id`, and
//! its `usage` says what the turn sent: `input_tokens` plus the cache's
//! `cache_creation_input_tokens` and `cache_read_input_tokens`. Titles are
//! `custom-title` lines (`customTitle`, set by the person) and `ai-title` lines
//! (`aiTitle`). Lines marked `isSidechain` are a subagent's; `isMeta` lines
//! are the tool's own.

use crate::cache::{Cache, Summary};
use crate::model::{ContextSize, Conversation, Listing, Removal, Tool};
use crate::turn::{self, Turn};
use crate::util;
use serde::Deserialize;
use serde_json::value::RawValue;
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
struct Line {
    #[serde(rename = "type")]
    kind: Option<String>,
    timestamp: Option<String>,
    cwd: Option<String>,
    #[serde(rename = "isSidechain", default)]
    sidechain: bool,
    #[serde(rename = "isMeta", default)]
    meta: bool,
    #[serde(rename = "customTitle")]
    custom_title: Option<String>,
    #[serde(rename = "aiTitle")]
    ai_title: Option<String>,
    message: Option<Box<RawValue>>,
}

#[derive(Deserialize, Default)]
struct Usage {
    #[serde(default, rename = "input_tokens")]
    fresh: u64,
    #[serde(default, rename = "cache_creation_input_tokens")]
    cache_written: u64,
    #[serde(default, rename = "cache_read_input_tokens")]
    cache_read: u64,
}

#[derive(Default)]
struct State {
    summary: Summary,
    prompts: util::Prompts,
    custom: Option<String>,
    ai: Option<String>,
    last_id: Option<String>,
}

/// Lists Claude Code's sessions under `root` (`~/.claude`).
pub fn read(root: &Path, cache: &mut Cache, out: &mut Listing) {
    let projects = root.join("projects");
    if !projects.is_dir() {
        return;
    }
    let mut seen = 0_usize;
    for project in util::folders(&projects, util::MAX_FILES) {
        for file in util::files_with(&project, "jsonl", util::MAX_FILES) {
            seen = seen.saturating_add(1);
            if seen > util::MAX_FILES {
                out.notes.push(format!(
                    "Claude Code: stopped after {} transcripts",
                    util::MAX_FILES
                ));
                return;
            }
            let summary = cache.summary(&file, summarize);
            out.conversations
                .push(conversation(root, &project, &file, summary));
        }
    }
}

fn conversation(root: &Path, project: &Path, file: &Path, summary: Summary) -> Conversation {
    let id = util::stem_of(file);
    let mut files = vec![file.to_path_buf()];
    for extra in [
        project.join(&id),
        root.join("file-history").join(&id),
        root.join("session-env").join(&id),
    ] {
        if extra.exists() {
            files.push(extra);
        }
    }
    let context = summary.context.map_or(
        ContextSize {
            tokens: util::estimate_tokens(summary.chars),
            estimated: true,
        },
        |tokens| ContextSize {
            tokens,
            estimated: false,
        },
    );
    Conversation {
        tool: Tool::ClaudeCode,
        title: util::title(summary.title.as_deref(), &prompts_of(&summary)),
        id,
        project: summary.cwd,
        created: summary.created,
        last_activity: util::latest(summary.last, util::modified(file)),
        messages: summary.messages,
        partial: summary.partial,
        bytes: util::bytes_of(&files),
        context,
        parent: None,
        files,
        database: None,
        removal: Removal::Trash,
        prompts: summary.prompts,
    }
}

/// Prompts as a title fallback, from a summary.
#[must_use]
pub fn prompts_of(summary: &Summary) -> util::Prompts {
    let mut prompts = util::Prompts::default();
    if let Some(first) = &summary.first_prompt {
        prompts.push(first);
    }
    prompts
}

fn summarize(path: &Path) -> Summary {
    let mut state = State::default();
    let read = util::each_line(path, |line| take_line(&mut state, line));
    let mut summary = state.summary;
    summary.partial = read.map_or(true, |read| read.partial);
    summary.title = state.custom.or(state.ai);
    summary.first_prompt = state.prompts.first;
    summary.prompts = state.prompts.sample;
    summary
}

fn take_line(state: &mut State, text: &str) {
    let Ok(line) = serde_json::from_str::<Line>(text) else {
        return;
    };
    let time = line.timestamp.as_deref().and_then(util::parse_time);
    state.summary.created = util::earliest(state.summary.created, time);
    state.summary.last = util::latest(state.summary.last, time);
    if state.summary.cwd.is_none() {
        state.summary.cwd.clone_from(&line.cwd);
    }
    match line.kind.as_deref() {
        Some("custom-title") => state.custom = line.custom_title,
        Some("ai-title") => state.ai = line.ai_title,
        Some("user") if !line.meta => take_user(state, &line),
        Some("assistant") => take_assistant(state, &line),
        _ => {}
    }
}

fn take_user(state: &mut State, line: &Line) {
    let Some(turn) = message_turn(line) else {
        return;
    };
    if turn.text.is_empty() {
        return;
    }
    let summary = &mut state.summary;
    summary.messages = summary.messages.saturating_add(1);
    summary.chars = summary.chars.saturating_add(turn.text.len() as u64);
    if !line.sidechain {
        state.prompts.push(&turn.text);
    }
}

fn take_assistant(state: &mut State, line: &Line) {
    let Some(raw) = &line.message else {
        return;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(raw.get()) else {
        return;
    };
    let id = value
        .get("id")
        .and_then(|id| id.as_str())
        .map(str::to_owned);
    if id.is_none() || id != state.last_id {
        state.summary.messages = state.summary.messages.saturating_add(1);
        state.last_id = id;
    }
    if let Some(turn) = turn::extract(&value) {
        state.summary.chars = state.summary.chars.saturating_add(turn.text.len() as u64);
    }
    if line.sidechain {
        return;
    }
    if let Some(usage) = value
        .get("usage")
        .and_then(|usage| Usage::deserialize(usage).ok())
    {
        let tokens = usage
            .fresh
            .saturating_add(usage.cache_written)
            .saturating_add(usage.cache_read);
        state.summary.context = Some(tokens);
    }
}

fn message_turn(line: &Line) -> Option<Turn> {
    let raw = line.message.as_ref()?;
    let value = serde_json::from_str::<serde_json::Value>(raw.get()).ok()?;
    turn::extract(&value)
}

/// The messages of a session's main transcript, for a merge.
#[must_use]
pub fn transcript(conversation: &Conversation) -> Vec<Turn> {
    let Some(file) = conversation.files.first() else {
        return Vec::new();
    };
    let mut turns: Vec<Turn> = Vec::new();
    let _read = util::each_line(file, |text| {
        let Ok(line) = serde_json::from_str::<Line>(text) else {
            return;
        };
        let wanted = matches!(line.kind.as_deref(), Some("user" | "assistant"));
        if !wanted || line.meta || line.sidechain {
            return;
        }
        if let Some(turn) = message_turn(&line) {
            crate::merge::push_turn(&mut turns, turn);
        }
    });
    turns
}

/// Where Claude Code keeps its sessions, for the workspace scan.
#[must_use]
pub fn root(home: &Path) -> PathBuf {
    home.join(".claude")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_session(root: &Path) -> PathBuf {
        let project = root.join("projects/-home-me-app");
        std::fs::create_dir_all(project.join("abc/subagents")).unwrap();
        std::fs::write(project.join("abc/subagents/agent-1.jsonl"), "{}\n").unwrap();
        let lines = [
            r#"{"type":"user","cwd":"/home/me/app","timestamp":"2026-10-01T10:00:00Z","message":{"role":"user","content":"Make the bar blue"}}"#,
            r#"{"type":"assistant","timestamp":"2026-10-01T10:00:05Z","message":{"id":"m1","role":"assistant","content":[{"type":"text","text":"Sure."}],"usage":{"input_tokens":5,"cache_read_input_tokens":100,"cache_creation_input_tokens":20}}}"#,
            r#"{"type":"assistant","timestamp":"2026-10-01T10:00:06Z","message":{"id":"m1","role":"assistant","content":[{"type":"tool_use","name":"Edit"}],"usage":{"input_tokens":5,"cache_read_input_tokens":100,"cache_creation_input_tokens":30}}}"#,
            r#"{"type":"user","isMeta":true,"message":{"role":"user","content":"meta"}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"x"}]}}"#,
            r#"{"type":"ai-title","aiTitle":"Blue bar"}"#,
            "not json",
        ];
        let file = project.join("abc.jsonl");
        std::fs::write(&file, lines.join("\n")).unwrap();
        file
    }

    #[test]
    fn a_session_is_summarised_with_its_usage_title_and_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join(".claude");
        write_session(&root);
        let mut out = Listing::default();
        read(&root, &mut Cache::default(), &mut out);
        let conversation = out.conversations.first().unwrap();
        assert_eq!(conversation.id, "abc");
        assert_eq!(conversation.title, "Blue bar");
        assert_eq!(conversation.project.as_deref(), Some("/home/me/app"));
        assert_eq!(conversation.messages, 2);
        assert_eq!(
            conversation.context,
            ContextSize {
                tokens: 135,
                estimated: false
            }
        );
        assert_eq!(conversation.files.len(), 2);
        assert!(conversation.prompts.contains("Make the bar blue"));
        let turns = transcript(conversation);
        assert_eq!(turns.len(), 2);
    }
}
