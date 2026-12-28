//! Merging conversations into one Markdown document, so a cluster of them
//! about one thing can be read in one place.
//!
//! The document has each conversation's tool, project and dates, then its
//! messages as text, with each tool call summarised on one line. It is
//! written into the folder the integrator names, never beside a tool's own
//! files, and the tools' files are only read.

use crate::Error;
use crate::model::Conversation;
use crate::turn::{Role, Turn};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// The most messages kept from one conversation.
pub const MAX_TURNS: usize = 20_000;
/// The most characters kept of one message.
pub const MAX_TEXT: usize = 200_000;
/// The most conversations one merge takes.
pub const MAX_CONVERSATIONS: usize = 200;

/// Adds a message to a transcript, joining it to the last one when they are
/// from the same side (a reply split over several records is one reply), and
/// leaving out empty ones.
pub fn push_turn(turns: &mut Vec<Turn>, turn: Turn) {
    if turn.text.trim().is_empty() && turn.tools.is_empty() {
        return;
    }
    if let Some(last) = turns.last_mut().filter(|last| last.role == turn.role) {
        if !turn.text.trim().is_empty() && last.text.len() < MAX_TEXT {
            if !last.text.is_empty() {
                last.text.push_str("\n\n");
            }
            last.text.push_str(&turn.text);
        }
        last.tools.extend(turn.tools);
        return;
    }
    if turns.len() < MAX_TURNS {
        turns.push(turn);
    }
}

/// Writes one Markdown document holding `conversations` into `destination`
/// (made if it is not there), and returns its path. The name is the date of
/// the newest one, its title, and a hash of every member's key, so merging the
/// same cluster again replaces the same file.
///
/// # Errors
/// When there is nothing to merge, or the document cannot be written.
pub fn merge(conversations: &[Conversation], destination: &Path) -> Result<PathBuf, Error> {
    let mut members: Vec<&Conversation> = conversations.iter().take(MAX_CONVERSATIONS).collect();
    if members.is_empty() {
        return Err(Error::Refused("there is nothing to merge".to_owned()));
    }
    members.sort_by_key(|member| (member.created.or(member.last_activity), member.key()));
    let newest = members
        .iter()
        .max_by_key(|member| member.last_activity)
        .copied()
        .ok_or_else(|| Error::Refused("there is nothing to merge".to_owned()))?;
    let mut keys: Vec<String> = members.iter().map(|member| member.key()).collect();
    keys.sort();
    let name = format!(
        "{}-{}-{:08x}.md",
        date(newest.last_activity).get(..10).unwrap_or("undated"),
        slug(&newest.title),
        crate::similar::hash(&keys.join("\n")) & 0xffff_ffff
    );
    let mut document = header(&members, newest);
    for (index, member) in members.iter().enumerate() {
        section(&mut document, index.saturating_add(1), member);
    }
    let io = |error| Error::Io(destination.to_path_buf(), error);
    std::fs::create_dir_all(destination).map_err(io)?;
    let path = destination.join(name);
    let partial = destination.join(".merge.partial");
    std::fs::write(&partial, document).map_err(io)?;
    std::fs::rename(&partial, &path).map_err(io)?;
    Ok(path)
}

fn header(members: &[&Conversation], newest: &Conversation) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# {}\n", newest.title);
    let _ = writeln!(
        out,
        "{} conversations about one thing, merged so they can be read in one place. \
         The originals are where they were.\n",
        members.len()
    );
    let _ = writeln!(
        out,
        "| # | Tool | Title | Project | Last active |\n|---|---|---|---|---|"
    );
    for (index, member) in members.iter().enumerate() {
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} |",
            index.saturating_add(1),
            member.tool.label(),
            member.title.replace('|', "/"),
            member.project.as_deref().unwrap_or("").replace('|', "/"),
            date(member.last_activity)
        );
    }
    out.push('\n');
    out
}

