//! A skill's YAML frontmatter, read the way skill files are written in the
//! wild rather than the way YAML is specified.
//!
//! Plain and quoted scalars, block scalars (`|` and `>` with their
//! indicators), a plain scalar continued on indented lines, and one level of
//! nested mapping, which is how `metadata:` is written. A full YAML parser is
//! deliberately not used: a skill with an unquoted `: ` in its description is
//! invalid YAML, and a strict parser drops the whole frontmatter where the
//! agents keep reading it.

/// The most frontmatter read from one file.
pub const LIMIT: usize = 64 * 1024;

/// One value under a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// A scalar, unquoted, with any block folded or kept as written.
    Text(String),
    /// One level of `key: value` under the key.
    Map(Vec<(String, String)>),
}

/// The frontmatter's keys in the order they appear.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Frontmatter {
    pub entries: Vec<(String, Value)>,
    /// Whether a plain scalar carries a bare `: `, which stricter agents
    /// refuse.
    pub unquoted_colon: bool,
}

impl Frontmatter {
    /// The scalar under `key`, if there is one.
    #[must_use]
    pub fn text(&self, key: &str) -> Option<&str> {
        self.entries.iter().find_map(|(name, value)| match value {
            Value::Text(text) if name == key => Some(text.as_str()),
            _ => None,
        })
    }

    /// The scalar under `key` inside the map under `map`.
    #[must_use]
    pub fn nested(&self, map: &str, key: &str) -> Option<&str> {
        self.entries.iter().find_map(|(name, value)| match value {
            Value::Map(pairs) if name == map => pairs
                .iter()
                .find(|(inner, _)| inner == key)
                .map(|(_, text)| text.as_str()),
            _ => None,
        })
    }
}

/// The frontmatter at the top of `text`, or an empty one where there is none.
#[must_use]
pub fn parse(text: &str) -> Frontmatter {
    let Some(rest) = text.strip_prefix("---") else {
        return Frontmatter::default();
    };
    let Some(start) = rest.find('\n') else {
        return Frontmatter::default();
    };
    let body = rest.get(start.saturating_add(1)..).unwrap_or("");
    let end = if body.starts_with("---") {
        Some(0)
    } else {
        body.find("\n---")
    };
    let Some(end) = end else {
        return Frontmatter::default();
    };
    let block = body.get(..end).unwrap_or("");
    if block.len() > LIMIT {
        return Frontmatter::default();
    }
    parse_block(block)
}

fn parse_block(block: &str) -> Frontmatter {
    let lines: Vec<&str> = block.split('\n').collect();
    let mut out = Frontmatter {
        entries: Vec::new(),
        unquoted_colon: has_unquoted_colon(&lines),
    };
    let mut index = 0_usize;
    for _ in 0..lines.len() {
        let Some(line) = lines.get(index) else { break };
        let skip = line.trim().is_empty()
            || line.trim_start().starts_with('#')
            || line.starts_with(char::is_whitespace)
            || !line.contains(':');
        if skip {
            index = index.saturating_add(1);
            continue;
        }
        let (key, rest) = line.split_once(':').unwrap_or((line, ""));
        let (value, next) = parse_value(&lines, index, rest.trim());
        out.entries.push((key.trim().to_owned(), value));
        index = next;
    }
    out
}

/// The value starting on line `index`, and the line after it.
fn parse_value(lines: &[&str], index: usize, rest: &str) -> (Value, usize) {
    let after = index.saturating_add(1);
    if let Some((folded, dedent)) = block_header(rest) {
        let (body, next) = indented(lines, after, dedent);
        let joined = if folded {
            body.iter()
                .map(|line| line.trim())
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            body.join("\n")
        };
        return (Value::Text(joined.trim().to_owned()), next);
    }
    let (body, next) = indented(lines, after, 0);
    if rest.is_empty() {
        if body.is_empty() {
            return (Value::Text(String::new()), after);
        }
        let pairs = body
            .iter()
            .filter_map(|line| line.split_once(':'))
            .map(|(key, value)| (key.trim().to_owned(), unquote(value.trim()).to_owned()))
            .collect();
        return (Value::Map(pairs), next);
    }
    if body.is_empty() {
        return (Value::Text(unquote(rest).to_owned()), after);
    }
    let mut joined = rest.to_owned();
    for line in &body {
        joined.push(' ');
        joined.push_str(line.trim());
    }
    (Value::Text(unquote(joined.trim()).to_owned()), next)
}

