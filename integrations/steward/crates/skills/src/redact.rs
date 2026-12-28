//! Showing how an MCP server starts without showing what it signs in with.
//!
//! A server's command line or URL can carry a credential: a header, a token
//! flag, a key in a query string or in a path segment. Everything shaped like
//! one is replaced with `…` here, before it leaves the crate. Environment
//! values and header tables are never read into what is shown at all.

use crate::read::clip;

const HIDDEN: &str = "\u{2026}";

/// The words that mark an argument, a flag or a header as a secret.
const SECRET_WORDS: [&str; 14] = [
    "header",
    "token",
    "apikey",
    "api-key",
    "api_key",
    "password",
    "passwd",
    "secret",
    "credential",
    "cookie",
    "bearer",
    "private-key",
    "private_key",
    "auth",
];

fn names_a_secret(word: &str) -> bool {
    let lower = word.to_ascii_lowercase();
    SECRET_WORDS.iter().any(|secret| lower.contains(secret))
}

/// A command line, each argument judged on its own and the value after a
/// secret flag hidden whole.
#[must_use]
pub fn argv(args: &[String]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut hide_next = false;
    for arg in args.iter().take(256) {
        if hide_next {
            out.push(HIDDEN.to_owned());
            hide_next = false;
            continue;
        }
        hide_next = flag_alone(arg);
        out.push(text(arg));
    }
    clip(out.join(" ").trim(), 512)
}

/// A flag with its value in the next argument: `--api-key`, `--header`, `-H`.
fn flag_alone(arg: &str) -> bool {
    if arg == "-H" {
        return true;
    }
    arg.starts_with('-') && !arg.contains('=') && names_a_secret(arg.trim_start_matches('-'))
}

/// One argument, or one URL.
#[must_use]
pub fn text(arg: &str) -> String {
    let arg = clip(arg, 512);
    if let Some(flag) = arg.strip_prefix('-')
        && let Some((name, _)) = flag.split_once('=')
        && names_a_secret(name)
    {
        return format!("-{name}={HIDDEN}");
    }
    if let Some((name, _)) = arg.split_once('=') {
        let upper = name.to_ascii_uppercase();
        let envish = !name.is_empty()
            && name
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
            && ["KEY", "TOKEN", "SECRET", "PASSWORD"]
                .iter()
                .any(|word| upper.contains(word));
        if envish {
            return format!("{name}={HIDDEN}");
        }
    }
    if let Some((name, _)) = arg.split_once(':') {
        let header = !name.is_empty()
            && !name.contains("//")
            && name
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
            && names_a_secret(name);
        if header {
            return format!("{name}: {HIDDEN}");
        }
    }
    if arg.to_ascii_lowercase().contains("bearer ") {
        return HIDDEN.to_owned();
    }
    urls(&arg)
}

/// Every URL inside `text`, each with its secrets taken out.
fn urls(text: &str) -> String {
    let mut out = String::new();
    for (index, word) in text.split(' ').enumerate().take(256) {
        if index > 0 {
            out.push(' ');
        }
        match word.find("://") {
            Some(at) => {
                out.push_str(word.get(..at).unwrap_or(""));
                out.push_str(&url(word.get(at..).unwrap_or("")));
            }
            None => out.push_str(word),
        }
    }
    out
}

/// A URL from its `://` on: the user and password, the query, the fragment
/// and any path segment shaped like a key are hidden; the host and the route
/// stay.
fn url(rest: &str) -> String {
    let body = rest.strip_prefix("://").unwrap_or(rest);
    let (before_fragment, fragment) = body
        .split_once('#')
        .map_or((body, None), |(a, b)| (a, Some(b)));
    let (before_query, query) = before_fragment
        .split_once('?')
        .map_or((before_fragment, None), |(a, b)| (a, Some(b)));
    let (authority, path) = before_query
        .split_once('/')
        .map_or((before_query, None), |(a, b)| (a, Some(b)));
    let host = match authority.rsplit_once('@') {
        Some((_, host)) => format!("{HIDDEN}@{host}"),
        None => authority.to_owned(),
    };
    let mut out = format!("://{host}");
    if let Some(path) = path {
        for segment in path.split('/').take(64) {
            out.push('/');
            out.push_str(if opaque(segment) { HIDDEN } else { segment });
        }
    }
    if query.is_some() {
        out.push('?');
        out.push_str(HIDDEN);
    }
    if fragment.is_some() {
        out.push('#');
        out.push_str(HIDDEN);
    }
    out
}

/// A path segment long enough to be a key and shaped like no word: a route
/// is words such as `streamable-http`, a key is one long run with digits.
fn opaque(segment: &str) -> bool {
    if segment.chars().count() <= 20 {
        return false;
    }
    !segment
        .split(['-', '_', '.'])
        .filter(|word| !word.is_empty())
        .all(|word| word.chars().all(char::is_alphabetic) && word.chars().count() <= 16)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn flags_headers_and_env_shaped_values_are_hidden() {
        let shown = argv(&args(&[
            "npx",
            "mcp-remote",
            "https://me:pw@host.example/mcp/abcdef0123456789abcdef0123?key=1",
            "--header",
            "X-Api-Key: one two",
            "--token=abc",
            "API_KEY=xyz",
            "-H",
            "Authorization: Bearer q",
            "-h",
        ]));
        assert_eq!(
            shown,
            "npx mcp-remote https://\u{2026}@host.example/mcp/\u{2026}?\u{2026} --header \u{2026} \
             --token=\u{2026} API_KEY=\u{2026} -H \u{2026} -h"
        );
        assert!(!shown.contains("pw"));
        assert!(!shown.contains("xyz"));
    }

    #[test]
    fn a_route_and_a_plain_path_stay() {
        assert_eq!(
            text("https://mcp.example.com/v1/streamable-http"),
            "https://mcp.example.com/v1/streamable-http"
        );
        assert_eq!(text("Authorization: Bearer q"), "Authorization: \u{2026}");
        assert_eq!(
            text("/home/me/.local/bin/server"),
            "/home/me/.local/bin/server"
        );
    }
}
