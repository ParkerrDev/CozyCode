//! Matching the names harnesses give tool calls to MCP servers and their
//! tools, and the names in invocations to installed skills.
//!
//! Harnesses spell an MCP tool differently: `mcp__<server>__<tool>` (Claude
//! Code, Codex, and steward's own spelling of the rest), `mcp_<server>_<tool>`
//! (Antigravity), `<server>__<tool>` (Grok's `use_tool`) and
//! `<server>_<tool>` (OpenCode). Codex makes a server's dashes underscores,
//! and T3 Code keys its server per thread (`t3-code-<thread id>`), so names
//! are compared with every run of other characters made `_`, after the
//! thread id is taken off.

use crate::model::Harness;
use std::collections::BTreeMap;

/// A name with letters lowered and anything but a letter or digit made `_`.
#[must_use]
pub fn norm(name: &str) -> String {
    name.chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect()
}

fn is_uuid(text: &str) -> bool {
    let groups: Vec<usize> = text.split('-').map(str::len).collect();
    groups == [8, 4, 4, 4, 12] && text.chars().all(|ch| ch == '-' || ch.is_ascii_hexdigit())
}

/// A server key with a trailing thread id taken off: `t3-code-<uuid>`.
#[must_use]
pub fn instance(server: &str) -> &str {
    let len = server.len();
    if len > 37
        && let Some(tail) = server.get(len.saturating_sub(36)..)
        && is_uuid(tail)
        && let Some(head) = server.get(..len.saturating_sub(37))
    {
        return head;
    }
    server
}

/// The MCP servers known by name, and which servers list each tool.
#[derive(Debug, Default)]
pub struct Servers {
    /// Normalised name to the name as configured.
    by_norm: BTreeMap<String, String>,
    tools: BTreeMap<String, Vec<String>>,
}

impl Servers {
    /// The servers `names` names, and the tools `tools` gives each. Where
    /// two names differ only in punctuation, the first stands for both.
    #[must_use]
    pub fn new(names: &[String], tools: &BTreeMap<String, Vec<String>>) -> Self {
        let mut by_norm = BTreeMap::new();
        for name in names {
            by_norm.entry(norm(name)).or_insert_with(|| name.clone());
        }
        let mut by_tool: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (server, list) in tools {
            for tool in list.iter().take(4096) {
                by_tool
                    .entry(tool.clone())
                    .or_default()
                    .push(server.clone());
            }
        }
        Self {
            by_norm,
            tools: by_tool,
        }
    }

    /// The configured name of a server spelled `spelled`.
    fn named(&self, spelled: &str) -> Option<&String> {
        self.by_norm.get(&norm(instance(spelled)))
    }

    /// The longest configured server `rest` starts with, then `_`, and the
    /// tool after it.
    fn prefixed(&self, rest: &str) -> Option<(String, String)> {
        let normed = norm(rest);
        let (found, name) = self
            .by_norm
            .iter()
            .filter(|(key, _)| {
                normed.len() > key.len()
                    && normed.starts_with(key.as_str())
                    && normed.get(key.len()..key.len().saturating_add(1)) == Some("_")
            })
            .max_by_key(|(key, _)| key.len())?;
        let skip = found.chars().count().saturating_add(1);
        let tool: String = rest.chars().skip(skip).collect();
        (!tool.is_empty()).then(|| (name.clone(), tool))
    }

    /// The server and tool a call named `raw` in `harness` went to, if it
    /// went to an MCP server.
    #[must_use]
    pub fn resolve(&self, harness: Harness, raw: &str) -> Option<(String, String)> {
        if let Some(rest) = raw.strip_prefix("mcp__") {
            let (server, tool) = rest.split_once("__")?;
            let name = self
                .named(server)
                .cloned()
                .unwrap_or_else(|| instance(server).to_owned());
            return (!tool.is_empty()).then(|| (name, tool.to_owned()));
        }
        if let Some(rest) = raw.strip_prefix("mcp_") {
            return self.prefixed(rest);
        }
        if let Some((server, tool)) = raw.split_once("__")
            && let Some(name) = self.named(server)
        {
            return Some((name.clone(), tool.to_owned()));
        }
        match harness {
            Harness::Opencode => self.prefixed(raw),
            Harness::Qwen | Harness::Pi => match self.tools.get(raw).map(Vec::as_slice) {
                Some([only]) => Some((only.clone(), raw.to_owned())),
                _ => None,
            },
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_spelling_finds_its_server() {
        let names: Vec<String> = ["t3-code", "claude.ai Claude Docs", "agent-browser", "agent"]
            .iter()
            .map(|n| (*n).to_owned())
            .collect();
        let mut tools = BTreeMap::new();
        tools.insert("agent-browser".to_owned(), vec!["snapshot".to_owned()]);
        let servers = Servers::new(&names, &tools);
        let pair = |s: &str, t: &str| Some((s.to_owned(), t.to_owned()));
        let all = [
            (
                Harness::Codex,
                "mcp__t3_code__preview_open",
                pair("t3-code", "preview_open"),
            ),
            (
                Harness::Claude,
                "mcp__claude_ai_Claude_Docs__batch",
                pair("claude.ai Claude Docs", "batch"),
            ),
            (
                Harness::Opencode,
                "mcp__t3-code-63c366bf-b3bb-48f4-863c-4fadda9efb92__create_threads",
                pair("t3-code", "create_threads"),
            ),
            (
                Harness::Antigravity,
                "mcp_t3-code_t3_thread_read",
                pair("t3-code", "t3_thread_read"),
            ),
            (
                Harness::Opencode,
                "agent-browser_snapshot",
                pair("agent-browser", "snapshot"),
            ),
            (Harness::Grok, "mcp__codex_apps__x", pair("codex_apps", "x")),
            (Harness::Qwen, "snapshot", pair("agent-browser", "snapshot")),
            (Harness::Claude, "Bash", None),
            (Harness::Opencode, "shell", None),
        ];
        for (harness, raw, want) in all {
            assert_eq!(servers.resolve(harness, raw), want, "{raw}");
        }
    }
}
