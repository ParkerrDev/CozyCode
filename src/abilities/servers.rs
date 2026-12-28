//! The MCP servers in an agent's own settings. Only names, a program's name
//! and a web address's host leave this file: arguments, headers and
//! variables can hold keys.
mod all;
use super::origins::Origins;
use super::{MAX, Server, disk};
use crate::Profile;
pub use all::{ServerGroup, ServerLibrary};
use serde_json::Value;
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

const MOST: u64 = 8_388_608;

/// A program's file name, or an address up to its path.
fn shown(command: &str) -> String {
    let command = command.trim();
    if let Some((scheme, rest)) = command.split_once("://") {
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        let host = host.rsplit('@').next().unwrap_or_default();
        return format!("{scheme}://{host}");
    }
    let program = command.split_whitespace().next().unwrap_or_default();
    Path::new(program)
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or_default()
        .to_owned()
}

/// `CozyCode`'s own way to start a server only once it is used.
const LAZY: &str = "mcp-lazy";

/// The program a lazy start is for: the word after `--`.
fn behind(entry: &serde_json::Map<String, Value>) -> Option<&str> {
    let mut words = ["command", "args"]
        .into_iter()
        .filter_map(|key| entry.get(key)?.as_array())
        .flatten()
        .filter_map(Value::as_str)
        .skip_while(|word| *word != "--");
    words.nth(1)
}

// Only accept app launchers, never a display name or a URL containing one.
// A lazy registration is classified by the executable behind its wrapper.
fn bundled_launcher(command: &str) -> bool {
    if command.contains("://") {
        return false;
    }
    let path = Path::new(command);
    let Some(program) = path.file_name().and_then(OsStr::to_str) else {
        return false;
    };
    if !matches!(
        program,
        "cozycode"
            | "boocode"
            | "omarchycode"
            | "agent-browser"
            | "steward"
            | "omarchycode-browser"
            | "omarchycode-chat"
    ) {
        return false;
    }
    let Some(home) = disk::home() else {
        return false;
    };
    let candidate = if path.is_absolute() {
        path.to_owned()
    } else if path.components().count() == 1 {
        home.join(".local/bin").join(path)
    } else {
        return false;
    };
    let real = candidate.canonicalize().unwrap_or(candidate);
    real.starts_with(home.join(".local/share/omarchycode/integrations/bin"))
        || real == home.join(".local/bin/omarchycode")
        || real.ends_with("Contents/MacOS/omarchycode")
        || real
            .parent()
            .is_some_and(|p| p.ends_with("Contents/share/omarchycode/integrations/bin"))
}

fn server(name: &str, value: &Value, project: bool) -> Option<Server> {
    let entry = value.as_object()?;
    let first = |key: &str| {
        let value = entry.get(key)?;
        value
            .as_str()
            .or_else(|| value.as_array()?.first()?.as_str())
    };
    let runs = ["url", "serverUrl", "httpUrl", "command"]
        .into_iter()
        .find_map(first)
        .map(shown)?;
    let real = (runs == LAZY).then(|| behind(entry)).flatten();
    let flag = |key: &str| entry.get(key).and_then(Value::as_bool);
    Some(Server {
        name: name.to_owned(),
        bundled: real
            .or_else(|| first("command"))
            .is_some_and(bundled_launcher),
        runs: real.map_or(runs, shown),
        on: flag("enabled") != Some(false) && flag("disabled") != Some(true),
        project,
        source: String::new(),
        other_sources: Vec::new(),
        registration: None,
    })
}

pub(super) fn listed(map: Option<&Value>, project: bool) -> Vec<Server> {
    map.and_then(Value::as_object)
        .into_iter()
        .flatten()
        .take(MAX)
        .filter_map(|(name, value)| server(name, value, project))
        .collect()
}

#[cfg(test)]
pub(super) fn tables(text: &str) -> Vec<Server> {
    text.parse::<toml_edit::DocumentMut>()
        .map_or_default(|doc| parsed_tables(&doc))
}

