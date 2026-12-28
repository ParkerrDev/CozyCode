//! What Claude Code's own files say: which skills are switched how, which
//! plugins are installed and enabled, how often each skill was used, and
//! which marketplace category a plugin is filed under.

use crate::model::{Agent, Note, Plugin, Scope};
use crate::read::{self, ReadError};
use crate::roots::{self, PluginRoot, Root};
use reclaim::Context;
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

/// The most plugins read.
const MAX_PLUGINS: usize = 256;

/// Claude Code's state, read once per inventory.
#[derive(Debug, Clone, Default)]
pub struct ClaudeState {
    pub settings_file: PathBuf,
    /// `skillOverrides` in `settings.json`.
    pub overrides: Map<String, Value>,
    /// `enabledPlugins` in `settings.json`.
    pub enabled_plugins: Map<String, Value>,
    /// `~/.claude.json`, which holds `skillUsage` and `mcpServers`.
    pub state: Map<String, Value>,
    pub state_file: PathBuf,
    /// `installed_plugins.json`'s `plugins`.
    pub installed: Map<String, Value>,
    /// Plugin name to marketplace category.
    pub catalog: Vec<(String, String)>,
}

/// Reads an object, noting anything but absence.
pub fn object(path: &Path, max: u64, comments: bool, notes: &mut Vec<Note>) -> Map<String, Value> {
    match read::json(path, max, comments) {
        Ok(Value::Object(map)) => map,
        Ok(_) => {
            notes.push(Note {
                what: path.display().to_string(),
                detail: "not an object".into(),
            });
            Map::new()
        }
        Err(ReadError::Absent) => Map::new(),
        Err(error) => {
            notes.push(Note {
                what: path.display().to_string(),
                detail: error.to_string(),
            });
            Map::new()
        }
    }
}

