//! The Settings inventory includes local clients that are not chat providers.
use super::{Catalog, Change, Origins, Profile, Registration, disk};
use crate::{Result, abilities::origins::Exclusions, check, rpc::invalid};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

// Same client identifiers and config locations as integrations/sync.
const CLIENTS: &[(&str, &str, &str, &[&str])] = &[
    ("codex", "Codex", ".codex/config.toml", &[]),
    ("claude", "Claude", ".claude.json", &["mcpServers"]),
    ("grok", "Grok", ".grok/config.toml", &[]),
    (
        "opencode",
        "OpenCode",
        ".config/opencode/opencode.json",
        &["mcp"],
    ),
    (
        "opencode",
        "OpenCode",
        ".config/opencode/opencode.json",
        &["mcp", "servers"],
    ),
    ("cursor", "Cursor", ".cursor/mcp.json", &["mcpServers"]),
    (
        "antigravity",
        "Antigravity",
        ".gemini/config/mcp_config.json",
        &["mcpServers"],
    ),
    (
        "copilot",
        "Copilot",
        ".copilot/mcp-config.json",
        &["mcpServers"],
    ),
    (
        "devin",
        "Devin",
        ".config/devin/mcp_config.json",
        &["mcpServers"],
    ),
    ("gemini", "Gemini", ".gemini/settings.json", &["mcpServers"]),
    (
        "muse",
        "Muse",
        ".config/muse/settings.json",
        &["mcpServers"],
    ),
    ("pi", "Pi", ".pi/agent/mcp.json", &["mcpServers"]),
    ("qwen", "Qwen", ".qwen/settings.json", &["mcpServers"]),
    (
        "zed",
        "Zed",
        ".config/zed/settings.json",
        &["context_servers"],
    ),
    (
        "claude-desktop",
        "Claude Desktop",
        ".config/Claude/claude_desktop_config.json",
        &["mcpServers"],
    ),
];

pub(super) fn client_label(agent: &str) -> Option<&'static str> {
    CLIENTS
        .iter()
        .find(|(id, ..)| *id == agent)
        .map(|(_, label, ..)| *label)
}

pub struct ServerLibrary {
    pub groups: BTreeMap<String, ServerGroup>,
    pub skipped: BTreeSet<String>,
}

#[derive(Default, Clone)]
pub struct ServerGroup {
    pub agents: BTreeSet<String>,
    pub programs: BTreeSet<String>,
    pub synced: bool,
    pub origins: BTreeSet<String>,
    bundled: bool,
    registrations: Vec<Registration>,
}

impl Default for ServerLibrary {
    fn default() -> Self {
        let builtin = ServerGroup {
            bundled: true,
            origins: BTreeSet::from(["CozyCode".into()]),
            programs: BTreeSet::from(["Thread tools".into()]),
            ..ServerGroup::default()
        };
        Self {
            groups: BTreeMap::from([(crate::mcp::NAME.into(), builtin)]),
            skipped: BTreeSet::new(),
        }
    }
}

impl ServerLibrary {
    /// Read user configurations only. Project overrides stay in the provider tab.
    #[must_use]
    pub fn scan(profiles: &[Profile]) -> Self {
        disk::home().map_or_default(|home| Self::at(&home, profiles))
    }

    fn at(home: &Path, profiles: &[Profile]) -> Self {
        let mut library = Self::default();
        let mut catalog = Catalog {
            agent: "",
            default: PathBuf::new(),
            origins: Origins::at(home),
            all: Vec::new(),
        };
        for &(agent, label, relative, keys) in CLIENTS {
            let path = home.join(relative);
            catalog.agent = agent;
            catalog.default = path.canonicalize().unwrap_or_default();
            library.add(&mut catalog, label, &path, keys);
            for profile in profiles.iter().take(64) {
                let Some(dir) = &profile.home else { continue };
                let path = match (agent, profile.command.as_str()) {
                    ("codex", "codex") | ("grok", "grok") => dir.join("config.toml"),
                    ("claude", "claude") => dir.join(".claude.json"),
                    ("antigravity", "agy") => dir.join(relative),
                    _ => continue,
                };
                library.add(&mut catalog, &profile.name, &path, keys);
            }
        }
        library
    }

    fn add(&mut self, catalog: &mut Catalog<'_>, label: &str, path: &Path, keys: &[&str]) {
        if matches!(path.try_exists(), Ok(false)) {
            return;
        }
        if catalog.inspect(path, keys, false).is_none() {
            self.skipped.insert(label.to_owned());
            return;
        }
        for server in catalog.all.drain(..) {
            if crate::tools::CREDENTIAL_TOOLS.contains(&server.name.as_str()) {
                continue;
            }
            let Some(reg) = server.registration else {
                continue;
            };
            let group = self.groups.entry(server.name).or_default();
            group.agents.insert(label.to_owned());
            group.programs.insert(server.runs);
            group.bundled |= reg.bundled;
            if server.source != "Agent Sync" {
                group.origins.insert(server.source);
            }
            group.synced |= reg.sync.is_some();
            if !group.registrations.contains(&reg) {
                group.registrations.push(reg);
            }
        }
    }
}

impl ServerGroup {
    #[must_use]
    pub fn bundled(&self) -> bool {
        self.bundled
    }

