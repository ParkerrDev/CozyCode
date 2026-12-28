//! Read-only checkout summary and locally authored shortcuts for a project folder.
use crate::{
    Error, Result, Store, Target, check,
    git::{bounded, git},
    session,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Lines {
    pub added: u64,
    pub removed: u64,
}

/// The checkout card compares against the configured tracking branch, if any.
/// Only pass a fixed Git revision expression to diff, never a display name.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Comparison {
    pub base: String,
    pub lines: Lines,
}

fn upstream(root: &Path) -> Option<String> {
    let name = git(root, &["rev-parse", "--abbrev-ref", "@{upstream}"]).ok()?;
    let name = name.trim();
    (!name.is_empty() && !name.chars().any(char::is_control)).then(|| name.to_owned())
}

/// Git quotes paths containing tabs and newlines. Binary files have no line counts.
fn totals(raw: &[u8]) -> Option<Lines> {
    let mut lines = Lines::default();
    if !raw.is_empty() && !raw.ends_with(b"\n") {
        return None;
    }
    for row in raw.split(|b| *b == b'\n').filter(|r| !r.is_empty()) {
        let mut fields = row.splitn(3, |b| *b == b'\t');
        let (add, remove) = (fields.next()?, fields.next()?);
        fields.next()?;
        if add == b"-" && remove == b"-" {
            continue;
        }
        lines.added = lines
            .added
            .checked_add(std::str::from_utf8(add).ok()?.parse().ok()?)?;
        lines.removed = lines
            .removed
            .checked_add(std::str::from_utf8(remove).ok()?.parse().ok()?)?;
    }
    Some(lines)
}

fn diff_args<'a>(mode: &'a str, revision: &'a str, spaces: bool) -> Vec<&'a str> {
    let mut args = vec!["diff", mode, "--no-ext-diff", "--no-textconv", "--no-color"];
    if spaces {
        args.push("--ignore-all-space");
    }
    args.extend([revision, "--", "."]);
    args
}

