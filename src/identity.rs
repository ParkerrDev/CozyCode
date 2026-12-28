//! Stable workspace IDs own the links. The conversation stays in the database.
//! Only a chosen JSON file can supply a label. It cannot select a working directory.
mod files;
mod gallery;
mod moves;
#[cfg(test)]
mod tests;

pub use gallery::{Gallery, Updates};
pub use moves::Folders;

use crate::{Project, Result, Store, check, rpc::invalid};
use files::{Link, Source};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{ErrorKind, Read, Write},
    path::Path,
};

const FILE: &str = "identities.json";
const LIMIT: u64 = 2 * 1024 * 1024;

/// Different projects can share a checkout. Different threads can share a project.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Subject {
    Project(i64),
    Thread(i64),
}

#[derive(Default)]
pub(crate) struct Change<'a> {
    pub name: Option<&'a str>,
    pub from: Option<&'a str>,
    pub icon: Option<&'a str>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Binding {
    from: Option<Source>,
    icon: Option<Link>,
    // An inline rename or Organize must win over a later filesystem event.
    last: Option<String>,
    // Deleted thread IDs are retired. Project numbers can be reused.
    anchor: Option<String>,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Catalog {
    projects: BTreeMap<i64, Binding>,
    threads: BTreeMap<i64, Binding>,
    moves: Vec<moves::Move>,
}

#[derive(Default)]
pub struct Identities {
    pub changed: bool,
    pub entries: BTreeMap<Subject, Details>,
}

#[derive(Default, Serialize)]
pub struct Details {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    #[serde(skip)]
    picture: Option<files::Picture>,
}

impl Details {
    /// Verify the root and resolve the link again each time the image is read.
    #[must_use]
    pub fn picture(&self) -> Option<Vec<u8>> {
        self.picture.as_ref()?.read()
    }
}

struct Scope {
    key: Subject,
    name: String,
    project: Project,
    selected: usize,
    anchor: Option<String>,
    scratch: bool,
}

