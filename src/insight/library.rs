//! Local desktop sources. A captured path or model message is never a write target.
mod removal;
use crate::abilities::origins::{Origins, bundled_skill, location};
use crate::{Result, Store, Target, abilities::disk::header, check, keep::Gate, rpc::invalid};
pub use removal::Removal;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

pub const MAX_FILE: usize = 1_048_576;
const MAX_TOTAL: usize = 12 * MAX_FILE;
const RULES: [&str; 5] = [
    "AGENTS.md",
    "AGENTS.override.md",
    "CLAUDE.md",
    "SOUL.md",
    "GEMINI.md",
];

#[derive(Clone, Debug)]
pub struct Source {
    aliases: Vec<PathBuf>,
    removals: Vec<Removal>,
    real: PathBuf,
    bundled: bool,
    version: blake3::Hash,
    pub scope: String,
    pub skill: bool,
    pub readonly: Option<&'static str>,
}

impl Source {
    #[must_use]
    pub fn bundled(&self) -> bool {
        self.bundled
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.real
    }

    #[must_use]
    pub fn matches_path(&self, path: &str) -> bool {
        self.aliases.iter().any(|p| p == Path::new(path)) || self.real == Path::new(path)
    }

    #[must_use]
    pub fn aliases(&self) -> &[PathBuf] {
        &self.aliases
    }

    fn verify(&self) -> Result<()> {
        for alias in &self.aliases {
            check(
                alias.canonicalize()? == self.real,
                "This link changed. Refresh the library first.",
            )?;
        }
        check(
            self.real.canonicalize()? == self.real,
            "This link changed. Refresh the library first.",
        )
    }

    fn replace(&self, text: &str) -> Result<()> {
        if let Some(why) = self.readonly {
            return Err(invalid(why));
        }
        check(
            text.len() <= MAX_FILE && !text.contains('\0'),
            "Choose plain text up to 1 MiB.",
        )?;
        self.verify()?;
        let original = open(&self.real)?;
        original
            .try_lock()
            .map_err(|_| invalid("File in use. Try saving again."))?;
        let meta = original.metadata()?;
        check(
            !meta.permissions().readonly()
                && meta.nlink() == 1
                && meta.uid() == rustix::process::geteuid().as_raw(),
            "This file is read-only or has hard links.",
        )?;
        let old = read(&original)?;
        check(
            blake3::hash(old.as_bytes()) == self.version,
            "File changed on disk. Copy your edits and refresh.",
        )?;
        if self.skill {
            validate_skill(&old, text)?;
        }
        let parent = self
            .real
            .parent()
            .ok_or_else(|| invalid("Missing source folder"))?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        temp.write_all(text.as_bytes())?;
        temp.as_file().set_permissions(meta.permissions())?;
        temp.as_file().sync_all()?;
        self.verify()?;
        let latest = fs::symlink_metadata(&self.real)?;
        check(
            latest.ino() == meta.ino()
                && latest.dev() == meta.dev()
                && blake3::hash(read(&open(&self.real)?)?.as_bytes()) == self.version,
            "File changed on disk. Copy your edits and refresh.",
        )?;
        temp.persist(&self.real).map_err(|e| e.error)?;
        Ok(())
    }
}

fn validate_skill(old: &str, new: &str) -> Result<()> {
    check(!new.trim().is_empty(), "A skill needs instructions.")?;
    if let Some(saved) = header(old) {
        let next =
            header(new).ok_or_else(|| invalid("Keep the skill header between --- lines."))?;
        check(
            (saved.name.is_none() || next.name.is_some())
                && (saved.detail.is_empty() || !next.detail.is_empty()),
            "Keep the skill name and description.",
        )?;
        if old.lines().take(5).any(|l| l == "origin: cozycode-review") {
            check(
                new.len() <= 2400
                    && next.name == saved.name
                    && new.lines().take(5).any(|l| l == "origin: cozycode-review"),
                "Keep the learned skill name, origin and 2,400 byte limit.",
            )?;
        }
    }
    Ok(())
}

fn open(path: &Path) -> Result<File> {
    let file = File::options()
        .read(true)
        .custom_flags(
            (rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK)
                .bits()
                .cast_signed(),
        )
        .open(path)?;
    check(file.metadata()?.is_file(), "Choose a regular file.")?;
    Ok(file)
}

