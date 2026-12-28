//! A user-level search path tells us where a harness looks, not who wrote a skill.
use super::disk;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(crate) struct Origins {
    skills: BTreeMap<PathBuf, String>,
    state: Value,
}

fn metadata(path: &Path) -> Option<Value> {
    let info = path.metadata().ok()?;
    if !info.is_file() || info.len() > 2_097_152 {
        return None;
    }
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

impl Origins {
    pub(crate) fn load() -> Self {
        disk::home().map_or_default(|home| Self::at(&home))
    }

    pub(super) fn at(home: &Path) -> Self {
        let base = home.join(".local/share/agent-sync");
        let state = metadata(&base.join("state.json")).unwrap_or_default();
        let mut skills = BTreeMap::new();
        let config = metadata(&home.join(".config/agent-sync/config.json"));
        let machine = config.as_ref().and_then(|c| c.get("machine")?.as_str());
        let hub = base.join("hub");
        let manifest = metadata(&hub.join("skills.json"));
        if let Some(entries) = manifest.as_ref().and_then(Value::as_object) {
            for (name, entry) in entries.iter().take(1024) {
                let Some(owner) = entry.get("owner").and_then(Value::as_str) else {
                    continue;
                };
                let path = if Some(owner) == machine {
                    let Some(path) = entry.get("path").and_then(Value::as_str) else {
                        continue;
                    };
                    path.strip_prefix("~/")
                        .map_or_else(|| PathBuf::from(path), |p| home.join(p))
                } else {
                    hub.join("content/skills").join(name)
                };
                skills.insert(path, format!("Agent Sync · {owner}"));
            }
        }
        Self { skills, state }
    }

    pub(super) fn server_sources(&self, name: &str) -> impl Iterator<Item = &str> {
        self.state
            .pointer("/library/sources")
            .and_then(|all| all.get(name)?.as_array())
            .into_iter()
            .flatten()
            .take(32)
            .filter_map(Value::as_str)
    }

    pub(crate) fn synced(&self, agent: &str, name: &str) -> bool {
        self.state
            .get("mcp")
            .and_then(|a| a.get(agent))
            .and_then(Value::as_array)
            .is_some_and(|names| names.iter().any(|n| n.as_str() == Some(name)))
            || self
                .state
                .pointer("/library/servers")
                .and_then(|servers| servers.get(agent)?.get(name))
                .is_some()
    }

    pub(crate) fn label(&self, path: &Path, fallback: &str) -> String {
        let full = path.to_string_lossy();
        let dir = path.parent().unwrap_or(path);
        if bundled_skill(path) {
            return "CozyCode".into();
        }
        if fallback == "Project" {
            return fallback.into();
        }
        let origin = location(path);
        if let Some((_, suffix)) = full.split_once("/plugins/cache/") {
            let plugin = suffix.split('/').nth(1).unwrap_or("Plugin");
            return format!("{origin} · {plugin}");
        }
        if !matches!(origin, "Shared" | "Local") {
            return origin.into();
        }
        if full.starts_with("/usr/share/omarchy/") {
            return "Omarchy".into();
        }
        if let Some((_, suffix)) = full.split_once("/uv/tools/") {
            return format!("uv · {}", suffix.split('/').next().unwrap_or_default());
        }
        if let Some((_, suffix)) = full.split_once("/Dev/GitHub/") {
            return format!("Repo · {}", suffix.split('/').next().unwrap_or_default());
        }
        if let Some(source) = self.skills.get(dir) {
            return source.clone();
        }
        if full.contains("/agent-sync/hub/content/skills/") {
            return "Agent Sync".into();
        }
        "User".into()
    }
}

// Inspect the resolved source, including shared links and older installations
// linked directly into a CozyCode checkout. A skill name alone proves nothing.
pub(crate) fn bundled_skill(path: &Path) -> bool {
    let Some(folder) = path.parent() else {
        return false;
    };
    let Some(name) = folder.file_name().and_then(|v| v.to_str()) else {
        return false;
    };
    let relative = match name {
        "artificial-analysis" | "organize-threads" | "task-list" => "skills",
        "cozycode" | "cozycode-make" | "cozycode-extensions" => "integrations/cozycode/skill",
        "agent-browser" => "integrations/agent-browser/skill",
        "chatgpt-web-subagent" => "integrations/chatgpt/skill",
        "prune" => "integrations/steward/skill",
        "keep" => "integrations/keep/skill",
        _ => return false,
    };
    let Some(base) = folder.parent().filter(|p| p.ends_with(relative)) else {
        return false;
    };
    let Some(root) = base
        .ancestors()
        .nth(Path::new(relative).components().count())
    else {
        return false;
    };
    root.ends_with(".local/share/omarchycode")
        || root.ends_with("Contents/share/omarchycode")
        || (root.join("integrations/build").is_file() && root.join("bin/desktop-channel").is_file())
}

pub(crate) fn location(path: &Path) -> &'static str {
    let s = path.to_string_lossy();
    for (part, name) in [
        ("/.codex/", "Codex"),
        ("/.claude/", "Claude"),
        ("/.agents/", "Shared"),
        ("/.config/opencode/", "OpenCode"),
        ("/.grok/", "Grok"),
        ("/.copilot/", "Copilot"),
        ("/.cursor/", "Cursor"),
        ("/.qwen/", "Qwen"),
        ("/.pi/agent/", "Pi"),
        ("/.gemini/antigravity-cli/", "Antigravity"),
        ("/.agent/", "Antigravity"),
        ("/.gemini/config/", "Antigravity"),
        ("/.gemini/", "Gemini"),
        ("/.config/actionshell/", "ActionShell"),
        ("/.config/brainshell/", "ActionShell"),
    ] {
        if s.contains(part) {
            return name;
        }
    }
    "Local"
}