fn table(map: &Map<String, Value>, key: &str) -> Map<String, Value> {
    map.get(key)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

impl ClaudeState {
    /// Reads Claude Code's files under the context's home.
    #[must_use]
    pub fn read(context: &Context, notes: &mut Vec<Note>) -> Self {
        let dir = roots::claude_dir(context);
        let settings_file = dir.join("settings.json");
        let settings = object(&settings_file, read::MAX_READ, false, notes);
        let state_file = context.home.join(".claude.json");
        let state = object(&state_file, read::LARGE_READ, false, notes);
        let installed = object(
            &dir.join("plugins/installed_plugins.json"),
            read::MAX_READ,
            false,
            notes,
        );
        let catalog_file = dir.join("plugins/plugin-catalog-cache.json");
        let catalog = catalog(&object(&catalog_file, read::LARGE_READ, false, notes));
        Self {
            settings_file,
            overrides: table(&settings, "skillOverrides"),
            enabled_plugins: table(&settings, "enabledPlugins"),
            installed: table(&installed, "plugins"),
            state,
            state_file,
            catalog,
        }
    }

    /// What Claude Code has a skill set to: the override under its declared
    /// name, then under its directory, then `on`; and `off` when its plugin
    /// is disabled.
    #[must_use]
    pub fn skill_value(&self, dir_name: &str, declared: &str, plugin: Option<&str>) -> String {
        if plugin.is_some_and(|id| !self.plugin_enabled(id)) {
            return "off".into();
        }
        [declared, dir_name]
            .iter()
            .find_map(|key| self.overrides.get(*key).and_then(Value::as_str))
            .map_or_else(|| "on".to_owned(), |value| read::clip(value, 32))
    }

    /// Whether a plugin is enabled: anything but an explicit `false`.
    #[must_use]
    pub fn plugin_enabled(&self, id: &str) -> bool {
        self.enabled_plugins.get(id).and_then(Value::as_bool) != Some(false)
    }

    /// How often a skill was used, from `skillUsage`.
    #[must_use]
    pub fn usage(&self, dir_name: &str, declared: &str) -> crate::model::Usage {
        let usage = self.state.get("skillUsage").and_then(Value::as_object);
        let entry = usage.and_then(|map| map.get(dir_name).or_else(|| map.get(declared)));
        let Some(entry) = entry else {
            return crate::model::Usage::default();
        };
        let last = entry
            .get("lastUsedAt")
            .and_then(Value::as_i64)
            .filter(|ms| *ms > 0)
            .and_then(|ms| ms.checked_div(1000));
        crate::model::Usage {
            count: entry.get("usageCount").and_then(Value::as_u64).unwrap_or(0),
            last_used_at: last,
            tracked: true,
        }
    }

    /// The marketplace category of a plugin named `name`.
    #[must_use]
    pub fn official_category(&self, name: &str) -> Option<&str> {
        self.catalog
            .iter()
            .find(|(plugin, _)| plugin == name)
            .map(|(_, category)| category.as_str())
    }

    /// Each installed plugin's records, as `(id, record)`, bounded.
    fn records(&self) -> Vec<(&String, &Value)> {
        self.installed
            .iter()
            .take(MAX_PLUGINS)
            .flat_map(|(id, records)| {
                records
                    .as_array()
                    .map(|list| {
                        list.iter()
                            .take(16)
                            .map(|record| (id, record))
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default()
            })
            .collect()
    }

    /// The skills folders inside installed plugins, at the install path
    /// Claude Code recorded rather than the newest one in the cache.
    #[must_use]
    pub fn plugin_roots(&self) -> Vec<Root> {
        let mut out = Vec::new();
        for (id, record) in self.records() {
            let (name, marketplace) = id.split_once('@').unwrap_or((id.as_str(), ""));
            let plain = !name.is_empty()
                && name.len() <= 64
                && name
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || "._-".contains(ch));
            let Some(path) = record.get("installPath").and_then(Value::as_str) else {
                continue;
            };
            if !plain || !Path::new(path).is_absolute() {
                continue;
            }
            out.push(Root {
                path: Path::new(path).join("skills"),
                agents: vec![Agent::Claude],
                scope: Scope::Plugin,
                plugin: Some(PluginRoot {
                    id: id.clone(),
                    name: name.to_owned(),
                    marketplace: read::clip(marketplace, 128),
                    sha: record
                        .get("gitCommitSha")
                        .and_then(Value::as_str)
                        .map(|sha| read::clip(sha, 64)),
                }),
            });
        }
        out
    }

    /// Every installed plugin. `skills` is filled in by the caller.
    #[must_use]
    pub fn plugins(&self) -> Vec<Plugin> {
        self.records()
            .into_iter()
            .map(|(id, record)| {
                let scalar = |key: &str| scalar(record.get(key));
                let (name, marketplace) = id.split_once('@').unwrap_or((id.as_str(), ""));
                Plugin {
                    id: read::clip(id, 128),
                    name: read::clip(name, 64),
                    marketplace: read::clip(marketplace, 128),
                    version: scalar("version"),
                    scope: scalar("scope").unwrap_or_else(|| "user".into()),
                    enabled: self.plugin_enabled(id),
                    install_path: PathBuf::from(scalar("installPath").unwrap_or_default()),
                    installed_sha: scalar("gitCommitSha"),
                    skills: 0,
                }
            })
            .collect()
    }
}

/// A string or a number from someone else's JSON, as bounded text.
fn scalar(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) => Some(read::clip(text, 4096)).filter(|text| !text.is_empty()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn catalog(cache: &Map<String, Value>) -> Vec<(String, String)> {
    let plugins = cache
        .get("catalog")
        .and_then(|catalog| catalog.get("plugins"))
        .and_then(Value::as_object);
    plugins
        .map(|map| {
            map.values()
                .take(4096)
                .filter_map(|entry| {
                    let listing = entry.get("marketplace_entry")?;
                    let name = listing.get("name")?.as_str()?;
                    let category = listing.get("category")?.as_str()?;
                    (!name.is_empty() && !category.is_empty())
                        .then(|| (read::clip(name, 128), read::clip(category, 32)))
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overrides_plugins_and_usage_are_read() {
        let home = tempfile::tempdir().unwrap();
        let context = Context::under(home.path(), 0).unwrap();
        let claude = home.path().join(".claude/plugins");
        std::fs::create_dir_all(&claude).unwrap();
        std::fs::write(
            home.path().join(".claude/settings.json"),
            r#"{"skillOverrides":{"b":"off","decl":"name-only"},"enabledPlugins":{"p@m":false}}"#,
        )
        .unwrap();
        std::fs::write(
            home.path().join(".claude.json"),
            r#"{"skillUsage":{"a":{"usageCount":3,"lastUsedAt":1700000000500}}}"#,
        )
        .unwrap();
        std::fs::write(
            claude.join("installed_plugins.json"),
            r#"{"plugins":{"p@m":[{"installPath":"/opt/p/1.0","version":"1.0","gitCommitSha":"abc"}],"bad name@m":[{"installPath":"/x"}]}}"#,
        )
        .unwrap();
        let mut notes = Vec::new();
        let state = ClaudeState::read(&context, &mut notes);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(state.skill_value("a", "a", None), "on");
        assert_eq!(state.skill_value("b", "b", None), "off");
        assert_eq!(state.skill_value("dir", "decl", None), "name-only");
        assert_eq!(state.skill_value("a", "a", Some("p@m")), "off");
        let usage = state.usage("a", "a");
        assert_eq!((usage.count, usage.last_used_at), (3, Some(1_700_000_000)));
        let roots = state.plugin_roots();
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0].path, Path::new("/opt/p/1.0/skills"));
        let plugins = state.plugins();
        assert_eq!(plugins.len(), 2);
        assert!(
            plugins
                .iter()
                .any(|plugin| plugin.id == "p@m" && !plugin.enabled)
        );
    }
}