fn read(file: &File) -> Result<String> {
    let mut body = String::new();
    file.take(1_048_577).read_to_string(&mut body)?;
    check(
        body.len() <= MAX_FILE && !body.contains('\0'),
        "Oversized or binary file.",
    )?;
    Ok(body)
}

pub struct Document {
    pub source: Source,
    pub title: String,
    pub summary: String,
    pub text: String,
}

#[derive(Default)]
pub struct Library {
    pub files: Vec<Document>,
    pub skipped: usize,
}

#[derive(Default)]
struct Scan {
    origins: Origins,
    seen: BTreeMap<PathBuf, usize>,
    bytes: usize,
    result: Library,
}

fn read_only(real: &Path) -> Option<&'static str> {
    if real.ends_with("SKILL.md") && bundled_skill(real) {
        Some("Included with CozyCode. Use the switch in Skills to disable it.")
    } else if real.to_string_lossy().contains("/plugins/cache/")
        || real.to_string_lossy().contains("/skills/.system/")
    {
        Some("Managed by the provider. Change it in the provider or plugin settings.")
    } else if real
        .to_string_lossy()
        .contains("/agent-sync/hub/content/skills/")
    {
        Some("Synced copy. Edit on the machine that owns this skill.")
    } else if real.starts_with("/usr/share/omarchy") {
        Some("Managed by Omarchy.")
    } else {
        None
    }
}

impl Scan {
    fn add(&mut self, alias: &Path, scope: &'static str, root: Option<&Path>) {
        let Ok(real) = alias.canonicalize() else {
            return;
        };
        let skill = alias.ends_with("SKILL.md");
        if root.is_some_and(|r| !real.starts_with(r))
            || !(real.ends_with("SKILL.md") && skill
                || !skill && RULES.iter().any(|n| real.ends_with(n)))
        {
            return;
        }
        if let Some(file) = self
            .seen
            .get(&real)
            .and_then(|i| self.result.files.get_mut(*i))
        {
            if !file.source.aliases.iter().any(|p| p == alias) {
                file.source.aliases.push(alias.into());
                file.source.register(alias, scope == "Local");
            }
            return;
        }
        if self.result.files.len() >= 1024 || self.bytes >= MAX_TOTAL {
            self.skip();
            return;
        }
        let Ok(text) = open(&real).and_then(|f| read(&f)) else {
            self.skip();
            return;
        };
        self.bytes = self.bytes.saturating_add(text.len());
        if self.bytes > MAX_TOTAL {
            self.skip();
            return;
        }
        self.seen.insert(real.clone(), self.result.files.len());
        self.document(alias, scope, real, text);
    }

    fn document(&mut self, alias: &Path, scope: &'static str, real: PathBuf, text: String) {
        let skill = alias.ends_with("SKILL.md");
        let name = if skill {
            alias.parent().and_then(Path::file_name)
        } else {
            alias.file_name()
        };
        let head = if skill {
            header(&text).unwrap_or_default()
        } else {
            crate::abilities::disk::Header::default()
        };
        let mut title = head
            .name
            .unwrap_or_else(|| name.unwrap_or_default().to_string_lossy().into_owned());
        let local = scope == "Local";
        let (scope, summary) =
            self.describe((alias, &real), scope, &text, (&mut title, head.detail));
        let readonly = read_only(&real);
        let mut source = Source {
            removals: Vec::new(),
            aliases: vec![alias.into()],
            bundled: skill && bundled_skill(&real),
            real,
            scope,
            skill,
            readonly,
            version: blake3::hash(text.as_bytes()),
        };
        source.register(alias, local);
        self.result.files.push(Document {
            source,
            title,
            summary,
            text,
        });
    }

