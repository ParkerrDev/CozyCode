//! The MCP servers each agent loads, from the files that declare them.
//!
//! Only a server's name, transport, command line or URL (with secrets
//! hidden) and whether it is on are read out. Environment tables, header
//! tables and stored tokens are never copied into what is reported; for
//! OpenCode, the token file is asked only whether a token has expired.

use crate::claude::{ClaudeState, object};
use crate::model::{Agent, Attention, Auth, McpEntry, McpServer, Note};
use crate::read::{self, ReadError};
use crate::redact;
use crate::roots::Environment;
use crate::sync::SyncState;
use reclaim::Context;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The most servers read from one file.
const MAX_SERVERS: usize = 256;

/// Every server of every agent, grouped by name.
#[must_use]
pub fn servers(
    context: &Context,
    env: &Environment,
    claude: &ClaudeState,
    sync: &SyncState,
    notes: &mut Vec<Note>,
) -> Vec<McpServer> {
    let mut entries = opencode(context, env, notes);
    entries.extend(claude_entries(claude));
    for (agent, file) in json_files(context) {
        let map = object(&file, read::MAX_READ, true, notes);
        entries.extend(json_servers(agent, &map, "mcpServers", &file));
    }
    for (agent, file) in [
        (Agent::Codex, context.home.join(".codex/config.toml")),
        (Agent::Grok, context.home.join(".grok/config.toml")),
    ] {
        entries.extend(toml_servers(agent, &file, notes));
    }
    let mut by_name: BTreeMap<String, McpServer> = BTreeMap::new();
    for (name, entry) in entries {
        let server = by_name.entry(name.clone()).or_insert_with(|| McpServer {
            synced: sync.has_mcp(&name),
            name,
            agents: Vec::new(),
            entries: Vec::new(),
            attention: Vec::new(),
        });
        if !server.agents.contains(&entry.agent) {
            server.agents.push(entry.agent);
        }
        if entry.auth == Auth::Expired && !server.attention.contains(&Attention::NeedsAuth) {
            server.attention.push(Attention::NeedsAuth);
        }
        server.entries.push(entry);
    }
    by_name.into_values().collect()
}

/// The agents that keep their servers in a JSON file's `mcpServers` table,
/// and that file: Cursor, Pi, Qwen Code and Antigravity.
#[must_use]
pub fn json_files(context: &Context) -> [(Agent, PathBuf); 4] {
    let home = &context.home;
    [
        (Agent::Cursor, home.join(".cursor/mcp.json")),
        (Agent::Pi, home.join(".pi/agent/mcp.json")),
        (Agent::Qwen, home.join(".qwen/settings.json")),
        (
            Agent::Antigravity,
            home.join(".gemini/config/mcp_config.json"),
        ),
    ]
}

fn text(value: Option<&Value>, limit: usize) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(|text| read::clip(text, limit))
}

/// The command and its arguments, as strings.
fn command_line(config: &Value) -> Vec<String> {
    let mut argv: Vec<String> = match config.get("command") {
        Some(Value::String(command)) => vec![command.clone()],
        Some(Value::Array(list)) => list
            .iter()
            .take(256)
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    };
    if let Some(args) = config.get("args").and_then(Value::as_array) {
        argv.extend(
            args.iter()
                .take(256)
                .map(|arg| arg.as_str().map_or_else(|| arg.to_string(), str::to_owned)),
        );
    }
    argv
}

/// The keys a remote server's address is under: `url` for most agents,
/// `httpUrl` for Qwen Code and `serverUrl` for Antigravity.
const URL_KEYS: [&str; 3] = ["url", "httpUrl", "serverUrl"];

fn url_of(config: &Value) -> Option<String> {
    URL_KEYS
        .iter()
        .find_map(|key| text(config.get(*key), 2048))
        .filter(|url| !url.is_empty())
}

fn target(config: &Value) -> String {
    match url_of(config) {
        Some(url) => redact::text(&url),
        None => redact::argv(&command_line(config)),
    }
}

fn entry(agent: Agent, config: &Value, transport: &str, source: &Path) -> McpEntry {
    let transport = if url_of(config).is_some() && transport == "stdio" {
        "http"
    } else {
        transport
    };
    McpEntry {
        agent,
        transport: text(config.get("type"), 32).unwrap_or_else(|| transport.to_owned()),
        target: target(config),
        enabled: Some(config.get("enabled").and_then(Value::as_bool) != Some(false)),
        auth: Auth::Unknown,
        scope: "user".into(),
        source: source.to_path_buf(),
    }
}