    #[must_use]
    pub fn origin(&self) -> &str {
        if self.bundled {
            "CozyCode"
        } else if self.origins.len() > 1 {
            "User"
        } else {
            self.origins.first().map_or("Agent Sync", String::as_str)
        }
    }

    /// # Errors
    /// Rejects stale or protected files before writing any configuration.
    pub fn remove(&self) -> Result<()> {
        self.apply(&Exclusions::local("mcp")?)
    }

    fn apply(&self, sync: &Exclusions) -> Result<()> {
        check(!self.bundled, "Disable bundled servers in Settings.")?;
        check(!self.registrations.is_empty(), "No registrations found.")?;
        let mut files = BTreeMap::<&Path, Vec<&Registration>>::new();
        for reg in &self.registrations {
            files.entry(&reg.real).or_default().push(reg);
        }
        let edits = files
            .values()
            .map(|regs| prepare(regs))
            .collect::<Result<Vec<_>>>()?;
        for (n, (edit, markers)) in edits.into_iter().enumerate() {
            sync.record(markers.iter().map(String::as_bytes), || edit.save())
                .map_err(|e| invalid(&format!("Updated {n} configuration files. {e}")))?;
        }
        Ok(())
    }
}

// OpenCode can have two tables in one file. Account configs can be aliases.
// Lock, validate and replace each physical file only once.
fn prepare<'a>(regs: &[&'a Registration]) -> Result<(Change<'a>, Vec<String>)> {
    let first = *regs.first().ok_or_else(|| invalid("Missing server."))?;
    let mut edit = first.prepare()?;
    let mut seen = BTreeSet::from([&first.keys]);
    let mut markers = vec![format!("*/{}", first.name)];
    for reg in regs {
        check(
            reg.version == first.version && reg.path.canonicalize()? == first.real,
            "Server settings changed. Reload and try again.",
        )?;
        if seen.insert(&reg.keys) {
            edit.next = reg.without(&edit.next)?;
        }
        if let Some(agent) = &reg.sync {
            markers.push(format!("{agent}/{}", reg.name));
        }
    }
    Ok((edit, markers))
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;
    use std::fs;

    fn write(home: &Path, relative: &str, body: &str) -> anyhow::Result<PathBuf> {
        let path = home.join(relative);
        fs::create_dir_all(path.parent().context("parent")?)?;
        fs::write(&path, body)?;
        Ok(path)
    }

    #[test]
    fn removes_matching_registrations_once_per_file_and_excludes_synced_clients()
    -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let home = dir.path();
        let codex = write(
            home,
            ".codex/config.toml",
            "# mine\nmodel='unchanged'\n[mcp_servers.demo]\ncommand='test'\n[mcp_servers.other]\ncommand='ok'\n",
        )?;
        let claude = write(
            home,
            ".claude.json",
            r#"{"mcpServers":{"demo":{"command":"test"}},"projects":{"p":{"mcpServers":{"demo":{"command":"project"}}}}}"#,
        )?;
        let opencode = write(
            home,
            ".config/opencode/opencode.json",
            r#"{"mcp":{"demo":{"command":["test"]},"servers":{"demo":{"command":["test"]},"other":{"command":["ok"]}}}}"#,
        )?;
        let zed = write(
            home,
            ".config/zed/settings.json",
            r#"{"context_servers":{"demo":{"url":"https://host/secret"}}}"#,
        )?;
        write(
            home,
            ".local/share/agent-sync/state.json",
            r#"{"mcp":{"zed":["demo"],"codex":["demo"],"opencode":["demo"]}}"#,
        )?;
        let library = ServerLibrary::at(home, &[]);
        let group = library.groups.get("demo").context("demo")?;
        assert!(group.synced);
        assert_eq!(group.agents.len(), 4);
        assert_eq!(group.registrations.len(), 5);
        assert!(!group.programs.iter().any(|p| p.contains("secret")));
        group.apply(&Exclusions::at(home, "mcp")?)?;
        let text = fs::read_to_string(codex)?;
        assert!(text.contains("# mine") && text.contains("other") && !text.contains("demo"));
        let text = fs::read_to_string(claude)?;
        assert!(text.contains("project") && !text.contains("test"));
        let text = fs::read_to_string(opencode)?;
        assert!(text.contains("other") && !text.contains("demo"));
        assert!(!fs::read_to_string(zed)?.contains("demo"));
        assert_eq!(
            home.join(".local/share/agent-sync/excluded/mcp")
                .read_dir()?
                .count(),
            4
        );
        Ok(())
    }

    #[test]
    fn stale_client_stops_batch_before_any_change() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let home = dir.path();
        let json = r#"{"mcpServers":{"demo":{"command":"run"}}}"#;
        let first = write(home, ".claude.json", json)?;
        let last = write(home, ".qwen/settings.json", json)?;
        write(home, ".cursor/mcp.json", "invalid")?;
        let library = ServerLibrary::at(home, &[]);
        assert!(library.skipped.contains("Cursor"));
        fs::write(last, "{}")?;
        let group = library.groups.get("demo").context("demo")?;
        assert!(group.apply(&Exclusions::at(home, "mcp")?).is_err());
        assert_eq!(fs::read_to_string(first)?, json);
        Ok(())
    }
}
