//! A link belongs to a harness. Its target may belong to an unrelated repository.
use super::{MetadataExt, Path, PathBuf, Result, Source, check, fs, invalid, open, read};

#[derive(Clone, Debug)]
pub struct Removal {
    local: bool,
    path: PathBuf,
    link: Option<PathBuf>,
    parent: PathBuf,
    id: (u64, u64),
}

impl Removal {
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[must_use]
    pub fn is_link(&self) -> bool {
        self.link.is_some()
    }

    #[must_use]
    pub fn agent(&self) -> &'static str {
        crate::abilities::origins::location(&self.path)
    }

    fn snapshot(path: &Path, local: bool) -> Option<Self> {
        let parent = path.parent()?.canonicalize().ok()?;
        if parent.starts_with("/usr/share/omarchy") {
            return None;
        }
        let meta = fs::symlink_metadata(path).ok()?;
        if meta.uid() != rustix::process::geteuid().as_raw() {
            return None;
        }
        let link = if meta.is_symlink() {
            Some(path.read_link().ok()?)
        } else {
            if !meta.is_file() || meta.nlink() != 1 || meta.permissions().readonly() {
                return None;
            }
            None
        };
        Some(Self {
            local,
            path: path.into(),
            link,
            parent,
            id: (meta.dev(), meta.ino()),
        })
    }

    fn validate(&self) -> Result<()> {
        let stale = "Installation changed. Refresh the library first.";
        let latest = Self::snapshot(&self.path, self.local).ok_or_else(|| invalid(stale))?;
        check(
            latest.parent == self.parent && latest.link == self.link && latest.id == self.id,
            stale,
        )
    }

    fn unlink(&self) -> Result<()> {
        self.validate()?;
        fs::remove_file(&self.path)?;
        Ok(())
    }
}

impl Source {
    pub(super) fn register(&mut self, alias: &Path, local: bool) {
        if !self.skill || self.bundled() {
            return;
        }
        let Some(folder) = alias.parent() else {
            return;
        };
        let target = if local && folder.is_symlink() {
            folder
        } else if local && alias.is_symlink() {
            alias
        } else if self.readonly.is_none()
            && alias.canonicalize().ok().as_ref() == Some(&self.real)
            && !self
                .real
                .to_string_lossy()
                .contains("/.local/share/omarchycode/integrations/")
        {
            &self.real
        } else {
            return;
        };
        if let Some(action) = Removal::snapshot(target, local)
            && !self.removals.iter().any(|r| r.id == action.id)
        {
            self.removals.push(action);
        }
    }

    #[must_use]
    pub fn removals(&self) -> &[Removal] {
        &self.removals
    }

    /// # Errors
    /// Rejects a changed file or link and anything outside the scanned choices.
    pub fn remove(&self, index: usize) -> Result<()> {
        let action = self
            .removals
            .get(index)
            .ok_or_else(|| invalid("Missing installation."))?;
        let _file = self.lock_skill()?;
        if action.is_link() {
            return crate::abilities::origins::excluding("skills", action.sync_key()?, || {
                action.unlink()
            });
        }
        action.unlink()
    }

    fn lock_skill(&self) -> Result<fs::File> {
        check(!self.bundled(), "Disable bundled skills in Settings.")?;
        self.verify()?;
        let file = open(&self.real)?;
        file.try_lock()
            .map_err(|_| invalid("Skill in use. Try again."))?;
        check(
            blake3::hash(read(&file)?.as_bytes()) == self.version,
            "Skill changed. Refresh the library first.",
        )?;
        Ok(file)
    }

    /// Only links and direct installations in agent skill directories.
    pub fn installations(&self) -> impl Iterator<Item = &Removal> {
        self.removals.iter().filter(|r| {
            r.local
                && !r
                    .path
                    .to_string_lossy()
                    .contains("/.local/share/omarchycode/skills/")
        })
    }

    /// Remove the reviewed personal installations together, keeping the sources.
    /// # Errors
    /// Rejects changed links, changed contents and existing disabled copies.
    pub fn remove_from_agents(sources: &[Self]) -> Result<()> {
        let sync = crate::abilities::origins::Exclusions::local("skills")?;
        Self::detach(sources, &sync)
    }

    fn detach(sources: &[Self], sync: &crate::abilities::origins::Exclusions) -> Result<()> {
        let mut locks = Vec::new();
        let mut actions = Vec::new();
        for source in sources {
            locks.push(source.lock_skill()?);
            for item in source.installations() {
                item.validate()?;
                if !item.is_link() {
                    check(
                        !item.disabled().try_exists()?,
                        "A disabled copy already exists.",
                    )?;
                }
                actions.push(item);
            }
        }
        check(!actions.is_empty(), "No agent installations found.")?;
        // Links can resolve through another installation. Check them all before
        // changing anything, then verify each directory entry at removal time.
        actions.sort_by_key(|item| !item.is_link());
        for (n, item) in actions.into_iter().enumerate() {
            let path = item.sync_key()?;
            let folder = path.rsplit(|b| *b == b'/').next().unwrap_or_default();
            let all = [b"*/".as_slice(), folder].concat();
            sync.record([path, all.as_slice()], || item.detach())
                .map_err(|e| {
                    invalid(&format!(
                        "Removed {n} installations. {}: {e}",
                        item.path.display()
                    ))
                })?;
        }
        Ok(())
    }
}

