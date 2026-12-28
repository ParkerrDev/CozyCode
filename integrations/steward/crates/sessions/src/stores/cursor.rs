//! Cursor: the cursor-agent command line's transcripts, and the editor's
//! composer chats.
//!
//! The command line keeps one JSON-lines transcript per chat in
//! `~/.cursor/projects/<folder>/agent-transcripts/<id>/<id>.jsonl` (lines of
//! `{role, message: {content: [...]}}`), where `<folder>` is the working
//! folder with its slashes and dots made dashes. Its `sdk-agent-store` folders
//! hold content-addressed blobs this crate does not read; they are counted in
//! a note. The editor keeps chats in
//! `~/.config/Cursor/User/globalStorage/state.vscdb`, table `cursorDiskKV`:
//! `composerData:<id>` is a chat (`name`, `createdAt`, `lastUpdatedAt` in
//! milliseconds) and `bubbleId:<id>:<n>` its messages. That database is the
//! editor's whole state, so its chats are report-only.

use crate::db;
use crate::model::{ContextSize, Conversation, Listing, Removal, Tool};
use crate::turn::{self, Turn};
use crate::util;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The most editor chats read.
const MAX_CHATS: i64 = 20_000;
/// The most path parts a folder name is decoded into.
const MAX_PARTS: usize = 64;

/// Lists Cursor's chats.
pub fn read(home: &Path, config_home: &Path, out: &mut Listing) {
    let projects = home.join(".cursor/projects");
    let mut stores = 0_usize;
    for project in util::folders(&projects, util::MAX_FILES) {
        let folder = decode_dashed(&util::name_of(&project));
        for chat in util::children(&project.join("agent-transcripts"), util::MAX_FILES) {
            if let Some(conversation) = transcript_chat(&chat, folder.as_deref()) {
                out.conversations.push(conversation);
            }
        }
        if project.join("sdk-agent-store").is_dir() {
            stores = stores.saturating_add(1);
        }
    }
    if stores > 0 {
        out.notes.push(format!(
            "Cursor: {stores} sdk-agent-store folders hold chats as blobs this crate does not read"
        ));
    }
    let state = config_home.join("Cursor/User/globalStorage/state.vscdb");
    if state.is_file()
        && let Err(error) = read_editor(&state, out)
    {
        out.notes
            .push(format!("Cursor editor chats not read: {error}"));
    }
}

fn transcript_chat(chat: &Path, folder: Option<&str>) -> Option<Conversation> {
    let file = if chat.is_dir() {
        chat.join(format!("{}.jsonl", util::name_of(chat)))
    } else {
        chat.to_path_buf()
    };
    if !file.is_file() || file.extension().is_none_or(|ext| ext != "jsonl") {
        return None;
    }
    let mut prompts = util::Prompts::default();
    let (mut messages, mut chars) = (0_u64, 0_u64);
    let stats = util::each_line(&file, |line| {
        let Some(turn) = serde_json::from_str::<Value>(line)
            .ok()
            .as_ref()
            .and_then(turn::extract)
        else {
            return;
        };
        messages = messages.saturating_add(1);
        chars = chars.saturating_add(turn.text.len() as u64);
        if turn.role == turn::Role::User {
            prompts.push(&turn.text);
        }
    });
    let files = vec![chat.to_path_buf()];
    Some(Conversation {
        tool: Tool::Cursor,
        id: util::stem_of(&file),
        title: util::title(None, &prompts),
        project: folder.map(str::to_owned),
        created: None,
        last_activity: util::modified(&file),
        messages,
        partial: stats.map_or(true, |stats| stats.partial),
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
    })
}

/// The folder a dash-encoded name stands for, found by trying each way of
/// putting the dashes back (a slash, a slash and a dot, or a dash) against
/// what is on disk. None when no such folder is there.
#[must_use]
pub fn decode_dashed(name: &str) -> Option<String> {
    let mut base = PathBuf::from("/");
    let mut component = String::new();
    let mut dot = false;
    for part in name.trim_start_matches('-').split('-').take(MAX_PARTS) {
        if part.is_empty() && component.is_empty() {
            dot = true;
            continue;
        }
        let piece = if dot {
            format!(".{part}")
        } else {
            part.to_owned()
        };
        dot = false;
        component = if component.is_empty() {
            piece
        } else {
            format!("{component}-{piece}")
        };
        let plain = base.join(&component);
        let hidden = base.join(format!(".{component}"));
        if plain.is_dir() {
            base = plain;
            component.clear();
        } else if hidden.is_dir() {
            base = hidden;
            component.clear();
        }
    }
    (component.is_empty() && base.is_dir() && base != Path::new("/"))
        .then(|| base.to_string_lossy().into_owned())
}

