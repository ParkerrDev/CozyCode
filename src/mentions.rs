//! What a prompt points to: files, skills, models, threads, pull requests,
//! computers, and the images and files that go along with it. Each is kept in
//! the text as T3 Code keeps it (`composerInlineTokens`,
//! `composerContextReferences`), so a prompt reads the same as plain text.
pub mod chip;
mod scan;
#[cfg(test)]
mod tests;

use crate::{DraftFile, thread_link, thread_link::ThreadLink};
use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use std::ops::Range;

/// Mentions read in one text.
pub const MOST: usize = 256;
const IMAGE: &str = "cozycode://image/";
const FILE: &str = "cozycode://file/";
const MACHINE: &str = "cozycode://machine/";
/// How threads that came from T3 Code name the same things.
const CONTEXT: &str = "t3-context://v1/";

/// What `encodeURI` escapes, and what T3 Code escapes besides.
const PATH: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'<')
    .add(b'>')
    .add(b'`')
    .add(b'{')
    .add(b'}')
    .add(b'|')
    .add(b'^')
    .add(b'[')
    .add(b']')
    .add(b'%')
    .add(b'(')
    .add(b')')
    .add(b'&')
    .add(b'#')
    .add(b'?')
    .add(b'\\');
const WORD: &AsciiSet = &PATH.add(b'/').add(b':');

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A file or folder, from the working folder or from the root.
    Path(String),
    /// A skill by its name. Whether it exists is for the caller to say.
    Skill(String),
    /// An account and one of its models.
    Model(String, String),
    Thread(ThreadLink),
    Pull(String),
    Machine(String),
    /// An image that goes along, by its reference.
    Image(String),
    /// Another file that goes along.
    File(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mention {
    pub range: Range<usize>,
    pub kind: Kind,
    pub label: String,
}

/// The last part of a path, which names it.
#[must_use]
pub fn base(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    let name = trimmed.rsplit('/').next().unwrap_or(trimmed);
    if name.is_empty() { path } else { name }
}

/// Escapes what would end a Markdown label or style it.
fn label(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars().take(512) {
        match c {
            '[' => out.push_str("&#91;"),
            ']' => out.push_str("&#93;"),
            '\\' | '*' | '_' | '~' | '&' | '`' | '<' => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// A bare name reads as a link to a page, and `a:b` as an address.
fn needs_dot(path: &str) -> bool {
    if path.starts_with('/') || path.is_empty() {
        return false;
    }
    let scheme = path.split_once(':').is_some_and(|(before, _)| {
        before.starts_with(|c: char| c.is_ascii_alphabetic())
            && before
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
    });
    scheme || !path.contains(['/', '.'])
}

/// `[name](path)`, as a file or folder stands in a prompt.
#[must_use]
pub fn path_link(path: &str) -> String {
    let dot = if needs_dot(path) { "./" } else { "" };
    let place = utf8_percent_encode(path, PATH);
    format!("[{}]({dot}{place})", label(base(path)))
}

/// `model:ACCOUNT/MODEL`.
#[must_use]
pub fn model_word(account: &str, model: &str) -> String {
    format!("model:{}/{model}", utf8_percent_encode(account, WORD))
}

#[must_use]
pub fn machine_link(name: &str) -> String {
    let id = utf8_percent_encode(name, WORD);
    format!("[{}]({MACHINE}{id})", label(name))
}

#[must_use]
pub fn image_link(name: &str, reference: &str) -> String {
    format!("![{}]({IMAGE}{reference})", label(name))
}

#[must_use]
pub fn file_link(name: &str, reference: &str) -> String {
    format!("[{}]({FILE}{reference})", label(name))
}

fn decoded(text: &str) -> String {
    percent_decode_str(text).decode_utf8_lossy().into_owned()
}

/// What a link's address names. `None` for a page or for anything else.
fn target(place: &str, name: &str) -> Option<Kind> {
    let reference = |id: &str| {
        let named = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_');
        let fine = (1..=128).contains(&id.len()) && id.bytes().all(named);
        fine.then(|| id.to_owned())
    };
    if let Some((kind, id)) = place
        .strip_prefix(CONTEXT)
        .and_then(|rest| rest.split_once('/'))
    {
        return match kind {
            "image" => reference(id).map(Kind::Image),
            "file" => reference(id).map(Kind::File),
            "environment" => Some(Kind::Machine(name.to_owned())),
            _ => None,
        };
    }
    if let Some(id) = place
        .strip_prefix(IMAGE)
        .or_else(|| place.strip_prefix("p3code://image/"))
    {
        return reference(id).map(Kind::Image);
    }
    if let Some(id) = place
        .strip_prefix(FILE)
        .or_else(|| place.strip_prefix("p3code://file/"))
    {
        return reference(id).map(Kind::File);
    }
    if let Some(id) = place
        .strip_prefix(MACHINE)
        .or_else(|| place.strip_prefix("p3code://machine/"))
    {
        return Some(Kind::Machine(decoded(id)));
    }
    if let Some(link) = ThreadLink::parse(place) {
        return Some(Kind::Thread(link));
    }
    if place.starts_with("https://") {
        let pull = place.contains("/pull/") && name.starts_with('#');
        return pull.then(|| Kind::Pull(place.to_owned()));
    }
    if place.starts_with("//") {
        return None;
    }
    let whole = decoded(place);
    let path = match whole.strip_prefix("./") {
        Some(bare) if needs_dot(bare) => bare.to_owned(),
        _ if needs_dot(&whole) && whole.contains(':') => return None,
        _ => whole,
    };
    // Only a link that carries the file's own name is one of ours.
    (!path.is_empty() && base(&path) == name).then_some(Kind::Path(path))
}

/// Everything `text` points to, in order. While it is still being typed, a
/// word counts only once something follows it.
#[must_use]
pub fn find(text: &str, typing: bool) -> Vec<Mention> {
    let code = scan::code(text);
    let mut found = scan::links(text, typing);
    found.extend(scan::paths(text, typing));
    found.extend(scan::words(text, typing));
    found.retain(|m| {
        code.iter()
            .all(|c| c.end <= m.range.start || m.range.end <= c.start)
    });
    found.sort_by_key(|m| (m.range.start, m.range.end));
    let mut end = 0;
    found.retain(|m| {
        let free = m.range.start >= end;
        if free {
            end = m.range.end;
        }
        free
    });
    found.truncate(MOST);
    found
}

/// `text` with some of its mentions written another way.
#[must_use]
pub fn replaced(text: &str, mut write: impl FnMut(&Mention) -> Option<String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for mention in find(text, false) {
        if let (Some(before), Some(words)) = (text.get(at..mention.range.start), write(&mention)) {
            out.push_str(before);
            out.push_str(&words);
            at = mention.range.end;
        }
    }
    out.push_str(text.get(at..).unwrap_or_default());
    out
}

/// The text as a title, a notice or a small screen shows it: names for links.
#[must_use]
pub fn plain(text: &str) -> String {
    if !text.contains("](") {
        return text.to_owned();
    }
    replaced(text, |m| {
        let linked = !matches!(m.kind, Kind::Skill(_) | Kind::Model(..));
        linked.then(|| m.label.clone())
    })
}

/// What an agent reads. An image or a file in the middle of a sentence is
/// named with the reference its attachment has in the list.
#[must_use]
pub fn for_agent(text: &str) -> String {
    if !["](cozycode://", "](p3code://", CONTEXT, "model:"]
        .iter()
        .any(|m| text.contains(m))
    {
        return text.to_owned();
    }
    replaced(text, |m| match &m.kind {
        Kind::Image(id) => Some(format!("[Image: {}; ref={id}]", m.label)),
        Kind::File(id) => Some(format!("[File: {}; ref={id}]", m.label)),
        Kind::Machine(name) => Some(format!("[Computer: {name}]")),
        // An account's name with a space in it is hard to read escaped.
        Kind::Model(account, model) if model_word(account, "").contains('%') => {
            Some(format!("[Model: {model} of the account {account}]"))
        }
        _ => None,
    })
}

/// Points each reference in `text` at the copy a message kept, or at a new
/// one, after files got new names.
#[must_use]
pub fn renamed(text: &str, names: &[(String, String)]) -> String {
    let new = |id: &String| names.iter().find(|(old, _)| old == id).map(|(_, new)| new);
    replaced(text, |m| match &m.kind {
        Kind::Image(id) => Some(image_link(&m.label, new(id)?)),
        Kind::File(id) => Some(file_link(&m.label, new(id)?)),
        _ => None,
    })
}

/// `text` as it came from another computer, with its references pointed at
/// the copies kept here. A reference is matched by the name it shows.
pub(crate) fn matched(text: &str, files: &[DraftFile]) -> String {
    let mut free: Vec<&DraftFile> = files.iter().collect();
    let mut names: Vec<(String, String)> = Vec::new();
    for mention in find(text, false) {
        let (Kind::Image(old) | Kind::File(old)) = mention.kind else {
            continue;
        };
        if names.iter().any(|(known, _)| *known == old) {
            continue;
        }
        if let Some(at) = free.iter().position(|f| f.name == mention.label) {
            names.push((old, free.remove(at).reference().to_owned()));
        }
    }
    renamed(text, &names)
}

/// The references `text` makes to images and files that go along.
#[must_use]
pub fn attached(text: &str) -> Vec<String> {
    find(text, false)
        .into_iter()
        .filter_map(|m| match m.kind {
            Kind::Image(id) | Kind::File(id) => Some(id),
            _ => None,
        })
        .collect()
}

impl DraftFile {
    /// What names this file inside a prompt.
    #[must_use]
    pub fn reference(&self) -> &str {
        let token = self.token();
        token.strip_prefix("tasto:").unwrap_or(token)
    }

    /// The link that stands for this file in a prompt.
    #[must_use]
    pub fn link(&self) -> String {
        if self.mime.starts_with("image/") {
            image_link(&self.name, self.reference())
        } else {
            file_link(&self.name, self.reference())
        }
    }
}

/// A thread's own link inside a label is left to `thread_link`.
fn thread_mentions(text: &str) -> Vec<Mention> {
    thread_link::find(text)
        .into_iter()
        .filter_map(|f| {
            Some(Mention {
                range: f.range,
                kind: Kind::Thread(f.link),
                label: f.label?,
            })
        })
        .collect()
}