    fn describe(
        &self,
        (alias, real): (&Path, &Path),
        scope: &str,
        text: &str,
        (title, detail): (&mut String, String),
    ) -> (String, String) {
        if scope == "Project" && !bundled_skill(real) {
            return (scope.into(), detail);
        }
        let base = if scope == "Plugin" {
            scope
        } else {
            location(alias)
        };
        if alias.ends_with("SKILL.md") {
            if text.lines().take(5).any(|l| l == "origin: cozycode-review") {
                return ("Learned".into(), detail);
            }
            let label = self.origins.label(real, base);
            return (label, detail);
        }
        if real.ends_with(".agents/AGENTS.md") {
            *title = "Shared rules".into();
            return (
                "Full".into(),
                "AGENTS.md · Common instructions for linked harnesses".into(),
            );
        }
        if base == "ActionShell" && alias.ends_with("AGENTS.md") {
            *title = "Lightweight rules".into();
            return (
                base.into(),
                "AGENTS.md · Short instructions for ActionShell and Imp".into(),
            );
        }
        (base.into(), detail)
    }

    fn skip(&mut self) {
        self.result.skipped = self.result.skipped.saturating_add(1);
    }

    fn bundle(&mut self, root: &Path) {
        self.personal(root);
        for name in ["cozycode", "agent-browser", "chatgpt", "steward"] {
            let folder = root.join("integrations").join(name).join("skill");
            if let Ok(entries) = folder.read_dir() {
                for entry in entries.take(32).flatten() {
                    let path = entry.path().join("SKILL.md");
                    if path.canonicalize().is_ok_and(|p| bundled_skill(&p)) {
                        self.add(&path, "Local", None);
                    }
                }
            }
        }
    }

    fn personal(&mut self, dir: &Path) {
        for name in RULES {
            self.add(&dir.join(name), "Local", None);
        }
        let skills = dir.join("skills");
        for folder in [skills.clone(), skills.join(".system")] {
            if let Ok(dirs) = folder.read_dir() {
                for entry in dirs.take(2048).flatten() {
                    self.add(&entry.path().join("SKILL.md"), "Local", None);
                }
            }
        }
    }

    fn tree(&mut self, path: &Path, scope: &'static str) {
        let Ok(root) = path.canonicalize() else {
            return;
        };
        let walk = walkdir::WalkDir::new(&root)
            .max_depth(16)
            .into_iter()
            .filter_entry(|e| {
                !matches!(
                    e.file_name().to_str(),
                    Some(
                        ".git"
                            | "target"
                            | "node_modules"
                            | ".venv"
                            | "vendor"
                            | ".cache"
                            | "dist"
                            | "build"
                            | ".next"
                    )
                )
            });
        for (i, entry) in walk.take(30_001).enumerate() {
            if i == 30_000 {
                self.skip();
                break;
            }
            let Ok(entry) = entry else {
                continue;
            };
            let file = entry.path();
            if file.ends_with("SKILL.md") || RULES.iter().any(|name| file.ends_with(name)) {
                self.add(file, scope, Some(&root));
            }
        }
    }

    fn finish(mut self, gate: &Gate) -> Result<Library> {
        // Avoid starting one password check process per skill on a large installation.
        let mut clean = Vec::new();
        for chunk in self.result.files.chunks(12) {
            let combined = chunk
                .iter()
                .map(|d| d.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            if combined.len() < 256_000 && gate.attached("Library", &combined).is_ok() {
                clean.extend(chunk.iter().map(|_| true));
            } else {
                for doc in chunk {
                    clean.push(gate.outgoing(&doc.text, "")?.1.is_empty());
                }
            }
        }
        let mut keep = clean.into_iter();
        let files = &mut self.result.files;
        let before = files.len();
        files.retain(|_| keep.next() == Some(true));
        self.result.skipped = self
            .result
            .skipped
            .saturating_add(before.saturating_sub(files.len()));
        files.sort_by_cached_key(|doc| {
            (
                doc.source.skill,
                doc.title.to_lowercase(),
                !doc.source.bundled(),
                doc.source.real.clone(),
            )
        });
        Ok(self.result)
    }
}

impl Store {
    /// Only called by the local desktop library on demand.
    /// # Errors
    /// Returns workspace or password protection failures.
    pub fn context_library(&self, target: Target, personal: bool) -> Result<Library> {
        let db = self.db()?;
        let roots = if target.project == 0 {
            Vec::new()
        } else if let Some(id) = target.thread {
            Self::context_roots(&db, target.project, id)?
        } else {
            Self::roots(&db, target.project)?
        };
        let mut scan = Scan::default();
        let home = std::env::var_os("HOME").map(PathBuf::from);
        if personal {
            scan.origins = Origins::load();
            if let Some(home) = &home {
                for name in [
                    ".agents",
                    ".codex",
                    ".claude",
                    ".config/opencode",
                    ".config/actionshell",
                    ".gemini",
                    ".gemini/config",
                    ".grok",
                    ".copilot",
                    ".cursor",
                    ".qwen",
                    ".pi/agent",
                    ".gemini/antigravity-cli",
                    ".agent",
                ] {
                    scan.personal(&home.join(name));
                }
                scan.tree(&home.join(".codex/plugins/cache"), "Plugin");
                scan.tree(&home.join(".claude/plugins/cache"), "Plugin");
                scan.bundle(&home.join(".local/share/omarchycode"));
            }
            if cfg!(target_os = "macos")
                && let Ok(bin) = crate::install_dir()
            {
                scan.bundle(&bin.join("../share/omarchycode"));
            }
            if let Some(dir) = actionshellengine::craft::own_dir().parent() {
                scan.personal(dir);
            }
            for profile in self.configured()?.iter().take(64) {
                if let Some(dir) = &profile.home {
                    scan.personal(dir);
                }
            }
        }
        for dir in roots.iter().take(32).map(Path::new) {
            if dir.parent().is_some() && home.as_deref() != Some(dir) {
                scan.tree(dir, "Project");
            } else {
                for name in RULES {
                    scan.add(&dir.join(name), "Project", Some(dir));
                }
            }
        }
        scan.finish(&self.gate()?)
    }