fn parsed_tables(doc: &toml_edit::DocumentMut) -> Vec<Server> {
    let Some(entries) = doc
        .get("mcp_servers")
        .and_then(toml_edit::Item::as_table_like)
    else {
        return Vec::new();
    };
    let mut found: Vec<_> = entries
        .iter()
        .take(MAX)
        .filter_map(|(name, item)| {
            let table = item.as_table_like()?;
            let get = |key: &str| table.get(key)?.as_str();
            let args = table
                .get("args")
                .and_then(toml_edit::Item::as_array)
                .into_iter()
                .flatten()
                .filter_map(toml_edit::Value::as_str)
                .collect::<Vec<_>>();
            server(
                name,
                &serde_json::json!({
                    "command":get("command"),"url":get("url"),"args":args,
                    "enabled":table.get("enabled").and_then(toml_edit::Item::as_bool)
                }),
                false,
            )
        })
        .collect();
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Registration {
    path: PathBuf,
    real: PathBuf,
    keys: Vec<String>,
    version: blake3::Hash,
    name: String,
    sync: Option<String>,
    bundled: bool,
}

struct Catalog<'a> {
    agent: &'a str,
    origins: Origins,
    default: PathBuf,
    all: Vec<Server>,
}

impl Catalog<'_> {
    fn file(&mut self, path: &Path, keys: &[&str], project: bool) {
        let _ = self.inspect(path, keys, project);
    }

    fn inspect(&mut self, path: &Path, keys: &[&str], project: bool) -> Option<()> {
        let real = path.canonicalize().ok()?;
        let meta = real.metadata().ok()?;
        if !meta.is_file() || meta.len() > MOST {
            return None;
        }
        let text = std::fs::read_to_string(&real).ok()?;
        let version = blake3::hash(text.as_bytes());
        let entries = if keys.is_empty() {
            parsed_tables(&text.parse().ok()?)
        } else {
            let root = serde_json::from_str::<Value>(&text).ok()?;
            listed(keys.iter().try_fold(&root, |v, k| v.get(*k)), project)
        };
        let default = !project && self.default == real;
        for mut s in entries {
            let synced = default && self.origins.synced(self.agent, &s.name);
            s.source = if s.bundled {
                "CozyCode".into()
            } else if project {
                "Project".into()
            } else if synced {
                let mut sources = self
                    .origins
                    .server_sources(&s.name)
                    .filter_map(all::client_label);
                match (sources.next(), sources.next()) {
                    (Some(agent), None) => agent.into(),
                    (Some(_), Some(_)) => "User".into(),
                    _ => "Agent Sync".into(),
                }
            } else {
                all::client_label(self.agent).unwrap_or("User").into()
            };
            s.registration = Some(Registration {
                path: path.to_owned(),
                real: real.clone(),
                version,
                keys: keys.iter().map(|s| (*s).to_owned()).collect(),
                name: s.name.clone(),
                bundled: s.bundled,
                sync: synced.then(|| self.agent.to_owned()),
            });
            self.all.push(s);
        }
        Some(())
    }
}

impl Server {
    #[must_use]
    pub fn bundled(&self) -> bool {
        self.bundled
    }

    #[must_use]
    pub fn synced(&self) -> bool {
        self.registration.as_ref().is_some_and(|r| r.sync.is_some())
    }

    #[must_use]
    pub fn config(&self) -> Option<&Path> {
        self.registration.as_ref().map(|r| r.real.as_path())
    }
}