fn section(out: &mut String, number: usize, member: &Conversation) {
    let _ = writeln!(out, "## {number}. {}\n", member.title);
    let _ = writeln!(out, "- Tool: {} (`{}`)", member.tool.label(), member.id);
    if let Some(project) = &member.project {
        let _ = writeln!(out, "- Project: `{project}`");
    }
    let _ = writeln!(out, "- Started: {}", date(member.created));
    let _ = writeln!(out, "- Last active: {}", date(member.last_activity));
    let _ = writeln!(out, "- Messages: {}\n", member.messages);
    let turns = crate::stores::transcript(member);
    if turns.is_empty() {
        let _ = writeln!(
            out,
            "_This transcript is not one steward can read; it is still in {}._\n",
            member.tool.label()
        );
        return;
    }
    for turn in &turns {
        let who = match turn.role {
            Role::User => "Person",
            Role::Assistant => "Agent",
        };
        let _ = writeln!(out, "### {who}\n");
        if !turn.text.trim().is_empty() {
            let text: String = turn.text.chars().take(MAX_TEXT).collect();
            let _ = writeln!(out, "{}\n", text.trim());
        }
        tool_lines(out, &turn.tools);
    }
}

/// One line per tool call, with a run of the same tool counted.
fn tool_lines(out: &mut String, tools: &[String]) {
    let mut index = 0_usize;
    while let Some(name) = tools.get(index) {
        let run = tools
            .get(index..)
            .map_or(1, |rest| {
                rest.iter().take_while(|other| *other == name).count()
            })
            .max(1);
        if run > 1 {
            let _ = writeln!(out, "- Tool call: {name} ({run} times)");
        } else {
            let _ = writeln!(out, "- Tool call: {name}");
        }
        index = index.saturating_add(run);
    }
    if !tools.is_empty() {
        out.push('\n');
    }
}

fn date(seconds: Option<i64>) -> String {
    seconds
        .and_then(|seconds| jiff::Timestamp::from_second(seconds).ok())
        .map_or_else(
            || "unknown".to_owned(),
            |time| time.strftime("%Y-%m-%d %H:%M UTC").to_string(),
        )
}

fn slug(title: &str) -> String {
    let mut out = String::new();
    for word in title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .take(8)
    {
        if !out.is_empty() {
            out.push('-');
        }
        out.push_str(&word.to_lowercase());
    }
    if out.is_empty() {
        "conversations".to_owned()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ContextSize, Removal, Tool};

    fn grok_session(dir: &Path, id: &str, prompt: &str, last: i64) -> Conversation {
        let session = dir.join(id);
        std::fs::create_dir_all(&session).unwrap();
        std::fs::write(
            session.join("chat_history.jsonl"),
            format!(
                "{{\"type\":\"user\",\"content\":[{{\"type\":\"text\",\"text\":\"{prompt}\"}}]}}\n\
                 {{\"type\":\"assistant\",\"content\":\"working\",\"tool_calls\":[{{\"function\":{{\"name\":\"edit\"}}}},{{\"function\":{{\"name\":\"edit\"}}}}]}}\n"
            ),
        )
        .unwrap();
        Conversation {
            tool: Tool::Grok,
            id: id.to_owned(),
            title: prompt.to_owned(),
            project: Some("/home/me/app".to_owned()),
            created: Some(last.saturating_sub(60)),
            last_activity: Some(last),
            messages: 2,
            partial: false,
            bytes: 1,
            context: ContextSize::default(),
            parent: None,
            files: vec![session],
            database: None,
            removal: Removal::Trash,
            prompts: String::new(),
        }
    }

    #[test]
    fn a_cluster_becomes_one_document_and_the_originals_stay() {
        let dir = tempfile::tempdir().unwrap();
        let a = grok_session(dir.path(), "a", "fix the menu", 1_790_000_000);
        let b = grok_session(dir.path(), "b", "fix the menu again", 1_790_100_000);
        let before = std::fs::read(a.files[0].join("chat_history.jsonl")).unwrap();
        let out = dir.path().join("merged");
        let path = merge(&[b.clone(), a.clone()], &out).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            path.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("2026-09-22-fix-the-menu-again-")
        );
        assert!(text.contains("## 1. fix the menu\n"));
        assert!(text.contains("## 2. fix the menu again"));
        assert!(text.contains("- Tool call: edit (2 times)"));
        assert_eq!(
            std::fs::read(a.files[0].join("chat_history.jsonl")).unwrap(),
            before
        );
        assert_eq!(merge(&[a, b], &out).unwrap(), path);
        assert!(merge(&[], &out).is_err());
    }
}