fn read_editor(path: &Path, out: &mut Listing) -> Result<(), db::DbError> {
    let db = db::open(path)?;
    let mut statement = db
        .conn
        .prepare("SELECT key, value FROM cursorDiskKV WHERE key LIKE 'composerData:%' LIMIT ?1")
        .map_err(|error| db.error(error))?;
    let rows = statement
        .query_map([MAX_CHATS], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })
        .map_err(|error| db.error(error))?;
    for (key, value) in rows.flatten() {
        let id = key.trim_start_matches("composerData:").to_owned();
        let value = value.unwrap_or_default();
        let json: Value = serde_json::from_str(&value).unwrap_or(Value::Null);
        let (messages, bytes) = bubbles(&db, &id);
        let time = |name: &str| {
            json.get(name)
                .and_then(Value::as_i64)
                .and_then(util::plausible)
        };
        out.conversations.push(Conversation {
            tool: Tool::Cursor,
            title: util::title(json.get("name").and_then(Value::as_str), &util::Prompts::default()),
            created: time("createdAt"),
            last_activity: time("lastUpdatedAt").or_else(|| time("createdAt")),
            messages,
            partial: false,
            bytes: bytes.saturating_add(value.len() as u64),
            context: ContextSize {
                tokens: util::estimate_tokens(bytes),
                estimated: true,
            },
            parent: None,
            project: None,
            files: Vec::new(),
            database: Some(path.to_path_buf()),
            removal: Removal::ReportOnly {
                why: "the Cursor editor keeps chats in its whole state database; delete the chat in Cursor".to_owned(),
            },
            prompts: String::new(),
            id,
        });
    }
    Ok(())
}

fn bubbles(db: &db::Db, id: &str) -> (u64, u64) {
    db.conn
        .query_row(
            "SELECT count(*), COALESCE(sum(length(value)), 0) FROM cursorDiskKV WHERE key LIKE ?1",
            [format!("bubbleId:{id}:%")],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
        )
        .map(|(count, bytes)| (count.try_into().unwrap_or(0), bytes.try_into().unwrap_or(0)))
        .unwrap_or_default()
}

/// The messages of a command-line chat, for a merge.
#[must_use]
pub fn transcript(conversation: &Conversation) -> Vec<Turn> {
    let mut turns = Vec::new();
    let Some(chat) = conversation.files.first() else {
        return turns;
    };
    let file = if chat.is_dir() {
        chat.join(format!("{}.jsonl", util::name_of(chat)))
    } else {
        chat.clone()
    };
    let _read = util::each_line(&file, |line| {
        if let Some(turn) = serde_json::from_str::<Value>(line)
            .ok()
            .as_ref()
            .and_then(turn::extract)
        {
            crate::merge::push_turn(&mut turns, turn);
        }
    });
    turns
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_line_chat_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let chat = home.join(".cursor/projects/home-me-app/agent-transcripts/a1");
        std::fs::create_dir_all(&chat).unwrap();
        std::fs::write(
            chat.join("a1.jsonl"),
            "{\"role\":\"user\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"rename the crate\"}]}}\n\
             {\"role\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"ok\"},{\"type\":\"tool_use\",\"name\":\"Shell\"}]}}\n",
        )
        .unwrap();
        let mut out = Listing::default();
        read(home, &home.join(".config"), &mut out);
        let conversation = out.conversations.first().unwrap();
        assert_eq!(conversation.title, "rename the crate");
        assert_eq!(conversation.messages, 2);
        assert_eq!(transcript(conversation).len(), 2);
    }

    #[test]
    fn a_dashed_folder_name_is_found_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("my-app/.t3/x");
        std::fs::create_dir_all(&real).unwrap();
        let encoded = real.to_string_lossy().replace(['/', '.'], "-");
        assert_eq!(decode_dashed(&encoded).as_deref(), real.to_str());
        assert_eq!(decode_dashed("no-such-place-here"), None);
    }
}