impl Scope {
    fn read(store: &Store, db: &Connection, key: Subject) -> Result<Option<Self>> {
        let (id, title, folder) = match key {
            Subject::Project(id) => (id, None, None),
            Subject::Thread(id) => {
                let row = db
                    .query_row(
                        "SELECT coalesce(m.project,t.project),t.title,f.path FROM threads t
                     LEFT JOIN thread_moves m ON m.thread=t.id
                     LEFT JOIN thread_folders f ON f.thread=t.id AND m.thread IS NULL
                     WHERE t.id=? AND coalesce(t.source,'') NOT GLOB 'away:*'",
                        [id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, Option<String>>(2)?)),
                    )
                    .optional()?;
                let Some(row) = row else { return Ok(None) };
                row
            }
        };
        let row = db
            .query_row(
                "SELECT p.name,p.roots,i.identity FROM projects p LEFT JOIN folder_identities i
             ON i.project=p.id AND i.path=json_extract(p.roots,'$[0]')
             WHERE p.id=? AND coalesce(p.source,'') NOT GLOB 'away:*'",
                [id],
                |r| Ok((r.get(0)?, r.get::<_, String>(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((name, raw, anchor)) = row else {
            return Ok(None);
        };
        let mut project = Project {
            id,
            name,
            roots: serde_json::from_str(&raw)?,
        };
        let scratch = store.is_scratch(&project);
        let selected = match folder {
            None => 0,
            Some(path) => {
                if let Some(index) = project.roots.iter().position(|p| p == &path) {
                    index
                } else if crate::scratch::brought(db, id, &path)? {
                    project.roots.push(path);
                    project.roots.len().saturating_sub(1)
                } else {
                    return Err(invalid("Unknown thread checkout"));
                }
            }
        };
        Ok(Some(Self {
            key,
            name: title.unwrap_or_else(|| project.name.clone()),
            project,
            selected,
            scratch,
            anchor: matches!(key, Subject::Project(_))
                .then_some(anchor)
                .flatten(),
        }))
    }

    fn validate(&self, name: &str) -> Result<()> {
        let length = match self.key {
            Subject::Thread(_) => name.chars().count() <= 256,
            Subject::Project(_) => name.len() <= 128,
        };
        check(
            !name.is_empty() && !name.chars().any(char::is_control) && length,
            "Choose a short, single-line name",
        )
    }

    fn rename(&self, db: &Connection, name: &str) -> Result<()> {
        self.validate(name)?;
        let n = match self.key {
            Subject::Project(id) => db.execute(
                "UPDATE projects SET name=?1 WHERE id=?2 AND name=?3",
                params![name, id, self.name],
            )?,
            Subject::Thread(id) => db.execute(
                "UPDATE threads SET title=?1 WHERE id=?2 AND title=?3
                AND coalesce((SELECT project FROM thread_moves WHERE thread=?2),project)=?4",
                params![name, id, self.name, self.project.id],
            )?,
        };
        check(n == 1, "Name changed. Read it again")
    }
}

impl Binding {
    fn edit(&mut self, db: &Connection, scope: &Scope, change: &Change<'_>) -> Result<()> {
        check(
            change.name.is_none() || change.from.is_none(),
            "Choose a name or a name source",
        )?;
        if change.name.is_some() || change.from.is_some() {
            self.from = change
                .from
                .filter(|s| !s.is_empty())
                .map(|s| Source::new(db, scope, s))
                .transpose()?;
            self.last = self.from.as_ref().map(|_| scope.name.clone());
        }
        if let Some(path) = change.icon {
            self.icon = (!path.is_empty())
                .then(|| Link::new(db, scope, path))
                .transpose()?;
        }
        Ok(())
    }

    fn reconcile(&mut self, scope: &Scope) {
        if self.anchor != scope.anchor {
            *self = Self {
                anchor: scope.anchor.clone(),
                ..Self::default()
            };
        }
        if self.last.as_ref().is_some_and(|name| *name != scope.name) {
            self.last = None;
            self.from = None;
        }
    }
}

impl Catalog {
    fn slot(&mut self, key: Subject) -> (&mut BTreeMap<i64, Binding>, i64) {
        match key {
            Subject::Thread(id) => (&mut self.threads, id),
            Subject::Project(id) => (&mut self.projects, id),
        }
    }

    fn read(home: &Path) -> Result<Self> {
        let path = home.join(FILE);
        let meta = match path.symlink_metadata() {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            result => result?,
        };
        check(
            meta.is_file() && meta.len() <= LIMIT,
            "Invalid identity settings",
        )?;
        let mut bytes = Vec::new();
        File::open(path)?.take(LIMIT).read_to_end(&mut bytes)?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    fn save(&self, home: &Path) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(self)?;
        check(
            u64::try_from(bytes.len()).is_ok_and(|n| n <= LIMIT),
            "Too many identity settings",
        )?;
        let mut temp = tempfile::NamedTempFile::new_in(home)?;
        temp.write_all(&bytes)?;
        temp.as_file().sync_all()?;
        temp.persist(home.join(FILE)).map_err(|e| e.error)?;
        Ok(())
    }

    fn put(&mut self, key: Subject, binding: Binding) {
        let (map, id) = self.slot(key);
        if binding.icon.is_some() || binding.from.is_some() {
            map.insert(id, binding);
        } else {
            map.remove(&id);
        }
    }
}

impl Store {
    pub(crate) fn set_identity(&self, key: Subject, change: &Change<'_>) -> Result<Details> {
        self.write(|db| self.set_identity_in(db, key, change))
    }

    pub(crate) fn set_identity_in(
        &self,
        db: &Connection,
        key: Subject,
        change: &Change<'_>,
    ) -> Result<Details> {
        let mut catalog = Catalog::read(self.directory())?;
        let mut scope = Scope::read(self, db, key)?
            .ok_or_else(|| invalid("Choose a local thread or project"))?;
        check(
            !matches!(key, Subject::Project(_)) || !scope.scratch,
            "Chats has no project to edit",
        )?;
        if change.from.is_some_and(|v| !v.is_empty()) || change.icon.is_some_and(|v| !v.is_empty())
        {
            scope.register(db)?;
        }
        let before = catalog.clone();
        let (map, id) = catalog.slot(key);
        let mut binding = map.remove(&id).unwrap_or_default();
        binding.reconcile(&scope);
        binding.edit(db, &scope, change)?;
        let (details, auto) = binding.resolve(db, &scope);
        if change.from.is_some_and(|v| !v.is_empty()) {
            check(auto.is_some(), "Choose a valid name source in the project")?;
        }
        if change.icon.is_some_and(|v| !v.is_empty()) {
            check(
                details.picture().is_some(),
                "Choose an image inside a project folder (up to 2 MiB)",
            )?;
        }
        if let Some(name) = change.name.map(str::trim).or(auto.as_deref()) {
            scope.rename(db, name)?;
            if binding.from.is_some() {
                binding.last = Some(name.to_owned());
            }
        }
        catalog.put(key, binding);
        if before != catalog {
            catalog.save(self.directory())?;
        }
        Ok(details)
    }
}

impl Catalog {
    fn resolve(&mut self, store: &Store, db: &Connection, write: bool) -> Result<Identities> {
        let keys: Vec<_> = self
            .projects
            .keys()
            .copied()
            .map(Subject::Project)
            .chain(self.threads.keys().copied().map(Subject::Thread))
            .collect();
        let mut out = Identities::default();
        for key in keys.into_iter().take(16_384) {
            let (map, id) = self.slot(key);
            let Some(mut binding) = map.remove(&id) else {
                continue;
            };
            let Some(scope) = Scope::read(store, db, key)? else {
                continue;
            };
            binding.reconcile(&scope);
            if binding.from.is_none() && binding.icon.is_none() {
                continue;
            }
            let (info, name) = binding.resolve(db, &scope);
            if let Some(name) = name.filter(|s| *s != scope.name) {
                if write {
                    scope.rename(db, &name)?;
                    binding.last = Some(name);
                }
                out.changed = true;
            }
            out.entries.insert(key, info);
            self.put(key, binding);
        }
        Ok(out)
    }
}

impl Store {
    pub(crate) fn identities(&self) -> Result<Identities> {
        let mut catalog = Catalog::read(self.directory())?;
        if catalog.projects.is_empty() && catalog.threads.is_empty() {
            return Ok(Identities::default());
        }
        let mut db = self.db()?;
        let tx = db.transaction()?;
        let before = catalog.clone();
        let mut out = catalog.resolve(self, &tx, false)?;
        out.changed |= catalog != before;
        Ok(out)
    }

    /// Apply linked names with project changes first. Recheck every link
    /// under the same writer lock as inline and agent renames.
    /// # Errors
    /// Returns invalid settings or storage errors without replacing the catalog.
    pub fn refresh_identities(&self) -> Result<Identities> {
        let preview = self.identities()?;
        if !preview.changed {
            return Ok(preview);
        }
        self.write(|db| {
            let mut catalog = Catalog::read(self.directory())?;
            let out = catalog.resolve(self, db, true)?;
            catalog.save(self.directory())?;
            Ok(out)
        })
    }
}