/// Keep local exclusions out of the shared hub. A failed write must not
/// silently disable an integration on the next sync.
pub(crate) fn excluding(
    kind: &str,
    key: &[u8],
    change: impl FnOnce() -> crate::Result<()>,
) -> crate::Result<()> {
    Exclusions::local(kind)?.record([key], change)
}

/// Keep sync out of a batch until the last configuration has been written.
pub(crate) struct Exclusions {
    dir: PathBuf,
    _lock: std::fs::File,
}

impl Exclusions {
    pub(crate) fn local(kind: &str) -> crate::Result<Self> {
        let home = disk::home().ok_or_else(|| crate::rpc::invalid("No home directory."))?;
        Self::at(&home, kind)
    }

    pub(crate) fn at(home: &Path, kind: &str) -> crate::Result<Self> {
        let base = home.join(".local/share/agent-sync");
        let dir = base.join("excluded").join(kind);
        std::fs::create_dir_all(&dir)?;
        let lock = std::fs::File::options()
            .append(true)
            .create(true)
            .open(base.join("run.lock"))?;
        lock.try_lock()
            .map_err(|_| crate::rpc::invalid("Sync is running. Try again when it finishes."))?;
        Ok(Self { dir, _lock: lock })
    }

    pub(crate) fn record<'a>(
        &self,
        keys: impl IntoIterator<Item = &'a [u8]>,
        change: impl FnOnce() -> crate::Result<()>,
    ) -> crate::Result<()> {
        use sha2::{Digest, Sha256};
        use std::fs;
        let mut created = Vec::new();
        let result = (|| {
            for key in keys {
                let marker = self.dir.join(format!("{:x}", Sha256::digest(key)));
                match fs::File::create_new(&marker) {
                    Ok(_) => created.push(marker),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && marker.is_file() => {
                    }
                    Err(e) => return Err(e.into()),
                }
            }
            change()
        })();
        if result.is_err() {
            for marker in created {
                fs::remove_file(marker)?;
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::Exclusions;
    use crate::rpc::invalid;

    #[test]
    fn failed_batch_keeps_earlier_exclusions_and_releases_sync() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let sync = Exclusions::at(dir.path(), "mcp")?;
        let previous = b"codex/demo".as_slice();
        let next = b"cursor/demo".as_slice();
        sync.record([previous], || Ok(()))?;
        assert!(Exclusions::at(dir.path(), "skills").is_err());
        assert!(
            sync.record([previous, next], || Err(invalid("stale")))
                .is_err()
        );
        assert_eq!(sync.dir.read_dir()?.count(), 1);
        sync.record([previous], || Ok(()))?;
        assert_eq!(sync.dir.read_dir()?.count(), 1);
        drop(sync);
        Exclusions::at(dir.path(), "skills")?;
        Ok(())
    }
}
