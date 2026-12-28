//! Finds mentions in text. The rules are T3 Code's `composerInlineTokens`.
use super::{Kind, MOST, Mention, base, decoded, target, thread_mentions};
use regex::Regex;
use std::{ops::Range, sync::LazyLock};

/// Marks that end a word without a space, as in `请看，@src`.
const SCRIPT: &str = "，。、；：！？（）「」『』【】《》〈〉〔〕…";
/// What may stand before a link or after it without being part of it.
const OPENING: &str = "(*~\"'“‘«»„‚‹›";
const CLOSING: &str = "*~)\"'«“‘‹.,!?;:…’”»›";
const AFTER_SKILL: &str = "*~.,;:!?…)]}\"'’”»";
/// The longest label and the longest address that are read.
const LABEL: usize = 2048;
const PLACE: usize = 8192;

macro_rules! pattern {
    ($name:ident, $source:expr) => {
        static $name: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new($source).ok());
    };
}

pattern!(AT, r#"(^|\s)@(?:"((?:\\.|[^"\\])*)"|([^\s@"]+))"#);
pattern!(
    PACKAGE,
    r#"^[a-z0-9][a-z0-9._-]*/[a-z0-9][a-z0-9._-]*(?:/[^\s@"]+)*$"#
);
pattern!(CALL, r"^[\p{XID_Start}_$][\p{XID_Continue}.$]*\(");
pattern!(
    SKILL,
    r"\p{Sc}([a-zA-Z0-9][a-zA-Z0-9_-]*(?::[a-zA-Z0-9_-]+)*)"
);
pattern!(
    MONEY,
    r"^[0-9][0-9_]*(?:[kK]|[mMbBtT]n?|[eE][0-9]+)?(?:-[0-9][0-9_]*(?:[kK]|[mMbBtT]n?|[eE][0-9]+)?)?$"
);
pattern!(MODEL, r#"(^|[\s,(\["'])model:([^\s/]+)/([^\s,"']+)"#);

fn fits(pattern: &LazyLock<Option<Regex>>, text: &str) -> bool {
    pattern.as_ref().is_some_and(|p| p.is_match(text))
}

/// Whether a word that ends at `at` is over: only closing marks come before
/// the next space.
fn ends(text: &str, at: usize, marks: &str, typing: bool) -> bool {
    let rest = text.get(at..).unwrap_or_default();
    for c in rest.chars().take(32) {
        if c.is_whitespace() || SCRIPT.contains(c) {
            return true;
        }
        if !marks.contains(c) {
            return false;
        }
    }
    !typing
}

/// Whether a word can start at `at`, with only `marks` between it and a space.
fn starts(text: &str, at: usize, marks: &str) -> bool {
    let before = text.get(..at).unwrap_or_default();
    for c in before.chars().rev().take(32) {
        if c.is_whitespace() || SCRIPT.contains(c) {
            return true;
        }
        if !marks.contains(c) {
            return false;
        }
    }
    before.len() <= 128
}

/// Fenced blocks and spans of code, which keep their words.
pub(super) fn code(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut fence: Option<(usize, usize)> = None;
    let mut from = 0_usize;
    for line in text.split_inclusive('\n').take(65_536) {
        let start = from;
        from = from.saturating_add(line.len());
        let ticks = line.trim_start().chars().take_while(|c| *c == '`').count();
        match fence {
            Some((open, count)) if ticks >= count => {
                found.push(open..from);
                fence = None;
            }
            Some(_) => (),
            None if ticks >= 3 => fence = Some((start, ticks)),
            None => spans(line, start, &mut found),
        }
    }
    if let Some((open, _)) = fence {
        found.push(open..text.len());
    }
    found
}

/// Spans of code inside one line.
fn spans(line: &str, start: usize, found: &mut Vec<Range<usize>>) {
    let mut at = 0_usize;
    for _ in 0..256 {
        let Some(open) = line.get(at..).and_then(|rest| rest.find('`')) else {
            return;
        };
        let open = at.saturating_add(open);
        let rest = line.get(open..).unwrap_or_default();
        let count = rest.bytes().take_while(|b| *b == b'`').count();
        let inner = open.saturating_add(count);
        let mark = "`".repeat(count);
        let Some(close) = line.get(inner..).and_then(|rest| rest.find(&mark)) else {
            at = inner;
            continue;
        };
        at = inner.saturating_add(close).saturating_add(count);
        found.push(start.saturating_add(open)..start.saturating_add(at));
    }
}

/// The label that ends right before `close`, with its start.
fn labelled(text: &str, close: usize) -> Option<(usize, String)> {
    let from = text.floor_char_boundary(close.saturating_sub(LABEL));
    let segment = text.get(from..close)?;
    let line = segment.rfind('\n').map_or(0, |n| n.saturating_add(1));
    let mut open = None;
    let mut chars = segment.get(line..)?.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '[' => open = Some(at),
            ']' => open = None,
            _ => (),
        }
    }
    let open = line.checked_add(open?)?;
    let raw = segment.get(open.checked_add(1)?..)?;
    let mut name = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        name.push(if c == '\\' { chars.next()? } else { c });
    }
    let name = name.replace("&#91;", "[").replace("&#93;", "]");
    Some((from.checked_add(open)?, name))
}

