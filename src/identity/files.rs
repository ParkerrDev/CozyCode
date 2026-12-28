use super::{Binding, Details, Scope, Subject};
use crate::{Result, check, folder, project_icon, rpc::invalid};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::path::{Component, Path};

const META: u64 = 256 * 1024;

impl Scope {
    pub(super) fn register(&mut self, db: &Connection) -> Result<()> {
        // Older imports may not have recorded their filesystem identity yet.
        for path in self.project.roots.iter().take(33) {
            if folder::recorded(db, self.project.id, path)?.is_none()
                && folder::verify(path).is_ok()
            {
                folder::verify_root(db, self.project.id, path)?;
            }
        }
        if matches!(self.key, Subject::Project(_))
            && let Some(root) = self.project.roots.first()
        {
            self.anchor = folder::recorded(db, self.project.id, root)?;
            check(
                self.anchor.is_some(),
                "The primary project folder is unavailable",
            )?;
        }
        Ok(())
    }
}

/// Keep explicit files with their original checkout even when the thread
/// moves to Chats. Folder and project name sources follow the conversation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Link {
    project: i64,
    identity: String,
    path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Source {
    Folder,
    Project,
    File(Link),
}

pub(super) struct Picture {
    root: String,
    relative: String,
    identity: String,
}

fn relative(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .take(66)
            .enumerate()
            .all(|(i, part)| i < 64 && matches!(part, Component::Normal(_) | Component::CurDir))
}

impl Link {
    pub(super) fn new(db: &Connection, scope: &Scope, path: &str) -> Result<Self> {
        check(
            path.len() <= 4096 && !path.chars().any(char::is_control),
            "Invalid file path",
        )?;
        let path = Path::new(path);
        let (root, tail) = if path.is_absolute() {
            scope
                .project
                .roots
                .iter()
                .enumerate()
                .filter_map(|(i, root)| Some((i, path.strip_prefix(root).ok()?)))
                .min_by_key(|(_, tail)| tail.as_os_str().len())
                .ok_or_else(|| invalid("Choose a file inside a project folder"))?
        } else {
            (scope.selected, path)
        };
        check(relative(tail), "Use a path inside the project")?;
        let directory = scope
            .project
            .roots
            .get(root)
            .ok_or_else(|| invalid("Missing folder"))?;
        let identity = folder::recorded(db, scope.project.id, directory)?
            .ok_or_else(|| invalid("Project folder is unavailable"))?;
        Ok(Self {
            project: scope.project.id,
            identity,
            path: tail.to_string_lossy().into_owned(),
        })
    }

    fn path(&self, db: &Connection) -> Option<String> {
        let root = self.locate(db)?.root;
        Some(Path::new(&root).join(&self.path).to_str()?.to_owned())
    }

    fn locate(&self, db: &Connection) -> Option<Picture> {
        if !relative(Path::new(&self.path)) {
            return None;
        }
        // An imported project can list both the original and current path
        // of one checkout. Prefer a verified live root over a stale alias.
        let mut query = db
            .prepare(
                "SELECT f.path FROM folder_identities f JOIN projects p ON f.project=p.id
            WHERE p.id=? AND f.identity=? AND coalesce(p.source,'') NOT GLOB 'away:*'
            AND (f.path IN (SELECT value FROM json_each(p.roots))
            OR EXISTS(SELECT 1 FROM loose_folders l WHERE l.project=p.id AND l.path=f.path))
            ORDER BY f.path LIMIT 33",
            )
            .ok()?;
        let roots = query
            .query_map(rusqlite::params![self.project, self.identity], |r| r.get(0))
            .ok()?;
        let mut first = None;
        for root in roots.take(33) {
            let file = Picture {
                root: root.ok()?,
                relative: self.path.clone(),
                identity: self.identity.clone(),
            };
            if file.checked().is_some() {
                return Some(file);
            }
            first.get_or_insert(file);
        }
        // Keep a missing link visible for repair. Reads recheck its identity.
        first
    }

    fn document(&self, db: &Connection, scope: &Scope) -> Option<(String, Option<Link>)> {
        let file = self.locate(db)?;
        let bytes = project_icon::read(file.checked()?, Path::new(&self.path), META)?;
        let json: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
        let title = match scope.key {
            Subject::Project(_) => json.get("name"),
            Subject::Thread(_) => json.get("title").or_else(|| json.get("name")),
        }?
        .as_str()?
        .trim();
        scope.validate(title).ok()?;
        let icon = json
            .get("icon")
            .and_then(serde_json::Value::as_str)
            .filter(|s| relative(Path::new(s)))
            .map(|p| Self {
                path: p.to_owned(),
                ..self.clone()
            });
        Some((title.to_owned(), icon))
    }
}

impl Picture {
    fn checked(&self) -> Option<&Path> {
        let root = Path::new(&self.root);
        folder::verify(&self.root).ok()?;
        folder::mark::same(&self.identity, &folder::mark::of(&root.metadata().ok()?))
            .then_some(root)
    }

    pub(super) fn read(&self) -> Option<Vec<u8>> {
        let file = Path::new(&self.relative);
        match file.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "png" | "svg" | "ico" | "icns" | "jpg" | "jpeg" | "webp" | "gif" => {
                project_icon::picture(self.checked()?, file)
            }
            _ => None,
        }
    }
}

impl Source {
    pub(super) fn new(db: &Connection, scope: &Scope, source: &str) -> Result<Self> {
        match source {
            "project" if matches!(scope.key, Subject::Thread(_)) => Ok(Self::Project),
            "folder" => Ok(Self::Folder),
            file => Ok(Self::File(Link::new(db, scope, file)?)),
        }
    }

    fn describe(&self, db: &Connection) -> Option<String> {
        match self {
            Self::Project => Some("project".to_owned()),
            Self::Folder => Some("folder".to_owned()),
            Self::File(file) => file.path(db),
        }
    }

    fn value(&self, db: &Connection, scope: &Scope) -> Option<(String, Option<Link>)> {
        match self {
            Self::File(file) => file.document(db, scope),
            _ if scope.scratch => None,
            Self::Folder => {
                let path = Path::new(scope.project.roots.get(scope.selected)?);
                Some((path.file_name()?.to_str()?.to_owned(), None))
            }
            Self::Project => Some((scope.project.name.clone(), None)),
        }
    }
}

impl Binding {
    pub(super) fn resolve(&self, db: &Connection, scope: &Scope) -> (Details, Option<String>) {
        let value = self
            .from
            .as_ref()
            .and_then(|source| source.value(db, scope))
            .filter(|(name, _)| scope.validate(name).is_ok());
        let icon = self.icon.as_ref().or_else(|| value.as_ref()?.1.as_ref());
        let unavailable = self.from.is_some() && value.is_none();
        let picture = icon.and_then(|v| v.locate(db));
        let info = Details {
            from: self.from.as_ref().and_then(|v| v.describe(db)),
            warning: unavailable.then(|| "Name source unavailable. Kept the last name.".to_owned()),
            icon: picture.as_ref().and_then(|p| {
                Path::new(&p.root)
                    .join(&p.relative)
                    .to_str()
                    .map(str::to_owned)
            }),
            picture,
        };
        (info, value.map(|(name, _)| name))
    }
}
