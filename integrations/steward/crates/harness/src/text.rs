//! Reading names out of text: the files inside a skill that a tool call
//! touches, the `/name` and `$name` a person typed, the tools a Code Mode
//! script calls, and whether a tool reads.

/// The most matches taken from one piece of text.
const MAX_MATCHES: usize = 64;
/// The longest name kept.
const MAX_NAME: usize = 64;

fn name_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | ':')
}

fn ident_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '_' | '$')
}

/// Where a path in text ends.
fn path_end(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '"' | '\'' | '`' | '\\' | ',' | ';' | ')' | '|' | '&' | '<' | '>'
        )
}

/// Every `skills/<name>/<path>` in `text`: the skill's folder name and the
/// path inside it, at most once each.
#[must_use]
pub fn skill_files(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (at, _) in text.match_indices("skills/").take(MAX_MATCHES) {
        let rest = text.get(at.saturating_add(7)..).unwrap_or("");
        let name: String = rest.chars().take_while(|ch| name_char(*ch)).collect();
        if name.is_empty() || name.len() > MAX_NAME || name.starts_with('.') {
            continue;
        }
        let Some(after) = rest.get(name.len()..).and_then(|r| r.strip_prefix('/')) else {
            continue;
        };
        let inner: String = after
            .chars()
            .take_while(|ch| !path_end(*ch))
            .take(256)
            .collect();
        let inner = inner.trim_end_matches(['.', ':']).to_owned();
        if inner.is_empty() || inner.ends_with('/') || inner.contains('*') {
            continue;
        }
        let found = (name, inner);
        if !out.contains(&found) {
            out.push(found);
        }
    }
    out
}

/// Every `/name` and `$name` a person typed: at the start of the text or
/// after a space, `>` or `(`, and ending at the end, a space, `<` or
/// punctuation, never at `/` (which makes it a path). The sigil is kept.
#[must_use]
pub fn mentions(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut before = ' ';
    let mut chars = text.char_indices().peekable();
    let mut seen = 0_usize;
    while let Some((at, ch)) = chars.next() {
        seen = seen.saturating_add(1);
        if seen > 1_000_000 || out.len() >= MAX_MATCHES {
            break;
        }
        let opens = before.is_whitespace() || matches!(before, '>' | '(');
        before = ch;
        if !(opens && matches!(ch, '/' | '$')) {
            continue;
        }
        let rest = text.get(at.saturating_add(1)..).unwrap_or("");
        let name: String = rest.chars().take_while(|c| name_char(*c)).collect();
        let next = rest.get(name.len()..).and_then(|r| r.chars().next());
        let ends = next.is_none_or(|c| {
            c.is_whitespace() || matches!(c, '<' | '.' | ',' | '!' | '?' | ')' | '"' | '\'')
        });
        let name = name.trim_end_matches(['.', ':']);
        let plain = name.chars().next().is_some_and(|c| c.is_ascii_alphabetic());
        if ends && plain && name.len() >= 2 && name.len() <= MAX_NAME {
            out.push(format!("{ch}{name}"));
        }
        while chars.peek().is_some_and(|(_, c)| name_char(*c)) {
            before = chars.next().map_or(' ', |(_, c)| c);
        }
    }
    out
}

/// The tools a Code Mode script calls: `tools.name(`, `tools.server.tool(`
/// and `tools["server"].tool(`. Two-part names come back as
/// `mcp__server__tool`, one-part names as they are.
#[must_use]
pub fn script_calls(code: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (at, _) in code.match_indices("tools").take(1024) {
        if out.len() >= MAX_MATCHES * 4 {
            break;
        }
        let prior = code.get(..at).and_then(|head| head.chars().next_back());
        if prior.is_some_and(|ch| ident_char(ch) || ch == '.') {
            continue;
        }
        let rest = code.get(at.saturating_add(5)..).unwrap_or("");
        if let Some(name) = script_call(rest) {
            out.push(name);
        }
    }
    out
}