impl Removal {
    fn sync_key(&self) -> Result<&[u8]> {
        let path = if self.path.ends_with("SKILL.md") {
            self.path
                .parent()
                .ok_or_else(|| invalid("Missing skill folder."))?
        } else {
            &self.path
        };
        Ok(path.as_os_str().as_encoded_bytes())
    }

    fn disabled(&self) -> PathBuf {
        self.path.with_file_name("SKILL.md.disabled")
    }

    fn detach(&self) -> Result<()> {
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        if self.is_link() {
            return self.unlink();
        }
        self.validate()?;
        renameat_with(
            CWD,
            &self.path,
            CWD,
            self.disabled(),
            RenameFlags::NOREPLACE,
        )
        .map_err(std::io::Error::from)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::Scan;
    use super::*;
    use anyhow::Context;

    #[test]
    fn registration_unlinks_without_touching_external_source() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let skills = dir.path().join("skills");
        let outside = dir.path().join("source");
        fs::create_dir(&skills)?;
        fs::create_dir(&outside)?;
        fs::write(outside.join("SKILL.md"), "hello")?;
        let link = skills.join("test");
        std::os::unix::fs::symlink(&outside, &link)?;
        let mut scan = Scan::default();
        scan.personal(dir.path());
        let file = &scan.result.files.first().context("skill")?.source;
        let action = file.removals().first().context("link")?;
        assert!(action.is_link());
        action.unlink()?;
        assert!(!link.is_symlink());
        assert_eq!(fs::read_to_string(outside.join("SKILL.md"))?, "hello");
        Ok(())
    }

    #[test]
    fn rules_never_offer_deletion_and_changed_skills_survive() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("skills/demo/SKILL.md");
        fs::create_dir_all(path.parent().context("parent")?)?;
        fs::write(dir.path().join("AGENTS.md"), "instructions")?;
        fs::write(&path, "original")?;
        let mut scan = Scan::default();
        scan.personal(dir.path());
        let files = scan.result.files;
        let rules = &files.first().context("rules")?.source;
        assert!(rules.removals().is_empty());
        let skill = &files.last().context("skill")?.source;
        assert_eq!(skill.removals().len(), 1);
        fs::write(&path, "changed")?;
        assert!(skill.remove(0).is_err());
        assert_eq!(fs::read_to_string(path)?, "changed");
        Ok(())
    }

    #[test]
    fn detach_all_links_and_retain_original_and_project() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let home = dir.path();
        let own = home.join(".codex/skills/demo");
        let project = home.join("project/demo");
        for folder in [&own, &project] {
            fs::create_dir_all(folder)?;
            fs::write(folder.join("SKILL.md"), "content")?;
        }
        let mut scan = Scan::default();
        for name in [".claude", ".cursor", ".qwen"] {
            let root = home.join(name);
            fs::create_dir_all(root.join("skills"))?;
            std::os::unix::fs::symlink(&own, root.join("skills/demo"))?;
            scan.personal(&root);
        }
        scan.personal(&home.join(".codex"));
        scan.tree(&project, "Project");
        let sources: Vec<_> = scan
            .result
            .files
            .into_iter()
            .map(|doc| doc.source)
            .collect();
        assert_eq!(sources.len(), 2);
        let sync = crate::abilities::origins::Exclusions::at(home, "skills")?;
        Source::detach(&sources, &sync)?;
        for name in [".claude", ".cursor", ".qwen"] {
            assert!(!home.join(name).join("skills/demo").is_symlink());
        }
        assert!(!own.join("SKILL.md").exists());
        assert_eq!(
            fs::read_to_string(own.join("SKILL.md.disabled"))?,
            "content"
        );
        assert!(project.join("SKILL.md").is_file());
        assert_eq!(
            home.join(".local/share/agent-sync/excluded/skills")
                .read_dir()?
                .count(),
            5
        );
        Ok(())
    }

    #[test]
    fn changed_or_disabled_copy_keeps_every_installation() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let home = dir.path();
        let mut scan = Scan::default();
        for name in [".codex", ".cursor"] {
            let root = home.join(name);
            let skill = root.join("skills/demo");
            fs::create_dir_all(&skill)?;
            fs::write(skill.join("SKILL.md"), "original")?;
            scan.personal(&root);
        }
        let sources: Vec<_> = scan
            .result
            .files
            .into_iter()
            .map(|doc| doc.source)
            .collect();
        let sync = crate::abilities::origins::Exclusions::at(home, "skills")?;
        let file = home.join(".cursor/skills/demo/SKILL.md");
        fs::write(file.with_extension("md.disabled"), "previous")?;
        assert!(Source::detach(&sources, &sync).is_err());
        fs::write(&file, "changed")?;
        assert!(Source::detach(&sources, &sync).is_err());
        assert_eq!(
            fs::read_to_string(home.join(".codex/skills/demo/SKILL.md"))?,
            "original"
        );
        assert_eq!(
            fs::read_to_string(file.with_extension("md.disabled"))?,
            "previous"
        );
        Ok(())
    }
}