fn count(path: &Path, revision: &str, spaces: bool) -> Result<Lines> {
    let raw = bounded(
        path,
        &diff_args("--numstat", revision, spaces),
        8,
        4_194_305,
    )?;
    check(raw.len() <= 4_194_304, "Too many changed files")?;
    totals(&raw).ok_or_else(|| Error::Invalid("Cannot count changed lines".into()))
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
pub struct Script {
    pub name: String,
    pub command: String,
}

impl Store {
    /// Net tracked edits against HEAD, independent of the preview size limit.
    /// # Errors
    /// Rejects unregistered directories and incomplete diffs.
    pub fn checkout_lines(&self, project: i64, root: &str, spaces: bool) -> Result<Lines> {
        self.verify_directory(project, root)?;
        count(Path::new(root), "HEAD", spaces)
    }

    /// Compare tracked files with the local upstream ref, falling back to HEAD.
    /// # Errors
    /// Rejects unregistered directories and incomplete diffs.
    pub fn checkout_comparison(
        &self,
        project: i64,
        root: &str,
        spaces: bool,
    ) -> Result<Comparison> {
        self.verify_directory(project, root)?;
        let path = Path::new(root);
        let base = upstream(path);
        let revision = if base.is_some() {
            "@{upstream}"
        } else {
            "HEAD"
        };
        Ok(Comparison {
            base: base.unwrap_or_else(|| "HEAD".into()),
            lines: count(path, revision, spaces)?,
        })
    }

    /// Show the net patch requested from the workspace card, including local commits.
    /// # Errors
    /// Rejects unregistered directories and failed Git commands.
    pub fn review_checkout(&self, project: i64, root: &str, spaces: bool) -> Result<String> {
        self.verify_directory(project, root)?;
        let path = Path::new(root);
        let Some(base) = upstream(path) else {
            return self.review_changes(project, Some(root), spaces);
        };
        let status = git(path, &["status", "--short", "--branch", "--", "."])?;
        let changes = git(path, &diff_args("--patch", "@{upstream}", spaces))?;
        Ok(format!("{root}\n{status}\nChanges vs {base}\n{changes}"))
    }

    // Never discover executable commands from an untrusted checkout.
    fn script_file(&self, project: i64, root: &str) -> PathBuf {
        let key = blake3::hash(root.as_bytes()).to_hex();
        self.directory()
            .join(format!("scripts-{project}-{key}.json"))
    }

    /// # Errors
    /// Rejects unregistered folders, unreadable or malformed local settings.
    pub fn project_scripts(&self, project: i64, root: &str) -> Result<Vec<Script>> {
        self.verify_directory(project, root)?;
        let list: Vec<Script> =
            session::read(&self.script_file(project, root))?.unwrap_or_default();
        validate(&list)?;
        Ok(list)
    }

    /// Replace the shortcuts only if no other window has changed them.
    /// # Errors
    /// Rejects conflicts, unavailable folders and invalid shortcuts.
    pub fn save_scripts(
        &self,
        project: i64,
        root: &str,
        old: &[Script],
        next: &[Script],
    ) -> Result<()> {
        validate(next)?;
        let path = self.script_file(project, root);
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(path.with_extension("lock"))?;
        let _guard = crate::lock::Lock::acquire(file)
            .map_err(|_| Error::Invalid("Another window is saving project scripts".into()))?;
        check(
            self.project_scripts(project, root)? == old,
            "Project scripts changed. Reopen the editor.",
        )?;
        session::write(&path, &serde_json::to_vec(next)?)
    }
}

fn validate(list: &[Script]) -> Result<()> {
    check(list.len() <= 64, "Keep up to 64 scripts per folder")?;
    let mut names = std::collections::BTreeSet::new();
    for script in list {
        let name = script.name.trim();
        let cmd = script.command.trim();
        check(
            !name.is_empty() && name.len() <= 128 && !name.chars().any(char::is_control),
            "Enter a short script name",
        )?;
        check(names.insert(name), "Choose a different script name")?;
        check(
            !cmd.is_empty() && cmd.len() <= 8192 && !cmd.contains('\0'),
            "Enter a command up to 8 KiB",
        )?;
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct Relative {
    pub target: Option<Target>,
    pub prompt: Option<i64>,
    pub parent: bool,
    pub title: String,
    pub status: String,
}

// Project and thread IDs come from the linked conversation, including children
// delegated to another worktree. A T3 record can survive without a local thread.
const FAMILY: &str = "
WITH links(id,parent,title,status) AS (
 SELECT CASE WHEN w.thread=?1 THEN w.child ELSE w.thread END, w.thread!=?1,
        w.detail,w.status FROM t3_work w
 WHERE w.kind='agent' AND (w.thread=?1 OR w.child=?1)
), family AS (
 SELECT t.id,t.project,l.parent,substr(coalesce(t.title,l.title),1,256) AS title,
        CASE WHEN l.parent THEN t.status ELSE l.status END AS status
 FROM links l LEFT JOIN threads t ON t.id=l.id
 UNION ALL
 SELECT t.id,t.project,t.id IS p.parent,t.title,t.status FROM threads p JOIN threads t
 ON (t.parent=p.id OR t.id=p.parent)
 WHERE p.id=?1 AND NOT EXISTS (SELECT 1 FROM links WHERE id=t.id)
)
SELECT *,NULL AS prompt FROM family
UNION ALL
SELECT NULL,NULL,0,substr(coalesce(nullif(d.detail,''),a.title),1,256),a.status,r.prompt
 FROM activity a JOIN reply_turns r ON r.thread=a.thread AND r.turn=substr(a.source,7,32)
 JOIN current_messages m ON m.id=r.prompt
 LEFT JOIN tool_details d ON d.activity=a.id
 WHERE a.thread=?1 AND a.kind='tool_call' AND a.source GLOB 'local:*'
 AND (a.title IN ('Agent','Task','task','spawn_agent')
      OR (a.title='Subagent' AND d.detail IN ('spawnAgent','spawn_agent')))
 AND NOT EXISTS (SELECT 1 FROM links WHERE NOT parent)
 AND NOT EXISTS (SELECT 1 FROM live_turns WHERE turn=r.turn)
ORDER BY 3 DESC,1 DESC,6 DESC LIMIT 512";

impl Store {
    /// Direct family, including imported agents without a local conversation.
    /// # Errors
    /// Returns a storage error if the family cannot be read.
    pub fn thread_family(&self, thread: i64) -> Result<Vec<Relative>> {
        let db = self.db()?;
        let mut query = db.prepare(FAMILY)?;
        let rows = query.query_map([thread], |r| {
            let id: Option<i64> = r.get(0)?;
            let project: Option<i64> = r.get(1)?;
            Ok(Relative {
                target: id.zip(project).map(|(id, project)| Target {
                    thread: Some(id),
                    project,
                    parent: None,
                }),
                prompt: r.get(5)?,
                parent: r.get(2)?,
                title: r.get(3)?,
                status: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;

    #[test]
    fn line_counts_skip_binary_and_reject_partial_or_overflowing_results() {
        assert_eq!(
            totals(b"12\t4\tfile\n-\t-\timage\n8\t0\tother\n"),
            Some(Lines {
                added: 20,
                removed: 4
            })
        );
        assert_eq!(totals(b"1\t"), None);
        assert_eq!(totals(b"18446744073709551615\t1\ta\n1\t0\tb\n"), None);
    }

    #[test]
    fn staged_and_unstaged_edits_are_counted_once() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let dir = tempfile::tempdir()?;
        let path = root.path().to_str().context("path")?;
        let store = Store::at(dir.path())?;
        let project = store.project("Counts", &[path.into()])?;
        let git = |args: &[&str]| crate::git::git(root.path(), args);
        git(&["init", "-b", "master"])?;
        let file = root.path().join("example");
        std::fs::write(&file, "one\ntwo\n")?;
        git(&["add", "example"])?;
        let commit = |message| {
            git(&[
                "-c",
                "user.name=ParkerrDev",
                "-c",
                "user.email=114211845+ParkerrDev@users.noreply.github.com",
                "commit",
                "-m",
                message,
            ])
        };
        commit("initial")?;
        let initial = store.checkout_comparison(project, path, false)?;
        assert_eq!(initial.base, "HEAD");
        assert_eq!(initial.lines, Lines::default());
        git(&["branch", "tracked"])?;
        git(&["branch", "--set-upstream-to=tracked"])?;
        std::fs::write(&file, "one\nthree\n")?;
        git(&["add", "example"])?;
        std::fs::write(&file, "one\nfour\nfive\n")?;
        assert_eq!(
            store.checkout_lines(project, path, false)?,
            Lines {
                added: 2,
                removed: 1
            }
        );
        commit("staged")?;
        let diff = store.checkout_comparison(project, path, false)?;
        assert_eq!(diff.base, "tracked");
        assert_eq!(
            diff.lines,
            Lines {
                added: 2,
                removed: 1
            }
        );
        let review = store.review_checkout(project, path, false)?;
        assert!(
            review.contains("Changes vs tracked")
                && review.contains("-two")
                && review.contains("+five")
        );
        Ok(())
    }

    #[test]
    fn only_local_saved_commands_follow_the_exact_checkout() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let dir = tempfile::tempdir()?;
        let path = root.path().to_str().context("path")?;
        let store = Store::at(dir.path())?;
        let project = store.project("Shortcuts", &[path.into()])?;
        let scripts = [Script {
            name: "Test".into(),
            command: "cargo test".into(),
        }];
        std::fs::write(
            root.path().join("scripts.json"),
            serde_json::to_vec(&scripts)?,
        )?;
        assert_eq!(store.project_scripts(project, path)?, Vec::<Script>::new());
        store.save_scripts(project, path, &[], &scripts)?;
        assert_eq!(store.project_scripts(project, path)?, scripts);
        assert!(store.save_scripts(project, path, &[], &[]).is_err());
        assert!(store.project_scripts(project, ".").is_err());
        store.save_scripts(project, path, &scripts, &[])?;
        assert_eq!(store.project_scripts(project, path)?, Vec::<Script>::new());
        Ok(())
    }

    #[test]
    fn agent_calls_link_to_the_original_turn_and_skip_waits() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::at(dir.path())?;
        let thread = store.thread(1, "Codex", None)?;
        let db = store.writer()?;
        db.execute(
            "INSERT INTO messages(thread,role,body) VALUES(?,'user','review')",
            [thread],
        )?;
        let prompt = db.last_insert_rowid();
        let turn = "1234567890abcdef1234567890abcdef";
        db.execute(
            "INSERT INTO reply_turns(thread,turn,prompt) VALUES(?,?,?)",
            rusqlite::params![thread, turn, prompt],
        )?;
        for (i, name) in ["Agent", "Subagent"].iter().enumerate() {
            db.execute(
                "INSERT INTO activity(thread,source,kind,status,title,updated)
            VALUES(?,?,'tool_call','completed',?,'now')",
                rusqlite::params![thread, format!("local:{turn}:{i}"), name],
            )?;
        }
        let family = store.thread_family(thread)?;
        assert_eq!(family.len(), 1);
        assert_eq!(family.first().and_then(|a| a.prompt), Some(prompt));
        Ok(())
    }

    #[test]
    fn imported_and_local_family_links_are_not_counted_twice() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::at(dir.path())?;
        let parent = store.thread(1, "Codex", None)?;
        let child = store.thread(1, "Codex", Some(parent))?;
        let other = store.thread(1, "Codex", Some(parent))?;
        store.writer()?.execute("INSERT INTO t3_work(thread,source,kind,status,detail,child)
            VALUES(?1,'abc','agent','completed','build',?2),(?1,'def','agent','running','review',NULL)",
            [parent,child])?;
        let family = store.thread_family(parent)?;
        assert_eq!(family.len(), 3);
        assert!(
            family
                .iter()
                .any(|a| a.target.is_none() && a.status == "running")
        );
        assert!(
            family
                .iter()
                .any(|a| a.target.and_then(|t| t.thread) == Some(other) && !a.parent)
        );
        let back = store.thread_family(child)?;
        assert_eq!(back.len(), 1);
        assert!(
            back.first()
                .is_some_and(|a| a.parent && a.target.and_then(|t| t.thread) == Some(parent))
        );
        Ok(())
    }
}