/// The servers in a JSON table: Claude Code's and Cursor's `mcpServers`.
fn json_servers(
    agent: Agent,
    map: &Map<String, Value>,
    key: &str,
    source: &Path,
) -> Vec<(String, McpEntry)> {
    map.get(key)
        .and_then(Value::as_object)
        .map(|servers| {
            servers
                .iter()
                .take(MAX_SERVERS)
                .filter(|(_, config)| config.is_object())
                .map(|(name, config)| {
                    (read::clip(name, 128), entry(agent, config, "stdio", source))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn claude_entries(claude: &ClaudeState) -> Vec<(String, McpEntry)> {
    let mut out = json_servers(
        Agent::Claude,
        &claude.state,
        "mcpServers",
        &claude.state_file,
    );
    for entry in &mut out {
        entry.1.enabled = Some(true);
    }
    let connectors = claude
        .state
        .get("claudeAiMcpEverConnected")
        .and_then(Value::as_array);
    for name in connectors
        .into_iter()
        .flatten()
        .take(MAX_SERVERS)
        .filter_map(Value::as_str)
    {
        out.push((
            read::clip(name, 128),
            McpEntry {
                agent: Agent::Claude,
                transport: "http".into(),
                target: String::new(),
                enabled: None,
                auth: Auth::Unknown,
                scope: "account".into(),
                source: claude.state_file.clone(),
            },
        ));
    }
    out
}

/// `[mcp_servers.NAME]` tables: Codex's and Grok's.
fn toml_servers(agent: Agent, file: &Path, notes: &mut Vec<Note>) -> Vec<(String, McpEntry)> {
    let table = match read::toml(file) {
        Ok(table) => table,
        Err(ReadError::Absent) => return Vec::new(),
        Err(error) => {
            notes.push(Note {
                what: file.display().to_string(),
                detail: error.to_string(),
            });
            return Vec::new();
        }
    };
    let Some(servers) = table.get("mcp_servers").and_then(toml::Value::as_table) else {
        return Vec::new();
    };
    servers
        .iter()
        .take(MAX_SERVERS)
        .filter_map(|(name, config)| {
            let config = serde_json::to_value(config.as_table()?).ok()?;
            let transport = if config.get("url").is_some() {
                "http"
            } else {
                "stdio"
            };
            Some((
                read::clip(name, 128),
                entry(agent, &config, transport, file),
            ))
        })
        .collect()
}

/// OpenCode's `mcp` table from every config it merges, in its order: the
/// global file, `OPENCODE_CONFIG`, then `OPENCODE_CONFIG_CONTENT`. A server
/// written by agent-sync sits one level down, under `mcp.servers`.
fn opencode(
    context: &Context,
    env: &Environment,
    notes: &mut Vec<Note>,
) -> Vec<(String, McpEntry)> {
    let live = crate::walk::opencode_file(context);
    let mut sources: Vec<(PathBuf, Map<String, Value>)> =
        vec![(live.clone(), object(&live, read::MAX_READ, true, notes))];
    if let Some(extra) = env
        .opencode_config
        .as_deref()
        .map(Path::new)
        .filter(|path| path.is_absolute())
    {
        sources.push((
            extra.to_path_buf(),
            object(extra, read::MAX_READ, true, notes),
        ));
    }
    if let Some(inline) = env.opencode_config_content.as_deref() {
        let name = PathBuf::from("OPENCODE_CONFIG_CONTENT");
        match read::parse_json(inline, true) {
            Ok(Value::Object(map)) if inline.len() <= 1024 * 1024 => sources.push((name, map)),
            Ok(_) => notes.push(Note {
                what: "OPENCODE_CONFIG_CONTENT".into(),
                detail: "not an object, or too large".into(),
            }),
            Err(error) => notes.push(Note {
                what: "OPENCODE_CONFIG_CONTENT".into(),
                detail: error.to_string(),
            }),
        }
    }
    let auth = auth_file(context);
    let mut merged: BTreeMap<String, McpEntry> = BTreeMap::new();
    for (source, config) in &sources {
        for (name, server) in opencode_table(config) {
            let mut found = entry(Agent::Opencode, server, "local", source);
            found.auth = opencode_auth(&auth, &name, context.now);
            merged.insert(name, found);
        }
    }
    merged.into_iter().collect()
}

fn opencode_table(config: &Map<String, Value>) -> Vec<(String, &Value)> {
    let Some(mcp) = config.get("mcp").and_then(Value::as_object) else {
        return Vec::new();
    };
    let is_server = |value: &Value| {
        ["type", "command", "url"]
            .iter()
            .any(|key| value.get(key).is_some())
    };
    let mut out = Vec::new();
    for (name, value) in mcp.iter().take(MAX_SERVERS) {
        if is_server(value) {
            out.push((read::clip(name, 128), value));
        } else if name == "servers" {
            let nested = value.as_object().into_iter().flatten().take(MAX_SERVERS);
            out.extend(
                nested
                    .filter(|(_, v)| is_server(v))
                    .map(|(n, v)| (read::clip(n, 128), v)),
            );
        }
    }
    out
}

fn auth_file(context: &Context) -> Map<String, Value> {
    let path = context.data_home.join("opencode/mcp-auth.json");
    match read::json(&path, read::MAX_READ, false) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

/// Whether OpenCode's stored token for `name` has expired. Only the expiry
/// is looked at.
fn opencode_auth(auth: &Map<String, Value>, name: &str, now: i64) -> Auth {
    let expires = auth
        .get(name)
        .and_then(|entry| entry.get("tokens"))
        .and_then(|tokens| tokens.get("expiresAt"))
        .and_then(Value::as_i64);
    match expires {
        Some(at) if at > now => Auth::Connected,
        Some(_) => Auth::Expired,
        None => Auth::Unknown,
    }
}

/// How to start one stdio server, as one agent's config says. It holds the
/// environment the server is given, so it is never serialised and its
/// `Debug` shows only the names of those variables.
#[derive(Clone, PartialEq, Eq)]
pub struct Launch {
    pub name: String,
    pub agent: Agent,
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

impl std::fmt::Debug for Launch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self.env.iter().map(|(key, _)| key.as_str()).collect();
        f.debug_struct("Launch")
            .field("name", &self.name)
            .field("agent", &self.agent)
            .field("program", &self.program)
            .field("env", &names)
            .finish_non_exhaustive()
    }
}

fn launch(agent: Agent, name: &str, config: &Value, env_key: &str) -> Option<Launch> {
    if url_of(config).is_some() || config.get("enabled").and_then(Value::as_bool) == Some(false) {
        return None;
    }
    let mut argv = command_line(config).into_iter();
    let program = argv.next().filter(|program| !program.is_empty())?;
    let env = config
        .get(env_key)
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .take(256)
        .filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_owned())))
        .collect();
    Some(Launch {
        name: read::clip(name, 128),
        agent,
        program,
        args: argv.take(256).collect(),
        env,
    })
}

/// How each agent would start each of its stdio servers, Claude Code's
/// first: every server that is on and has a command, by name, with the
/// first agent that declares it. Remote servers are left out.
#[must_use]
pub fn launches(context: &Context, env: &Environment) -> Vec<Launch> {
    let mut notes = Vec::new();
    let mut tables: Vec<(Agent, Map<String, Value>, &str, &str)> = Vec::new();
    let claude = object(
        &context.home.join(".claude.json"),
        read::LARGE_READ,
        false,
        &mut notes,
    );
    tables.push((Agent::Claude, claude, "mcpServers", "env"));
    for (agent, file) in json_files(context) {
        let map = object(&file, read::MAX_READ, true, &mut notes);
        tables.push((agent, map, "mcpServers", "env"));
    }
    let mut out: BTreeMap<String, Launch> = BTreeMap::new();
    for (agent, map, key, env_key) in &tables {
        let servers = map
            .get(*key)
            .and_then(Value::as_object)
            .into_iter()
            .flatten();
        for (name, config) in servers.take(MAX_SERVERS) {
            if let Some(found) = launch(*agent, name, config, env_key) {
                out.entry(found.name.clone()).or_insert(found);
            }
        }
    }
    for found in opencode_launches(context, env) {
        out.entry(found.name.clone()).or_insert(found);
    }
    out.into_values().collect()
}

/// OpenCode's local servers, whose `command` is one list and whose
/// variables are under `environment`.
fn opencode_launches(context: &Context, env: &Environment) -> Vec<Launch> {
    let mut notes = Vec::new();
    let live = crate::walk::opencode_file(context);
    let mut configs = vec![object(&live, read::MAX_READ, true, &mut notes)];
    if let Some(extra) = env
        .opencode_config
        .as_deref()
        .map(Path::new)
        .filter(|path| path.is_absolute())
    {
        configs.push(object(extra, read::MAX_READ, true, &mut notes));
    }
    let mut out = Vec::new();
    for config in &configs {
        for (name, server) in opencode_table(config) {
            out.extend(launch(Agent::Opencode, &name, server, "environment"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every agent's config, each with a secret in every place one can be.
    fn configs(h: &Path) {
        for dir in [
            ".config/opencode",
            ".codex",
            ".grok",
            ".cursor",
            ".local/share/opencode",
        ] {
            std::fs::create_dir_all(h.join(dir)).unwrap();
        }
        std::fs::write(
            h.join(".config/opencode/opencode.jsonc"),
            "{ // c\n\"mcp\": {\"gh\": {\"type\": \"remote\", \"url\": \"https://x.example/mcp?key=SECRET1\", \"headers\": {\"A\": \"SECRET2\"}},\n\"servers\": {\"sync\": {\"type\": \"local\", \"command\": [\"srv\", \"--token\", \"SECRET3\"], \"environment\": {\"K\": \"SECRET4\"}, \"enabled\": false}}}}",
        )
        .unwrap();
        std::fs::write(
            h.join(".local/share/opencode/mcp-auth.json"),
            r#"{"gh":{"tokens":{"accessToken":"SECRET5","expiresAt":10}}}"#,
        )
        .unwrap();
        std::fs::write(h.join(".codex/config.toml"), "[mcp_servers.gh]\nurl = \"https://x.example/mcp\"\nhttp_headers = { A = \"SECRET6\" }\n[mcp_servers.local]\ncommand = \"run\"\nargs = [\"API_KEY=SECRET7\"]\nenv = { K = \"SECRET8\" }\n").unwrap();
        std::fs::write(
            h.join(".grok/config.toml"),
            "[mcp_servers.gh]\ncommand = \"gh\"\n",
        )
        .unwrap();
        std::fs::write(
            h.join(".cursor/mcp.json"),
            r#"{"mcpServers":{"gh":{"url":"https://x.example/mcp","headers":{"A":"SECRET9"}}}}"#,
        )
        .unwrap();
        std::fs::write(h.join(".claude.json"), r#"{"mcpServers":{"gh":{"type":"http","url":"https://u:SECRET10@x.example/mcp"}},"claudeAiMcpEverConnected":["Docs"]}"#).unwrap();
    }

    #[test]
    fn every_agent_s_servers_are_read_grouped_and_never_leak_secrets() {
        let home = tempfile::tempdir().unwrap();
        let context = Context::under(home.path(), 1_000).unwrap();
        configs(home.path());
        let mut notes = Vec::new();
        let claude = ClaudeState::read(&context, &mut notes);
        let found = servers(
            &context,
            &Environment::default(),
            &claude,
            &SyncState::default(),
            &mut notes,
        );
        assert!(notes.is_empty(), "{notes:?}");
        let json = serde_json::to_string(&found).unwrap();
        assert!(!json.contains("SECRET"), "{json}");
        let names: Vec<&str> = found.iter().map(|server| server.name.as_str()).collect();
        assert_eq!(names, ["Docs", "gh", "local", "sync"]);
        let gh = &found[1];
        assert_eq!(
            gh.agents,
            [
                Agent::Opencode,
                Agent::Claude,
                Agent::Cursor,
                Agent::Codex,
                Agent::Grok
            ]
        );
        assert_eq!(gh.attention, [Attention::NeedsAuth]);
        let sync = &found[3];
        assert_eq!(sync.entries[0].enabled, Some(false));
        assert_eq!(sync.entries[0].target, "srv --token \u{2026}");
        assert_eq!(found[0].entries[0].enabled, None);
    }

    #[test]
    fn pi_qwen_and_antigravity_are_read_and_launches_keep_their_env_hidden() {
        let home = tempfile::tempdir().unwrap();
        let h = home.path();
        let context = Context::under(h, 1_000).unwrap();
        for dir in [".pi/agent", ".qwen", ".gemini/config"] {
            std::fs::create_dir_all(h.join(dir)).unwrap();
        }
        std::fs::write(
            h.join(".pi/agent/mcp.json"),
            r#"{"mcpServers":{"one":{"command":"srv","args":["a"],"env":{"K":"SECRET1"}}}}"#,
        )
        .unwrap();
        std::fs::write(
            h.join(".qwen/settings.json"),
            "{ // c\n\"mcpServers\":{\"web\":{\"httpUrl\":\"https://x.example/mcp\"}}}",
        )
        .unwrap();
        std::fs::write(
            h.join(".gemini/config/mcp_config.json"),
            r#"{"mcpServers":{"web":{"serverUrl":"https://x.example/mcp"},"one":{"command":"srv"}}}"#,
        )
        .unwrap();
        let mut notes = Vec::new();
        let claude = ClaudeState::read(&context, &mut notes);
        let found = servers(
            &context,
            &Environment::default(),
            &claude,
            &SyncState::default(),
            &mut notes,
        );
        assert!(notes.is_empty(), "{notes:?}");
        let web = found.iter().find(|server| server.name == "web").unwrap();
        assert_eq!(web.agents, [Agent::Qwen, Agent::Antigravity]);
        assert!(web.entries.iter().all(|entry| entry.transport == "http"));
        let launches = launches(&context, &Environment::default());
        assert_eq!(launches.len(), 1);
        let one = &launches[0];
        assert_eq!((one.agent, one.program.as_str()), (Agent::Pi, "srv"));
        assert_eq!(one.env, [("K".to_owned(), "SECRET1".to_owned())]);
        assert!(!format!("{one:?}").contains("SECRET1"));
    }
}