/// The link whose label ends at `close`.
fn link(text: &str, close: usize, typing: bool) -> Option<Mention> {
    let from = close.checked_add(2)?;
    let until = text.floor_char_boundary(from.saturating_add(PLACE).min(text.len()));
    let rest = text.get(from..until)?;
    let len = rest.find([')', ' ', '\n', '\t'])?;
    if !rest.get(len..)?.starts_with(')') {
        return None;
    }
    let end = from.checked_add(len)?.checked_add(1)?;
    let (mut open, name) = labelled(text, close)?;
    let kind = target(rest.get(..len)?, &name)?;
    match kind {
        // `thread_link` finds these, bare ones as well.
        Kind::Thread(_) => return None,
        Kind::Image(_) if text.get(..open)?.ends_with('!') => open = open.checked_sub(1)?,
        // A path is a chip only where T3 Code reads one. The rest cannot be
        // anything but ours.
        Kind::Path(_) if !(starts(text, open, OPENING) && ends(text, end, CLOSING, typing)) => {
            return None;
        }
        _ => (),
    }
    Some(Mention {
        range: open..end,
        kind,
        label: name,
    })
}

/// `[name](path)`, `![name](reference)` and links to threads.
pub(super) fn links(text: &str, typing: bool) -> Vec<Mention> {
    let mut found: Vec<Mention> = text
        .match_indices("](")
        .take(MOST.saturating_mul(4))
        .filter_map(|(close, _)| link(text, close, typing))
        .collect();
    found.extend(thread_mentions(text));
    found
}

/// The path without the marks that end a sentence.
fn without_marks(path: &str) -> &str {
    let mut rest = path;
    for _ in 0..64 {
        let Some(last) = rest.chars().next_back() else {
            break;
        };
        let count = |c: char| rest.matches(c).count();
        let loose = match last {
            ')' => count(')') > count('('),
            '）' => count('）') > count('（'),
            '（' => false,
            c => ".,!?;:…’”»›".contains(c) || SCRIPT.contains(c),
        };
        if !loose {
            break;
        }
        rest = rest.strip_suffix(last).unwrap_or(rest);
    }
    rest
}

/// `@path` and `@"a path"`.
pub(super) fn paths(text: &str, typing: bool) -> Vec<Mention> {
    let Some(pattern) = AT.as_ref().filter(|_| text.contains('@')) else {
        return Vec::new();
    };
    let read = |found: regex::Captures<'_>| {
        let whole = found.get(0)?;
        let over = text.get(whole.end()..)?.chars().next();
        if !over.map_or(!typing, char::is_whitespace) {
            return None;
        }
        let start = found.get(1)?.end();
        let (path, end) = if let Some(quoted) = found.get(2) {
            let path = quoted.as_str().replace("\\\"", "\"").replace("\\\\", "\\");
            (path, whole.end())
        } else {
            let raw = found.get(3)?;
            let path = without_marks(raw.as_str());
            if fits(&PACKAGE, path) || fits(&CALL, path) {
                return None;
            }
            (path.to_owned(), raw.start().checked_add(path.len())?)
        };
        (!path.is_empty()).then(|| Mention {
            range: start..end,
            label: base(&path).to_owned(),
            kind: Kind::Path(path),
        })
    };
    pattern
        .captures_iter(text)
        .take(MOST)
        .filter_map(read)
        .collect()
}

/// `$skill` and `model:account/model`.
pub(super) fn words(text: &str, typing: bool) -> Vec<Mention> {
    let mut found = Vec::new();
    if let Some(pattern) = SKILL.as_ref() {
        found.extend(
            pattern
                .captures_iter(text)
                .take(MOST)
                .filter_map(|part| skill(text, &part, typing)),
        );
    }
    if let Some(pattern) = MODEL.as_ref().filter(|_| text.contains("model:")) {
        found.extend(
            pattern
                .captures_iter(text)
                .take(MOST)
                .filter_map(|part| model(text, &part, typing)),
        );
    }
    found
}

/// A name with a letter in it that is no price. While it is typed, more may
/// come after `$name` and `$name:`.
fn skill(text: &str, part: &regex::Captures<'_>, typing: bool) -> Option<Mention> {
    let (whole, name) = (part.get(0)?, part.get(1)?.as_str());
    let open = typing && matches!(text.get(whole.end()..)?, "" | ":");
    let named = name.contains(|c: char| c.is_ascii_alphabetic());
    let word = starts(text, whole.start(), "*~") && ends(text, whole.end(), AFTER_SKILL, false);
    (!open && named && word && !fits(&MONEY, name)).then(|| Mention {
        range: whole.range(),
        kind: Kind::Skill(name.to_owned()),
        label: name.to_owned(),
    })
}

/// Brackets that close what the slug did not open are the sentence's.
fn slug(raw: &str) -> &str {
    let mut open = Vec::new();
    let mut end = raw.len();
    for (at, c) in raw.char_indices() {
        let fits = match c {
            '(' | '[' => {
                open.push(c);
                true
            }
            ')' => open.pop() == Some('('),
            ']' => open.pop() == Some('['),
            _ => true,
        };
        if !fits {
            end = at;
            break;
        }
    }
    let kept = raw.get(..end).unwrap_or(raw);
    kept.trim_end_matches(['.', ';', ':', '!', '?'])
}

fn model(text: &str, part: &regex::Captures<'_>, typing: bool) -> Option<Mention> {
    let (whole, account) = (part.get(0)?, part.get(2)?.as_str());
    let raw = part.get(3)?;
    let model = slug(raw.as_str());
    if model.is_empty() || (typing && whole.end() == text.len()) {
        return None;
    }
    Some(Mention {
        range: part.get(1)?.end()..raw.start().checked_add(model.len())?,
        kind: Kind::Model(decoded(account), model.to_owned()),
        label: model.to_owned(),
    })
}