/// Whether `rest` opens a block scalar: folded or not, and the indentation
/// indicator if one is written. The chomping indicator changes only trailing
/// newlines, which a one-line description does not keep.
fn block_header(rest: &str) -> Option<(bool, usize)> {
    let mut chars = rest.chars();
    let folded = match chars.next()? {
        '>' => true,
        '|' => false,
        _ => return None,
    };
    let tail: String = chars.collect();
    if tail.chars().count() > 2 {
        return None;
    }
    let mut dedent = 0_usize;
    for ch in tail.chars() {
        match ch {
            '+' | '-' => {}
            '1'..='9' => dedent = ch.to_digit(10).map_or(0, |d| d as usize),
            _ => return None,
        }
    }
    Some((folded, dedent))
}

/// The indented lines from `start`, and where the next key begins.
fn indented(lines: &[&str], start: usize, dedent: usize) -> (Vec<String>, usize) {
    let mut body: Vec<String> = Vec::new();
    let mut index = start;
    for line in lines.iter().skip(start) {
        if !line.trim().is_empty() && !line.starts_with(char::is_whitespace) {
            break;
        }
        let text = if line.trim().is_empty() {
            String::new()
        } else if dedent > 0
            && line
                .get(..dedent)
                .is_some_and(|head| head.trim().is_empty())
        {
            line.get(dedent..).unwrap_or("").to_owned()
        } else {
            line.trim().to_owned()
        };
        body.push(text);
        index = index.saturating_add(1);
    }
    while body.last().is_some_and(String::is_empty) {
        body.pop();
    }
    (body, index)
}

fn has_unquoted_colon(lines: &[&str]) -> bool {
    lines.iter().any(|line| {
        if line.is_empty() || line.starts_with(char::is_whitespace) || line.starts_with('#') {
            return false;
        }
        let Some((_, rest)) = line.split_once(':') else {
            return false;
        };
        let rest = rest.trim();
        !rest.is_empty() && !rest.starts_with(['"', '\'', '|', '>']) && rest.contains(": ")
    })
}

fn unquote(value: &str) -> &str {
    for quote in ['"', '\''] {
        if value.len() >= 2 && value.starts_with(quote) && value.ends_with(quote) {
            return value.get(1..value.len().saturating_sub(1)).unwrap_or(value);
        }
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_shapes_skill_files_use() {
        let text = "---\nname: \"demo\"\ndescription: >\n  Folded over\n  two lines.\nwhen_to_use: |2\n    kept\nmetadata:\n  version: 1.2\nargument-hint: [a|b]\n---\nbody";
        let fm = parse(text);
        assert_eq!(fm.text("name"), Some("demo"));
        assert_eq!(fm.text("description"), Some("Folded over two lines."));
        assert_eq!(fm.text("when_to_use"), Some("kept"));
        assert_eq!(fm.nested("metadata", "version"), Some("1.2"));
        assert_eq!(fm.text("argument-hint"), Some("[a|b]"));
        assert!(!fm.unquoted_colon);
    }

    #[test]
    fn a_plain_scalar_continues_and_a_bare_colon_is_noticed() {
        let fm = parse("---\ndescription: Does a thing. Triggers on: x\n  and more\n---\n");
        assert_eq!(
            fm.text("description"),
            Some("Does a thing. Triggers on: x and more")
        );
        assert!(fm.unquoted_colon);
    }

    #[test]
    fn no_frontmatter_is_an_empty_one() {
        assert_eq!(parse("# Title\n"), Frontmatter::default());
        assert_eq!(parse("---\nname: x\n"), Frontmatter::default());
    }
}
