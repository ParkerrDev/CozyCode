//! JSON with comments, the format OpenCode documents for its config.
//!
//! Comments and trailing commas are blanked in place rather than removed, and
//! every newline is kept, so a parser's line number still names a line of the
//! real file. The stripper knows where strings are: the first line of nearly
//! every OpenCode config is a `$schema` URL with `//` in it.

/// The text with `//` and `/* */` comments and trailing commas blanked.
#[must_use]
pub fn strip(text: &str) -> String {
    drop_trailing_commas(&blank_comments(text))
}

/// Where the scanner is: in code, in a string, or in either kind of comment.
#[derive(Clone, Copy, PartialEq, Eq)]
enum At {
    Code,
    Text,
    Escape,
    Line,
    Block,
}

fn blank_comments(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut at = At::Code;
    let mut index = 0_usize;
    // Each pass moves on at least one character, so this many passes is enough.
    for _ in 0..chars.len() {
        let Some(&ch) = chars.get(index) else { break };
        let next = chars.get(index.saturating_add(1)).copied();
        let (now, keep, step) = match (at, ch, next) {
            (At::Code, '"', _) | (At::Escape, _, _) => (At::Text, ch, 1),
            (At::Code, '/', Some('/')) => (At::Line, ' ', 1),
            (At::Code, '/', Some('*')) => (At::Block, ' ', 2),
            (At::Text, '\\', _) => (At::Escape, ch, 1),
            (At::Text, '"', _) | (At::Line, '\n', _) => (At::Code, ch, 1),
            (At::Block, '*', Some('/')) => (At::Code, ' ', 2),
            (At::Block, '\n', _) => (at, '\n', 1),
            (At::Line | At::Block, _, _) => (at, ' ', 1),
            (At::Code | At::Text, _, _) => (at, ch, 1),
        };
        out.push(keep);
        if step == 2 {
            out.push(' ');
        }
        at = now;
        index = index.saturating_add(step);
    }
    out
}

fn drop_trailing_commas(text: &str) -> String {
    let mut out: Vec<char> = text.chars().collect();
    let mut in_string = false;
    let mut escaped = false;
    let mut comma: Option<usize> = None;
    for index in 0..out.len() {
        let Some(&ch) = out.get(index) else { break };
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => {
                in_string = true;
                comma = None;
            }
            ',' => comma = Some(index),
            '}' | ']' => {
                if let Some(slot) = comma.and_then(|at| out.get_mut(at)) {
                    *slot = ' ';
                }
                comma = None;
            }
            _ if ch.is_whitespace() => {}
            _ => comma = None,
        }
    }
    out.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_url_in_a_string_survives_and_comments_go() {
        let text = "{\"$schema\": \"https://a/b\", // why\n/* two\nlines */ \"x\": [1,],}";
        let out = strip(text);
        assert_eq!(out.chars().count(), text.chars().count());
        assert_eq!(out.lines().count(), text.lines().count());
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["$schema"], "https://a/b");
        assert_eq!(value["x"][0], 1);
    }

    #[test]
    fn an_escaped_quote_does_not_end_a_string() {
        let out = strip(r#"{"a": "q\" // not a comment"}"#);
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["a"], "q\" // not a comment");
    }
}
