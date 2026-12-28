//! Follow the opened directory itself. A symlink, a reused path or a similar
//! repository name is never sufficient evidence to change a working directory.
use super::{Catalog, Scope, Subject};
use crate::{
    Project, Result, Store, check,
    folder::{self, mark},
    rpc::invalid,
};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs::File, os::unix::fs::MetadataExt, path::Path};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Move {
    project: i64,
    old: String,
    new: String,
    identity: String,
}

fn basename(path: &str) -> Option<&str> {
    Path::new(path).file_name()?.to_str()
}

impl Move {
    fn check(&self, db: &Connection, scope: &Scope) -> Result<()> {
        check(
            !scope.scratch
                && scope.project.roots.contains(&self.old)
                && !scope.project.roots.contains(&self.new),
            "Select an existing project root to relocate",
        )?;
        folder::verify(&self.new)?;
        let recorded = folder::recorded(db, self.project, &self.old)?;
        let current = mark::of(&std::fs::metadata(&self.new)?);
        check(
            recorded.as_ref() == Some(&self.identity) && current == self.identity,
            "The new path does not identify the original folder",
        )?;
        check(
            !std::fs::symlink_metadata(&self.old)
                .is_ok_and(|m| m.is_dir() && mark::of(&m) == current),
            "The project folder is still in its original place",
        )
    }

    fn busy(&self, db: &Connection) -> Result<bool> {
        Ok(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM threads WHERE project=? AND status='running')",
            [self.project],
            |r| r.get(0),
        )?)
    }

    fn apply(&self, store: &Store, db: &Connection, catalog: &Catalog) -> Result<bool> {
        let scope = Scope::read(store, db, Subject::Project(self.project))?
            .ok_or_else(|| invalid("Unknown project"))?;
        self.check(db, &scope)?;
        if self.busy(db)? {
            return Ok(false);
        }
        let mut roots = scope.project.roots.clone();
        let primary = roots.first() == Some(&self.old);
        let path = roots
            .iter_mut()
            .find(|p| **p == self.old)
            .ok_or_else(|| invalid("The checkout changed"))?;
        path.clone_from(&self.new);
        let mut name = scope.name.as_str();
        if primary {
            db.execute(
                "INSERT OR IGNORE INTO import_roots(project,path)
                SELECT id,? FROM projects WHERE id=? AND source IS NOT NULL",
                params![self.old, self.project],
            )?;
            if basename(&self.old) == Some(name)
                && catalog
                    .projects
                    .get(&self.project)
                    .is_none_or(|b| b.from.is_none())
                && let Some(next) = basename(&self.new).filter(|s| scope.validate(s).is_ok())
            {
                name = next;
            }
        }
        self.repoint(db)?;
        db.execute(
            "UPDATE projects SET name=?, roots=? WHERE id=?",
            params![name, serde_json::to_string(&roots)?, self.project],
        )?;
        Ok(true)
    }

    fn repoint(&self, db: &Connection) -> Result<()> {
        for sql in [
            "UPDATE folder_identities SET path=?3 WHERE project=?1 AND path=?2",
            "UPDATE thread_folders SET path=?3 WHERE path=?2 AND thread IN
                (SELECT id FROM threads WHERE project=?1)",
            "UPDATE loose_folders SET path=?3 WHERE project=?1 AND path=?2",
        ] {
            db.execute(sql, params![self.project, self.old, self.new])?;
        }
        db.execute(
            "DELETE FROM bs_sessions WHERE thread IN (SELECT id FROM threads WHERE project=?)",
            [self.project],
        )?;
        for sql in [
            "UPDATE name_formats SET root=?3 WHERE project=?1 AND root=?2 AND identity=?4",
            "UPDATE recovery_roots SET root=?3 WHERE project=?1 AND root=?2 AND identity=?4",
            "UPDATE recovery_files SET root=?3 WHERE root=?2 AND identity=?4 AND prompt IN
                (SELECT prompt FROM recovery_turns WHERE project=?1)",
        ] {
            db.execute(
                sql,
                params![self.project, self.old, self.new, self.identity],
            )?;
        }
        Ok(())
    }
}

impl Store {
    /// Reconnect a physically moved folder, including a secondary checkout.
    /// False means the desktop will finish when the project's turns end.
    /// # Errors
    /// Requires the original recorded directory, at its new canonical path.
    pub fn relocate_folder(&self, project: i64, old: &str, new: &str) -> Result<bool> {
        self.write(|db| {
            let identity = folder::recorded(db, project, old)?
                .ok_or_else(|| invalid("No recorded identity for this folder"))?;
            let request = Move {
                project,
                old: old.to_owned(),
                new: new.to_owned(),
                identity,
            };
            let mut catalog = Catalog::read(self.directory())?;
            let done = request.apply(self, db, &catalog)?;
            if !done && catalog.moves.contains(&request) {
                return Ok(false);
            }
            let was = catalog.moves.len();
            catalog
                .moves
                .retain(|item| item.project != project || item.old != old);
            if !done {
                catalog.moves.push(request);
            }
            if !done || was != catalog.moves.len() {
                catalog.save(self.directory())?;
            }
            Ok(done)
        })
    }

