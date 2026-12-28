//! The text CozyCode prepares. No environment, provider arguments or credentials.
pub mod library;
use crate::{Result, Store, run::Request, switches::Switch};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};

const FILE: &str = ".cozycode-input.json";
const LIMIT: u64 = 4_194_304;
pub(crate) type Notes = Vec<(&'static str, String)>;
type Lengths = Vec<(&'static str, usize)>;

#[derive(Default)]
pub(crate) struct Layout {
    full: Lengths,
    resumed: Lengths,
}

impl Layout {
    pub fn new(history: usize, prompt: usize, original: usize, notes: &Notes, lab: usize) -> Self {
        let append = |parts: &mut Lengths| {
            parts.extend(
                notes
                    .iter()
                    .map(|(name, n)| (*name, n.len().saturating_add(2))),
            );
        };
        let mut full = vec![("Conversation", history), ("Your request", prompt)];
        append(&mut full);
        full.push(("Response preferences", lab));
        let mut resumed = vec![("Your request", original)];
        append(&mut resumed);
        Self { full, resumed }
    }

    pub fn surround(&mut self, before: usize, after: usize) {
        for parts in [&mut self.full, &mut self.resumed] {
            parts.insert(0, ("Inbox", before));
            parts.push(("Environment", after));
        }
    }

    pub fn split(&self, text: &str, short: bool) -> Vec<Part> {
        let lengths = if short { &self.resumed } else { &self.full };
        let mut rest = text;
        let mut out = Vec::new();
        for &(name, len) in lengths.iter().filter(|(_, len)| *len > 0) {
            let Some((body, next)) = rest.split_at_checked(len) else {
                return vec![part("Request", text)];
            };
            if name == "Environment" {
                environment(&mut out, body);
            } else {
                out.push(part(name, body));
            }
            rest = next;
        }
        if rest.is_empty() {
            out
        } else {
            vec![part("Request", text)]
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Part {
    pub name: String,
    pub body: String,
}

pub(crate) fn environment(out: &mut Vec<Part>, mut rest: &str) {
    let mut name = "Environment";
    for (marker, next) in [
        ("\nConfigured MCP (", "MCP overview"),
        ("\nLocal skills (", "Skill overview"),
        ("\nActionShell actions (", "Action overview"),
        ("\nUser shell activity (", "Recent commands"),
    ] {
        if let Some(i) = rest.find(marker) {
            let (before, after) = rest.split_at(i);
            out.push(part(name, before));
            rest = after;
            name = next;
        }
    }
    out.push(part(name, rest));
}

pub(crate) fn part(name: &str, body: &str) -> Part {
    Part {
        name: name.into(),
        body: body.into(),
    }
}

#[derive(Serialize, Deserialize, Debug)]
struct Capture {
    turn: String,
    provider: String,
    resumed: bool,
    parts: Vec<Part>,
}

fn save(req: &Request, text: &str, rpc: bool, resumed: bool) -> Result<()> {
    let Some(watch) = &req.watch else {
        return Ok(());
    };
    let Some(folder) = &watch.scratch else {
        return Ok(());
    };
    if !Switch::Capture.on(&watch.db)? || text.len() > 2_000_000 {
        return Ok(());
    }
    persist(
        folder,
        watch,
        provider(&req.profile),
        resumed,
        framed(req, text, rpc),
    )
}

fn persist(
    folder: &Path,
    watch: &crate::turn::Watch,
    provider: String,
    resumed: bool,
    parts: Vec<Part>,
) -> Result<()> {
    let capture = Capture {
        turn: watch.turn.clone(),
        provider,
        resumed,
        parts,
    };
    let mut temp = tempfile::NamedTempFile::new_in(folder)?;
    temp.write_all(&serde_json::to_vec(&capture)?)?;
    temp.persist(folder.join(FILE)).map_err(|e| e.error)?;
    Ok(())
}

pub(crate) fn provider(profile: &crate::Profile) -> String {
    profile.fixed_model().map_or_else(
        || profile.name.clone(),
        |m| format!("{} · {m}", profile.name),
    )
}

pub(crate) fn record(req: &Request, text: &str, rpc: bool, resumed: bool) {
    // Diagnostics may never fail a turn.
    let _saved = save(req, text, rpc, resumed);
}

fn framed(req: &Request, text: &str, rpc: bool) -> Vec<Part> {
    let Some(watch) = &req.watch else {
        return vec![part("Request", text)];
    };
    let short = rpc && text != req.text && text.starts_with(watch.provider_prompt().as_ref());
    let core = if short {
        watch.provider_prompt()
    } else {
        req.text.as_str().into()
    };
    let mut parts = Vec::new();
    let mut rest = text;
    if !rpc
        && req.roots.len() > 1
        && let Some((prefix, suffix)) = text.split_once("\n\n")
    {
        parts.push(part("Project folders", &format!("{prefix}\n\n")));
        rest = suffix;
    }
    let Some(mut tail) = rest.strip_prefix(core.as_ref()) else {
        return vec![part("Request", text)];
    };
    parts.extend(watch.layout.split(&core, short));
    if let Some(files) = &req.files {
        let manifest = files.include("");
        if let Some(after) = tail.strip_prefix(&manifest) {
            parts.push(part("Attachments", &manifest));
            tail = after;
        }
    }
    if !tail.is_empty() {
        parts.push(part("Command", tail));
    }
    if !rpc
        && req.profile.command == "claude"
        && let Some(cmd) = &req.command
        && tail.is_empty()
    {
        parts.push(part("Command", cmd));
    }
    parts
}

#[derive(Debug)]
pub struct Reading {
    pub provider: String,
    pub parts: Vec<Part>,
    pub reported: Option<u32>,
    pub resumed: bool,
}

fn read(path: &Path) -> Result<Capture> {
    let mut data = Vec::new();
    fs::File::options()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits().cast_signed())
        .open(path)?
        .take(LIMIT)
        .read_to_end(&mut data)?;
    Ok(serde_json::from_slice(&data)?)
}
use std::os::unix::fs::OpenOptionsExt;

impl Store {
    /// Only the latest visible turn can supply a receipt.
    /// # Errors
    /// Reports a workspace or password filter failure.
    pub fn last_input(&self, id: i64) -> Result<Option<Reading>> {
        let db = self.db()?;
        if !Switch::Capture.on(&db)? {
            return Ok(None);
        }
        let path = self.work_home().join(id.to_string()).join(FILE);
        let Ok(mut saved) = read(&path) else {
            return Ok(None);
        };
        let latest:Option<(String,Option<u32>)>=db.query_row(
            "SELECT t.turn,c.tokens FROM reply_turns t JOIN current_messages m ON m.id=t.prompt
             LEFT JOIN reply_context c ON c.message=t.reply WHERE t.thread=? ORDER BY t.prompt DESC LIMIT 1",
            [id],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        let Some((_, reported)) = latest.filter(|(turn, _)| *turn == saved.turn) else {
            return Ok(None);
        };
        let gate = self.gate()?;
        let body: String = saved.parts.iter().map(|p| p.body.as_str()).collect();
        let (clean, names) = gate.outgoing(&body, "")?;
        if !names.is_empty() {
            saved.parts = vec![part("Protected request", &clean)];
        }
        Ok(Some(Reading {
            provider: saved.provider,
            parts: saved.parts,
            reported,
            resumed: saved.resumed,
        }))
    }

    /// # Errors
    /// Reports filesystem failures other than an already cleared snapshot.
    pub fn clear_input(&self, id: i64) -> Result<()> {
        let path = self.work_home().join(id.to_string()).join(FILE);
        match fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
}

impl Store {
    /// Current local sources are distinct from a captured prompt. A provider
    /// may read these itself, replace them or ignore them entirely.
    /// # Errors
    /// Reports unavailable profiles and workspace failures.
    pub fn input_sources(&self, id: i64) -> Result<Reading> {
        use crate::tools::{Kind, Withheld};
        let db = self.db()?;
        let thread = self.thread_by_id(id)?;
        let profile = self.turn_profile(&db, id, &thread.provider)?;
        let roots = Self::context_roots(&db, thread.project, id)?;
        let gate = self.gate()?;
        let mut parts = references(&profile, &roots);
        let off = Withheld::of(&db, &profile.command)?.for_thread();
        if let Some(root) = roots.first() {
            let mut local = profile.local_abilities(Path::new(root));
            local.identify(&profile.command);
            let skills = local
                .skills
                .iter()
                .filter(|s| off.permits(Kind::Skill, &s.name))
                .map(|s| {
                    let label = local.sources.get(&s.name).map_or("Local", String::as_str);
                    format!("{} · {label} · {}", s.name, s.detail)
                })
                .collect::<Vec<_>>();
            let servers = local
                .servers
                .iter()
                .filter(|s| s.on && off.permits(Kind::Server, &s.name))
                .map(|s| format!("{} · {} · {}", s.name, s.source, s.runs))
                .collect::<Vec<_>>();
            for (name, list) in [("Skills", skills), ("MCP servers", servers)] {
                if !list.is_empty() {
                    parts.push(part(name, &list.join("\n\n")));
                }
            }
        }
        if crate::mcp::reaches(&profile.command)
            && off.permits(Kind::Server, crate::mcp::NAME)
            && self.attachment(&db, id)?.is_some()
        {
            let tools = crate::mcp::Server::new(self, Some(id)).tools();
            parts.push(part(
                "CozyCode tools",
                &serde_json::to_string_pretty(&tools)?,
            ));
        }
        if let Ok(inventory) = self.capabilities(id) {
            add_inventory(&mut parts, &inventory);
        }
        for p in &mut parts {
            p.body = gate.outgoing(&p.body, "")?.0;
        }
        Ok(Reading {
            provider: provider(&profile),
            parts,
            reported: None,
            resumed: false,
        })
    }
}

fn add_inventory(parts: &mut Vec<Part>, inventory: &serde_json::Value) {
    for (key, label) in [
        ("actions", "Actions"),
        ("local_skills", "Skills"),
        ("configured_mcp", "MCP servers"),
    ] {
        if parts.iter().any(|p| p.name == label) {
            continue;
        }
        let Some(names) = inventory
            .get(key)
            .and_then(serde_json::Value::as_array)
            .filter(|a| !a.is_empty())
        else {
            continue;
        };
        let list = names
            .iter()
            .filter_map(serde_json::Value::as_str)
            .collect::<Vec<_>>();
        if key == "actions"
            && let Some(shell) = crate::actionshell::ActionShell::installed()
            && let Ok(details) = shell.descriptions(std::time::Duration::from_secs(1))
        {
            let lines = details
                .lines()
                .filter(|l| {
                    l.split_whitespace()
                        .next()
                        .is_some_and(|name| list.contains(&name))
                })
                .collect::<Vec<_>>();
            parts.push(part(label, &lines.join("\n")));
        } else {
            parts.push(part(label, &list.join("\n")));
        }
    }
}

fn references(profile: &crate::Profile, roots: &[String]) -> Vec<Part> {
    let mut paths = Vec::new();
    if let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) {
        let (dir, file) = match profile.command.as_str() {
            "claude" => (".claude", "CLAUDE.md"),
            "opencode" => (".config/opencode", "AGENTS.md"),
            "bs" | "imp" | "actionshell" => (".config/actionshell", "AGENTS.md"),
            "codex" => (".codex", "AGENTS.md"),
            _ => (".agents", "AGENTS.md"),
        };
        let folder = profile.home.clone().unwrap_or_else(|| home.join(dir));
        if dir == ".config/actionshell" {
            paths.push(folder.join("SOUL.md"));
        }
        paths.push(folder.join(file));
    }
    for root in roots.iter().take(12) {
        for name in ["AGENTS.md", "CLAUDE.md"] {
            let path = Path::new(root).join(name);
            if !path.is_symlink() {
                paths.push(path);
            }
        }
    }
    let mut parts = Vec::new();
    for path in paths {
        if !path.is_file() {
            continue;
        }
        let Ok(file) = fs::File::open(&path) else {
            continue;
        };
        let mut body = String::new();
        if file.take(262_145).read_to_string(&mut body).is_ok() && body.len() <= 262_144 {
            parts.push(part(&path.display().to_string(), &body));
        }
    }
    parts
}

/// An opt-in first model request from ActionShell. Only known input roles
/// are accepted. The password gate also covers the shell's own history.
pub(crate) fn shell_input(
    req: &Request,
    event: &serde_json::Value,
    call: &serde_json::Value,
) -> Result<()> {
    let Some(watch) = &req.watch else {
        return Ok(());
    };
    let Some(folder) = &watch.scratch else {
        return Ok(());
    };
    let Some(items) = event.get("items").and_then(serde_json::Value::as_array) else {
        return Ok(());
    };
    if items.len() > 2049 || !Switch::Capture.on(&watch.db)? {
        return Ok(());
    }
    let mut parts = Vec::new();
    let prompt = call
        .get("text")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let last = items
        .iter()
        .rposition(|v| v.get("name").and_then(serde_json::Value::as_str) == Some("user"));
    for (i, item) in items.iter().enumerate() {
        let Some(body) = item.get("body").and_then(serde_json::Value::as_str) else {
            return Ok(());
        };
        let name = match item.get("name").and_then(serde_json::Value::as_str) {
            Some("system") => "System prompt",
            Some("user") if Some(i) == last => "Current message",
            Some("user") => "Earlier user message",
            Some("assistant") => "Earlier reply",
            Some("tool") => "Tool output",
            Some("Tool calls") => "Tool calls",
            Some("Tool definitions") => "Tool definitions",
            _ => return Ok(()),
        };
        if Some(i) == last
            && !prompt.is_empty()
            && let Some(tail) = body.strip_prefix(prompt)
        {
            parts.extend(framed(req, prompt, true));
            if !tail.is_empty() {
                parts.push(part("Shell context", tail));
            }
        } else if !body.is_empty() {
            parts.push(part(name, body));
        }
    }
    let body: String = parts.iter().map(|p| p.body.as_str()).collect();
    if body.is_empty() || body.len() > 900_000 || last.is_none() {
        return Ok(());
    }
    req.gate.attached("Shell input", &body)?;
    persist(
        folder,
        watch,
        format!("{} · Model input", provider(&req.profile)),
        false,
        parts,
    )
}
