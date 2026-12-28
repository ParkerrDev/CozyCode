//! Check linked artwork off the UI thread. Keep only content hashes here so
//! an unchanged image never needs another trip through the desktop decoder.
use super::{Folders, Identities, Subject};
use crate::{Project, Result, Store, folder, project_icon};
use rusqlite::Connection;
use std::{collections::BTreeMap, path::Path};

const ROUND: usize = 64;
const HELD: usize = 512;

#[derive(Default, Debug)]
pub struct Gallery {
    folders: Folders,
    hashes: BTreeMap<Subject, blake3::Hash>,
    cursor: usize,
}

#[derive(Default, Debug)]
pub struct Updates {
    pub refresh: bool,
    pub images: BTreeMap<Subject, Option<Vec<u8>>>,
}

fn discover(db: &Connection, project: &Project) -> Option<Vec<u8>> {
    project.roots.iter().take(32).find_map(|path| {
        folder::verify(path).ok()?;
        if let Some(saved) = folder::recorded(db, project.id, path).ok()? {
            let mark = folder::mark::of(&Path::new(path).metadata().ok()?);
            if !folder::mark::same(&saved, &mark) {
                return None;
            }
        }
        project_icon::find(path)
    })
}

impl Gallery {
    /// Follow the next batch of projects and thread overrides, including
    /// files newly created since the last unsuccessful lookup.
    /// # Errors
    /// Returns workspace or settings errors. Keep the previous images then.
    pub fn refresh(&mut self, store: &Store, projects: &[Project]) -> Result<Updates> {
        let moved = self.folders.refresh(store, projects)?;
        let links = store.refresh_identities()?;
        let mut out = Updates {
            refresh: moved || links.changed,
            ..Updates::default()
        };
        // Wait for the new snapshot before looking for fallback art. An
        // unrelated directory may already have taken the old path.
        if moved {
            return Ok(out);
        }
        let mut wanted = BTreeMap::new();
        for project in projects.iter().filter(|p| !store.is_scratch(p)).take(HELD) {
            wanted.insert(Subject::Project(project.id), Some(project));
        }
        for (&key, _) in links
            .entries
            .iter()
            .filter(|(_, link)| link.icon.is_some())
            .take(HELD)
        {
            if let Subject::Thread(_) = key {
                wanted.insert(key, None);
            }
        }
        self.hashes.retain(|key, _| {
            let keep = wanted.contains_key(key);
            if !keep {
                out.images.insert(*key, None);
            }
            keep
        });
        if self.cursor >= wanted.len() {
            self.cursor = 0;
        }
        let db = store.db()?;
        let mut bytes = 0usize;
        for (key, project) in wanted.into_iter().skip(self.cursor).take(ROUND) {
            self.cursor = self.cursor.saturating_add(1);
            let image = Self::image(&db, &links, key, project);
            if let Some(data) = &image {
                let hash = blake3::hash(data);
                if self.hashes.insert(key, hash) == Some(hash) {
                    continue;
                }
                bytes = bytes.saturating_add(data.len());
            } else if self.hashes.remove(&key).is_none() {
                continue;
            }
            out.images.insert(key, image);
            if bytes >= 16 * 1024 * 1024 {
                break;
            }
        }
        Ok(out)
    }

    fn image(
        db: &Connection,
        links: &Identities,
        key: Subject,
        project: Option<&Project>,
    ) -> Option<Vec<u8>> {
        links
            .entries
            .get(&key)
            .and_then(super::Details::picture)
            .or_else(|| discover(db, project?))
    }
}