pub(super) fn read(profile: &Profile, folder: &Path) -> Vec<Server> {
    let Some(home) = disk::home() else {
        return Vec::new();
    };
    let (agent, relative) = match profile.command.as_str() {
        "claude" => ("claude", ".claude.json"),
        "codex" => ("codex", ".codex/config.toml"),
        "grok" => ("grok", ".grok/config.toml"),
        "opencode" => ("opencode", ".config/opencode/opencode.json"),
        "agy" => ("antigravity", ".gemini/config/mcp_config.json"),
        _ => return Vec::new(),
    };
    let default = home.join(relative);
    let moved = profile
        .account_variables()
        .unwrap_or_default()
        .into_iter()
        .find(|(key, _)| matches!(*key, "CODEX_HOME" | "CLAUDE_CONFIG_DIR"))
        .map(|(_, dir)| PathBuf::from(dir));
    let mut list = Catalog {
        agent,
        default: default.canonicalize().unwrap_or_default(),
        origins: Origins::load(),
        all: vec![],
    };
    match agent {
        "claude" => {
            let file = moved.map_or(default, |dir| dir.join(".claude.json"));
            for at in disk::upward(folder) {
                list.file(&at.join(".mcp.json"), &["mcpServers"], true);
                list.file(
                    &file,
                    &["projects", &at.to_string_lossy(), "mcpServers"],
                    true,
                );
            }
            list.file(&file, &["mcpServers"], false);
        }
        "codex" => list.file(
            &moved.map_or(default, |dir| dir.join("config.toml")),
            &[],
            false,
        ),
        "grok" => list.file(&default, &[], false),
        "opencode" => {
            list.file(&default, &["mcp"], false);
            list.file(&default, &["mcp", "servers"], false);
        }
        _ => list.file(&default, &["mcpServers"], false),
    }
    grouped(list.all)
}

fn grouped(all: Vec<Server>) -> Vec<Server> {
    let mut indices = std::collections::BTreeMap::<String, usize>::new();
    let mut visible = Vec::<Server>::new();
    for server in all {
        if let Some(first) = indices.get(&server.name).and_then(|i| visible.get_mut(*i)) {
            first.other_sources.push(server.source);
        } else {
            indices.insert(server.name.clone(), visible.len());
            visible.push(server);
        }
    }
    visible
}

impl Server {
    /// Delete just the registration that the local settings page displayed.
    /// # Errors
    /// Rejects stale or unowned settings and unsupported formats.
    pub fn remove(&self) -> crate::Result<()> {
        let reg = self
            .registration
            .as_ref()
            .ok_or_else(|| crate::rpc::invalid("Missing configuration."))?;
        if let Some(agent) = &reg.sync {
            return super::origins::excluding(
                "mcp",
                format!("{agent}/{}", reg.name).as_bytes(),
                || reg.remove(),
            );
        }
        reg.remove()
    }
}

struct Change<'a> {
    registration: &'a Registration,
    file: std::fs::File,
    next: String,
}

impl Change<'_> {
    fn save(&self) -> crate::Result<()> {
        self.registration
            .persist(&self.next, &self.file.metadata()?)
    }
}

impl Registration {
    fn without(&self, text: &str) -> crate::Result<String> {
        crate::check(!self.bundled, "Disable bundled servers in Settings.")?;
        let changed = || crate::rpc::invalid("Server configuration changed. Reload and try again.");
        if self.keys.is_empty() {
            let mut doc = text
                .parse::<toml_edit::DocumentMut>()
                .map_err(|_| changed())?;
            doc.get_mut("mcp_servers")
                .and_then(toml_edit::Item::as_table_like_mut)
                .and_then(|map| map.remove(&self.name))
                .ok_or_else(changed)?;
            return Ok(doc.to_string());
        }
        let mut root: Value = serde_json::from_str(text).map_err(|_| changed())?;
        self.keys
            .iter()
            .try_fold(&mut root, |v, k| v.get_mut(k))
            .and_then(Value::as_object_mut)
            .and_then(|m| m.remove(&self.name))
            .ok_or_else(changed)?;
        Ok(serde_json::to_string_pretty(&root)? + "\n")
    }

    fn remove(&self) -> crate::Result<()> {
        self.prepare()?.save()
    }