    /// Save against the exact version opened by the person in the desktop library.
    /// # Errors
    /// Rejects protected text, stale sources, broken links and failed writes.
    pub fn save_context_file(&self, source: &Source, text: &str) -> Result<()> {
        self.gate()?.attached("Context change", text)?;
        source.replace(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn nested_rules_share_one_target_and_stale_writes_fail() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("project");
        let folder = root.join("docs");
        fs::create_dir_all(&folder)?;
        let path = folder.join("AGENTS.md");
        let link = folder.join("CLAUDE.md");
        fs::write(&path, "before")?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640))?;
        symlink(&path, &link)?;
        let other = dir.path().join("AGENTS.md");
        fs::write(&other, "outside")?;
        symlink(&other, root.join("AGENTS.md"))?;
        let mut scan = Scan::default();
        scan.add(&link, "Project", Some(&root.canonicalize()?));
        scan.tree(&root, "Project");
        let library = scan.finish(&Gate::default())?;
        assert_eq!(library.files.len(), 1);
        let [doc] = library.files.as_slice() else {
            anyhow::bail!("one document")
        };
        assert!(doc.source.matches_path(&path.display().to_string()));
        assert!(doc.source.matches_path(&link.display().to_string()));
        doc.source.replace("# Updated\n")?;
        assert!(link.is_symlink());
        assert_eq!(fs::read_to_string(&link)?, "# Updated\n");
        assert_eq!(fs::metadata(&path)?.mode() & 0o777, 0o640);
        assert!(doc.source.replace("stale").is_err());
        fs::remove_file(&link)?;
        symlink(&other, &link)?;
        assert!(doc.source.replace("changed").is_err());
        assert_eq!(fs::read_to_string(&other)?, "outside");
        Ok(())
    }

    #[test]
    fn skill_metadata_and_bounded_edits() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let folder = dir.path().join("skills").join("tidy");
        fs::create_dir_all(&folder)?;
        let original =
            "---\nname: tidy\ndescription: Organize a shelf\norigin: cozycode-review\n---\n# Sort";
        fs::write(folder.join("SKILL.md"), original)?;
        let mut scan = Scan::default();
        scan.personal(dir.path());
        let library = scan.finish(&Gate::default())?;
        let [doc] = library.files.as_slice() else {
            anyhow::bail!("one skill")
        };
        assert_eq!(doc.title, "tidy");
        assert_eq!(doc.summary, "Organize a shelf");
        assert!(doc.source.replace("missing header").is_err());
        assert!(
            doc.source
                .replace(&format!("{original}{}", "x".repeat(2400)))
                .is_err()
        );
        doc.source
            .replace(&format!("{original}\n- Group by author"))?;
        Ok(())
    }
}