/// One call after `tools`.
fn script_call(rest: &str) -> Option<String> {
    let (first, rest) = if let Some(dotted) = rest.strip_prefix('.') {
        take_ident(dotted)
    } else {
        let inner = rest.strip_prefix('[')?;
        let quote = inner.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let inner = inner.get(1..)?;
        let end = inner.find(quote)?;
        let name = inner.get(..end)?.to_owned();
        let after = inner.get(end.saturating_add(1)..)?.strip_prefix(']')?;
        (name, after)
    };
    if first.is_empty() || first.len() > 128 {
        return None;
    }
    let rest = rest.trim_start();
    if rest.starts_with('(') {
        return Some(first);
    }
    let (second, after) = take_ident(rest.strip_prefix('.')?);
    (!second.is_empty() && after.trim_start().starts_with('('))
        .then(|| format!("mcp__{first}__{second}"))
}

fn take_ident(text: &str) -> (String, &str) {
    let name: String = text
        .chars()
        .take_while(|ch| ident_char(*ch) || *ch == '-')
        .collect();
    let rest = text.get(name.len()..).unwrap_or("");
    (name, rest)
}

/// How a tool touches files, judged by its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// A file reader.
    Read,
    /// A shell, or a script that runs commands.
    Shell,
    /// Anything else, editors included.
    Other,
}

/// What a tool of this name does with the files it names.
#[must_use]
pub fn access(tool: &str) -> Access {
    let lower = tool.to_ascii_lowercase();
    let read = [
        "read",
        "read_file",
        "readfile",
        "view",
        "view_file",
        "cat",
        "open_file",
    ];
    let shell = [
        "bash",
        "shell",
        "exec",
        "exec_command",
        "execute",
        "run_terminal_command",
        "run_shell_command",
        "terminal",
        "local_shell",
        "run_command",
    ];
    if read.contains(&lower.as_str()) {
        Access::Read
    } else if shell.contains(&lower.as_str()) {
        Access::Shell
    } else {
        Access::Other
    }
}

/// Whether a shell command looks like it changes files rather than reads
/// them, so the skill files it names are not counted as read.
#[must_use]
pub fn writes(command: &str) -> bool {
    let markers = [
        "sed -i",
        " > ",
        ">>",
        "cp ",
        "mv ",
        "rm ",
        "ln ",
        "tee ",
        "git ",
        "chmod ",
        "apply_patch",
        "install ",
        "rsync ",
    ];
    markers.iter().any(|marker| command.contains(marker))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skill_files_are_found_in_commands_and_json() {
        let text = r#"{"cmd":"sed -n 1,80p /home/me/.agents/skills/prune/SKILL.md && cat ~/.claude/skills/power-of-ten-rust/references/rationale.md","x":"skills/.system/a/SKILL.md skills/*/SKILL.md"}"#;
        assert_eq!(
            skill_files(text),
            [
                ("prune".to_owned(), "SKILL.md".to_owned()),
                (
                    "power-of-ten-rust".to_owned(),
                    "references/rationale.md".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn mentions_skip_paths_and_keep_their_sigil() {
        let text = "<command-name>/prune</command-name> use $chatgpt-subagents. see /home/me/x and /tmp, (/omarchy) a/b $5";
        assert_eq!(
            mentions(text),
            ["/prune", "$chatgpt-subagents", "/tmp", "/omarchy"]
        );
    }

    #[test]
    fn script_calls_take_every_spelling() {
        let code = "const r = await tools.mcp__t3_code__preview_open({});\nawait tools[\"t3-code-1a\"].t3_thread_read({ a: 1 });\ntools.steward.disk_report ({}); mytools.x(); tools.exec_command({cmd:'ls'})";
        assert_eq!(
            script_calls(code),
            [
                "mcp__t3_code__preview_open",
                "mcp__t3-code-1a__t3_thread_read",
                "mcp__steward__disk_report",
                "exec_command"
            ]
        );
    }

    #[test]
    fn readers_and_writers_are_told_apart() {
        assert_eq!(access("Read"), Access::Read);
        assert_eq!(access("exec_command"), Access::Shell);
        assert_eq!(access("Edit"), Access::Other);
        assert!(writes("cp a skills/x/SKILL.md"));
        assert!(!writes("cat skills/x/SKILL.md"));
    }
}