    fn prepare(&self) -> crate::Result<Change<'_>> {
        use crate::{check, rpc::invalid};
        use std::{
            fs,
            io::Read,
            os::unix::fs::{MetadataExt, OpenOptionsExt},
        };
        let stale = "Server settings changed. Reload and try again.";
        let verify = || {
            check(
                self.path.canonicalize()? == self.real && self.real.canonicalize()? == self.real,
                stale,
            )
        };
        verify()?;
        let file = fs::File::options()
            .read(true)
            .custom_flags(
                (rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK)
                    .bits()
                    .cast_signed(),
            )
            .open(&self.real)?;
        file.try_lock()
            .map_err(|_| invalid("Server settings in use."))?;
        let meta = file.metadata()?;
        check(
            !self.real.starts_with("/usr/share/omarchy")
                && meta.is_file()
                && meta.nlink() == 1
                && !meta.permissions().readonly()
                && meta.uid() == rustix::process::geteuid().as_raw(),
            "Read-only configuration.",
        )?;
        let mut text = String::new();
        (&file)
            .take(MOST.saturating_add(1))
            .read_to_string(&mut text)?;
        check(blake3::hash(text.as_bytes()) == self.version, stale)?;
        let next = self.without(&text)?;
        Ok(Change {
            registration: self,
            file,
            next,
        })
    }

    fn persist(&self, next: &str, meta: &std::fs::Metadata) -> crate::Result<()> {
        use crate::{check, rpc::invalid};
        use std::{fs, io::Write, os::unix::fs::MetadataExt};
        let dir = self
            .real
            .parent()
            .ok_or_else(|| invalid("Missing configuration directory."))?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        temp.write_all(next.as_bytes())?;
        temp.as_file().set_permissions(meta.permissions())?;
        temp.as_file().sync_all()?;
        let stale = "Server settings changed. Reload and try again.";
        crate::check(
            self.path.canonicalize()? == self.real && self.real.canonicalize()? == self.real,
            stale,
        )?;
        let latest = fs::symlink_metadata(&self.real)?;
        check(
            latest.ino() == meta.ino()
                && latest.dev() == meta.dev()
                && latest.len() <= MOST
                && blake3::hash(&fs::read(&self.real)?) == self.version,
            stale,
        )?;
        temp.persist(&self.real).map_err(|e| e.error)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{Context, Result};
    use std::fs;

    fn scan(path: &Path, keys: &[&str]) -> Result<Server> {
        let mut catalog = Catalog {
            agent: "codex",
            default: PathBuf::new(),
            origins: Origins::default(),
            all: vec![],
        };
        catalog.file(path, keys, !keys.is_empty());
        catalog
            .all
            .into_iter()
            .find(|s| s.name == "demo")
            .context("server")
    }

    #[test]
    fn remove_one_server_and_preserve_comments_and_nested_neighbors() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("config.toml");
        let original = "# keep\nmodel='example'\n[mcp_servers.demo]\ncommand='demo'\n[mcp_servers.demo.env]\nSECRET='private'\n[mcp_servers.other]\ncommand='still'\n";
        fs::write(&path, original)?;
        let server = scan(&path, &[])?;
        assert!(!format!("{server:?}").contains("private"));
        fs::write(&path, format!("{original}# changed"))?;
        assert!(server.remove().is_err());
        scan(&path, &[])?.remove()?;
        let text = fs::read_to_string(&path)?;
        assert!(text.contains("# keep") && text.contains("still") && text.contains("# changed"));
        assert!(!text.contains("demo") && !text.contains("private"));
        Ok(())
    }

    #[test]
    fn remove_only_the_project_entry_and_keep_config_link() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join(".claude.json");
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&path, &link)?;
        fs::write(
            &path,
            r#"{"projects":{"dir":{"mcpServers":{"demo":{"command":"a"}}}},"mcpServers":{"demo":{"command":"b"}}}"#,
        )?;
        let server = scan(&link, &["projects", "dir", "mcpServers"])?;
        let list = grouped(vec![server.clone(), scan(&link, &["mcpServers"])?]);
        assert_eq!(list.len(), 1);
        assert_eq!(list.first().context("group")?.other_sources.len(), 1);
        assert_eq!(server.source, "Project");
        server.remove()?;
        assert!(link.is_symlink());
        let json: Value = serde_json::from_str(&fs::read_to_string(path)?)?;
        assert!(json.pointer("/projects/dir/mcpServers/demo").is_none());
        assert!(json.pointer("/mcpServers/demo").is_some());
        Ok(())
    }
}