    fn finish_moves(&self) -> Result<bool> {
        let waiting = Catalog::read(self.directory())?;
        if waiting.moves.is_empty() {
            return Ok(false);
        }
        let mut changed = false;
        let db = self.db()?;
        for item in waiting.moves.iter().take(256) {
            if item.busy(&db)? {
                continue;
            }
            changed |= self
                .write(|db| {
                    let mut current = Catalog::read(self.directory())?;
                    if !current.moves.contains(item) {
                        return Ok(false);
                    }
                    let known = folder::recorded(db, item.project, &item.old)?;
                    let valid = known.as_ref() == Some(&item.identity);
                    if valid && !item.apply(self, db, &current)? {
                        return Ok(false);
                    }
                    current.moves.retain(|v| v != item);
                    current.save(self.directory())?;
                    Ok(valid)
                })
                .unwrap_or(false);
        }
        Ok(changed)
    }
}

#[cfg(target_os = "linux")]
fn location(file: &File) -> Option<String> {
    use std::os::fd::AsRawFd;
    std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))
        .ok()?
        .into_os_string()
        .into_string()
        .ok()
}

#[cfg(target_os = "macos")]
fn location(file: &File) -> Option<String> {
    rustix::fs::getpath(file).ok()?.into_string().ok()
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn location(_: &File) -> Option<String> {
    None
}

/// A rename while the app was closed can be found without a disk crawl.
/// Never guess on filesystems that cannot distinguish reused inodes.
fn sibling(old: &str, identity: &str) -> Option<String> {
    let parent = Path::new(old).parent()?;
    if !identity.contains(" born ") || Path::new(old).try_exists().ok()? {
        return None;
    }
    let mut found = None;
    for (i, item) in parent.read_dir().ok()?.take(1025).enumerate() {
        if i == 1024 {
            return None;
        }
        let Ok(item) = item else { continue };
        if item.file_type().is_ok_and(|t| t.is_dir())
            && item.metadata().is_ok_and(|m| mark::of(&m) == identity)
        {
            if found.is_some() {
                return None;
            }
            found = Some(item.path().into_os_string().into_string().ok()?);
        }
    }
    found
}

/// Bounded directory handles kept by the desktop's background icon worker.
#[derive(Debug, Default)]
pub struct Folders {
    open: BTreeMap<(i64, String), File>,
}

impl Folders {
    fn registered(
        store: &Store,
        db: &Connection,
        project: i64,
        root: &str,
    ) -> Result<Option<String>> {
        if let Some(mark) = folder::recorded(db, project, root)? {
            return Ok(Some(mark));
        }
        let local: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id=? AND coalesce(source,'') NOT GLOB 'away:*')",
            [project], |r| r.get(0),
        )?;
        if !local || folder::verify(root).is_err() || store.verify_directory(project, root).is_err()
        {
            return Ok(None);
        }
        folder::recorded(db, project, root)
    }

    fn open(root: &str) -> Option<File> {
        use rustix::fs::{Mode, OFlags};
        let flags = OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::RDONLY;
        Some(File::from(
            rustix::fs::open(root, flags, Mode::empty()).ok()?,
        ))
    }

    /// Refresh moved paths without taking a writer lock on an ordinary poll.
    /// # Errors
    /// Returns workspace errors. Unavailable or busy roots can be retried.
    pub fn refresh(&mut self, store: &Store, projects: &[Project]) -> Result<bool> {
        let mut changed = store.finish_moves()?;
        let db = store.db()?;
        let mut next = BTreeMap::new();
        let roots = projects
            .iter()
            .filter(|p| !store.is_scratch(p))
            .flat_map(|p| p.roots.iter().map(|root| (p.id, root)));
        for (project, root) in roots.take(256) {
            let key = (project, root.clone());
            let Some(identity) = Self::registered(store, &db, project, root)? else {
                continue;
            };
            let file = self.open.remove(&key);
            let path = file.as_ref().and_then(location);
            let moved = path.or_else(|| sibling(root, &identity));
            if let Some(new) = moved.filter(|p| p != root)
                && let Some(now) = std::fs::metadata(&new)
                    .ok()
                    .filter(|m| mark::of(m) == identity)
                && file.as_ref().is_none_or(|f| {
                    f.metadata()
                        .is_ok_and(|m| m.dev() == now.dev() && m.ino() == now.ino())
                })
            {
                match store.relocate_folder(project, root, &new) {
                    Ok(true) => changed = true,
                    _ => {
                        if let Some(handle) = file {
                            next.insert(key, handle);
                        }
                    }
                }
                continue;
            }
            if let Some(file) = file.or_else(|| Self::open(root))
                && file
                    .metadata()
                    .is_ok_and(|m| m.is_dir() && mark::same(&mark::of(&m), &identity))
            {
                next.insert(key, file);
            }
        }
        self.open = next;
        Ok(changed)
    }
}
