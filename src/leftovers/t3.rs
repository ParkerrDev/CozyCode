//! T3 can own a checkout even when its history was never imported here.
use crate::{Result, Source, check};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(super) struct Folders {
    roots: BTreeSet<PathBuf>,
    running: BTreeSet<PathBuf>,
}

impl Folders {
    pub fn current() -> Self {
        std::env::var_os("HOME").map_or_else(Self::default, |home| Self::at(Path::new(&home)))
    }

    pub fn at(home: &Path) -> Self {
        let path = Source::T3.location(home);
        if matches!(path.try_exists(), Ok(false)) {
            return Self::default();
        }
        // If the other app is upgrading, leave its tree alone.
        Self::read(&path).unwrap_or_else(|_| Self {
            running: BTreeSet::from([home.join(".t3")]),
            ..Self::default()
        })
    }

    fn read(path: &Path) -> Result<Self> {
        let db = crate::history::open_t3(path)?;
        let mut read = db.prepare(
            "SELECT workspace_root,0 FROM projection_projects WHERE deleted_at IS NULL
             UNION ALL
             SELECT coalesce(nullif(json_extract(t.payload_json,'$.worktreePath'),''),p.workspace_root),
                EXISTS(SELECT 1 FROM orchestration_v2_projection_runs r WHERE r.thread_id=t.thread_id
                  AND r.status IN ('queued','preparing','starting','running','waiting'))
             FROM orchestration_v2_projection_threads t JOIN projection_projects p USING(project_id)
             WHERE t.deleted_at IS NULL AND p.deleted_at IS NULL LIMIT 100001",
        )?;
        let mut found = Self::default();
        let mut rows = read.query([])?;
        for n in 0..=100_000 {
            let Some(row) = rows.next()? else { break };
            check(n < 100_000, "Too many T3 folders to check")?;
            let path = PathBuf::from(row.get::<_, String>(0)?);
            if path.is_absolute() {
                if row.get::<_, bool>(1)? {
                    found.running.insert(path.clone());
                }
                found.roots.insert(path);
            }
        }
        Ok(found)
    }

    pub fn holds(&self, path: &Path) -> bool {
        self.roots
            .range(path.to_owned()..)
            .next()
            .is_some_and(|root| root.starts_with(path))
            || self
                .running
                .iter()
                .any(|root| path.starts_with(root) || root.starts_with(path))
    }
}
