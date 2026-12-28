//! Compare file identities, including symlink targets used by linked accounts.
//! No credentials, server arguments or file contents are cached here.
use super::disk;
use std::{
    collections::BTreeSet,
    hash::{DefaultHasher, Hash, Hasher},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stamp {
    catalog: u64,
    pub(crate) signal: u64,
}

fn mark(path: &Path, hash: &mut DefaultHasher) {
    path.hash(hash);
    if let Ok(m) = path.metadata() {
        (m.dev(), m.ino(), m.len(), m.mtime(), m.mtime_nsec()).hash(hash);
    }
}

impl crate::Profile {
    /// A bounded filesystem scan for the selected provider and project.
    #[must_use]
    pub fn ability_stamp(&self, project: &Path, scratch: Option<&Path>) -> Stamp {
        let mut hash = DefaultHasher::new();
        let mut signal = DefaultHasher::new();
        if let Some(dir) = scratch {
            mark(&dir.join("reload-tools"), &mut signal);
        }
        if let Ok(dir) = crate::install_dir() {
            mark(&dir.join("omarchycode"), &mut hash);
        }
        if let Some(home) = disk::home() {
            let file = match self.command.as_str() {
                "codex" => self
                    .home
                    .clone()
                    .or_else(|| std::env::var_os("CODEX_HOME").map(PathBuf::from))
                    .unwrap_or_else(|| home.join(".codex"))
                    .join("config.toml"),
                "claude" => home.join(".claude.json"),
                "grok" => home.join(".grok/config.toml"),
                "agy" => home.join(".gemini/config/mcp_config.json"),
                _ => home.join(".config/opencode/opencode.json"),
            };
            mark(&file, &mut hash);
        }
        for root in disk::upward(project) {
            let file = match self.command.as_str() {
                "codex" => ".codex/config.toml",
                "claude" => ".mcp.json",
                _ => "opencode.json",
            };
            mark(&root.join(file), &mut hash);
        }
        let dirs: BTreeSet<PathBuf> = disk::places(self, project)
            .into_iter()
            .filter_map(|(dir, _)| dir.canonicalize().ok())
            .collect();
        let mut paths = BTreeSet::new();
        for dir in dirs {
            mark(&dir, &mut hash);
            if let Ok(entries) = dir.read_dir() {
                for file in entries
                    .take(1024usize.saturating_sub(paths.len()))
                    .flatten()
                {
                    paths.insert(file.path().join("SKILL.md"));
                }
            }
        }
        for path in paths {
            mark(&path, &mut hash);
        }
        Stamp {
            catalog: hash.finish(),
            signal: signal.finish(),
        }
    }
}
