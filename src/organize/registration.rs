//! Materialize only reviewed destinations. Network work never holds a DB lock.
use super::{Placement, Proposal, discovery};
use crate::{Result, Store, check, folder, rpc::invalid};
use rusqlite::{Connection, OptionalExtension, params};
use std::{collections::BTreeMap, fs, path::Path};

fn fetch(store: &Store, place: &Placement, root: &Path) -> Result<()> {
    let repo = place
        .repo
        .as_deref()
        .ok_or_else(|| invalid("Missing repository"))?;
    crate::alerts::repository(repo)?;
    let base = store.directory().join("repositories");
    check(base.join(repo) == root, "Unexpected clone destination")?;
    let parent = root
        .parent()
        .ok_or_else(|| invalid("Missing parent folder"))?;
    for path in [&*base, parent] {
        if !path.exists() {
            fs::create_dir(path)?;
        }
        check(path.canonicalize()? == path, "Repository folder moved")?;
    }
    if !root.exists() {
        let url = format!("https://github.com/{repo}.git");
        let temp = tempfile::tempdir_in(parent)?;
        crate::git::clone(temp.path(), &url)?;
        check(!root.exists(), "Clone destination already in use")?;
        fs::rename(temp.path(), root)?;
    }
    Ok(())
}

fn prepare_one(store: &Store, place: &Placement, path: &str) -> Result<String> {
    let root = Path::new(path);
    if place.needs_clone() {
        fetch(store, place, root)?;
    }
    folder::verify(path)?;
    let mark = folder::mark::of(&fs::metadata(root)?);
    let project = if place.standalone {
        place.repo.is_none() && discovery::standalone(root)
    } else {
        root.join(".git").is_dir()
    };
    check(
        place
            .identity
            .as_ref()
            .is_none_or(|id| folder::mark::same(id, &mark))
            && project
            && discovery::origin(root).map(|s| s.to_ascii_lowercase())
                == place
                    .original_repo
                    .as_ref()
                    .or(place.repo.as_ref())
                    .map(|s| s.to_ascii_lowercase()),
        "Checkout changed. Refresh the organization preview",
    )?;
    Ok(mark)
}

pub(super) fn prepare(store: &Store, plan: &mut [Proposal]) -> Result<()> {
    let db = store.db()?;
    let mut current = db.prepare(
        "SELECT 1 FROM threads t LEFT JOIN thread_groups g ON g.thread=t.id
        WHERE t.id=? AND t.project=? AND t.title=? AND coalesce(g.name,'')=?
        AND (t.status!='running' OR ?5)
        AND NOT EXISTS(SELECT 1 FROM thread_moves WHERE thread=t.id)",
    )?;
    for p in &*plan {
        check(
            super::valid(&p.title, 80) && super::valid(&p.group, 32),
            "Invalid suggested label",
        )?;
        check(
            current.exists(params![
                p.id,
                p.project,
                p.before,
                p.previous,
                p.after_turn()
            ])?,
            "Conversation changed or busy. Refresh before organizing",
        )?;
    }
    let mut prepared = BTreeMap::new();
    for place in plan
        .iter_mut()
        .filter_map(|p| p.placement.as_mut())
        .filter(|v| v.id == 0)
    {
        let [path] = place.roots.as_slice() else {
            return Err(invalid("Choose one folder"));
        };
        let key = (path.clone(), place.repo.clone(), place.identity.clone());
        let identity = if let Some(mark) = prepared.get(&key) {
            String::clone(mark)
        } else {
            let mark = prepare_one(store, place, path)?;
            prepared.insert(key, mark.clone());
            mark
        };
        place.identity = Some(identity);
    }
    Ok(())
}

pub(super) fn existing(db: &Connection, place: &Placement) -> Result<Option<i64>> {
    let Some(path) = place.new_folder() else {
        return Ok(None);
    };
    let known = db
        .query_row(
            "SELECT id,name,roots FROM projects WHERE EXISTS
        (SELECT 1 FROM json_each(roots) WHERE value=?) ORDER BY id LIMIT 1",
            [path],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?;
    let Some((id, name, roots)) = known else {
        return Ok(None);
    };
    check(
        name == place.name && serde_json::from_str::<Vec<String>>(&roots)? == place.roots,
        "Project changed. Refresh the organization preview",
    )?;
    Ok(Some(id))
}

pub(super) fn register(db: &Connection, plan: &mut [Proposal]) -> Result<()> {
    let mut created = std::collections::BTreeSet::new();
    for place in plan
        .iter_mut()
        .filter_map(|p| p.placement.as_mut())
        .filter(|v| v.id == 0)
    {
        let [path] = place.roots.as_slice() else {
            return Err(invalid("Choose one folder"));
        };
        let now = folder::mark::of(&fs::metadata(path)?);
        check(
            place
                .identity
                .as_ref()
                .is_some_and(|id| folder::mark::same(id, &now)),
            "Checkout changed. Refresh the organization preview",
        )?;
        let id = if let Some(id) = existing(db, place)? {
            id
        } else {
            db.execute(
                "INSERT INTO projects(name,roots) VALUES(?,?)",
                params![place.name, serde_json::to_string(&place.roots)?],
            )?;
            let id = db.last_insert_rowid();
            created.insert(id);
            id
        };
        folder::verify_root(db, id, path)?;
        place.id = id;
        place.created = created.contains(&id);
        place.before.clone_from(&place.name);
    }
    Ok(())
}

// A new project can have acquired work since Apply. Only forget an unused
// registration. Keep every checkout, including newly cloned ones, on disk.
pub(super) fn forget(db: &Connection, plan: &[Proposal]) -> Result<()> {
    for place in plan
        .iter()
        .filter_map(|p| p.placement.as_ref())
        .filter(|p| p.created)
    {
        db.execute(
            "DELETE FROM projects WHERE id=?1 AND source IS NULL
            AND NOT EXISTS(SELECT 1 FROM threads WHERE project=?1)
            AND NOT EXISTS(SELECT 1 FROM thread_moves WHERE project=?1)
            AND NOT EXISTS(SELECT 1 FROM project_drafts WHERE project=?1)
            AND NOT EXISTS(SELECT 1 FROM routines WHERE project=?1)
            AND NOT EXISTS(SELECT 1 FROM tasks WHERE project=?1)
            AND NOT EXISTS(SELECT 1 FROM agent_chat WHERE project=?1)
            AND NOT EXISTS(SELECT 1 FROM recovery_roots WHERE project=?1)
            AND NOT EXISTS(SELECT 1 FROM recovery_turns WHERE project=?1)
            AND NOT EXISTS(SELECT 1 FROM ci_repos WHERE project=?1)
            AND NOT EXISTS(SELECT 1 FROM t3_schedules WHERE project=?1)",
            [place.id],
        )?;
    }
    Ok(())
}
