//! Resolve names locally. Only relevant names and excerpts leave this device.
use super::{
    Proposal, clean,
    discovery::{self, Choice},
};
use crate::{Project, Result, Store, check, github::forge::repos};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placement {
    pub id: i64,
    pub before: String,
    pub name: String,
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) original_repo: Option<String>,
    pub(super) roots: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) identity: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) created: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub after_turn: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) standalone: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) previous_folder: Option<String>,
}

impl Placement {
    pub(super) fn from_project(project: Project, repo: Option<String>) -> Self {
        let name = repo
            .as_deref()
            .and_then(short)
            .unwrap_or(&project.name)
            .to_owned();
        Self {
            id: project.id,
            before: project.name,
            roots: project.roots,
            original_repo: None,
            previous_folder: None,
            identity: None,
            created: false,
            after_turn: false,
            standalone: false,
            name,
            repo,
        }
    }

    pub(super) fn save(&self, db: &Connection, undo: bool) -> Result<()> {
        let (old, new) = if undo {
            (&self.name, &self.before)
        } else {
            (&self.before, &self.name)
        };
        let n = db.execute(
            "UPDATE projects SET name=? WHERE id=? AND name=? AND json(roots)=?",
            params![new, self.id, old, serde_json::to_string(&self.roots)?],
        )?;
        check(n == 1, "Project changed. Refresh the organization preview")
    }

    #[must_use]
    pub fn new_folder(&self) -> Option<&str> {
        (self.id == 0)
            .then(|| self.roots.first().map(String::as_str))
            .flatten()
    }

    /// Only preview a local destination if it is still the same checkout.
    #[must_use]
    pub fn preview_icon(&self) -> Option<Vec<u8>> {
        let expected = self.identity.as_deref()?;
        let path = self.new_folder()?;
        crate::folder::verify(path).ok()?;
        let mark = crate::folder::mark::of(&std::fs::metadata(path).ok()?);
        if !crate::folder::mark::same(expected, &mark) {
            return None;
        }
        crate::project_icon::find(path)
    }

    #[must_use]
    pub fn needs_clone(&self) -> bool {
        self.id == 0 && self.identity.is_none()
    }
}

pub(super) fn short(repo: &str) -> Option<&str> {
    repo.split_once('/')
        .map(|(_, name)| name)
        .filter(|n| super::valid(n, 100))
}

pub(super) fn mentioned(words: &str, name: &str) -> bool {
    if name.len() < 3 {
        return false;
    }
    words
        .match_indices(&name.to_lowercase())
        .any(|(at, word)| whole(words, at, word.len()))
}

fn whole(words: &str, at: usize, len: usize) -> bool {
    let boundary = |ch: char| !ch.is_alphanumeric() && !matches!(ch, '_' | '-');
    words
        .get(..at)
        .and_then(|v| v.chars().next_back())
        .is_none_or(boundary)
        && words
            .get(at.saturating_add(len)..)
            .and_then(|v| v.chars().next())
            .is_none_or(boundary)
}

// An imported folder or source archive may have no Git origin. Match the
// README locally and require a unique inventory entry or an explicit link.
fn readme_repo(store: &Store, project: &Project, repos: &[String]) -> Option<String> {
    use std::{io::Read, path::Path};
    let [root] = project.roots.as_slice() else {
        return None;
    };
    if repos.is_empty() {
        return None;
    }
    store.verify_directory(project.id, root).ok()?;
    let path = Path::new(root).join("README.md");
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(32_768)
        .read_to_end(&mut bytes)
        .ok()?;
    from_readme(&String::from_utf8_lossy(&bytes), repos)
}

fn from_readme(readme: &str, repos: &[String]) -> Option<String> {
    let heading = readme.lines().find_map(|s| s.trim().strip_prefix("# "))?;
    let key = |s: &str| {
        s.chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_lowercase())
            .collect::<String>()
    };
    let name = key(heading);
    if name.len() < 3 {
        return None;
    }
    let lower = readme.to_lowercase();
    let matches: Vec<_> = repos
        .iter()
        .filter(|r| short(r).is_some_and(|n| key(n) == name))
        .collect();
    let mut linked = matches.iter().filter(|repo| {
        let url = format!("https://github.com/{}", repo.to_lowercase());
        lower.match_indices(&url).any(|(at, _)| {
            lower
                .get(at.saturating_add(url.len())..)
                .and_then(|v| v.chars().next())
                .is_none_or(|ch| matches!(ch, '/' | ')' | '>' | '#' | '?') || ch.is_whitespace())
        })
    });
    match (linked.next(), linked.next(), matches.as_slice()) {
        (Some(repo), None, _) | (None, None, [repo]) => Some((*repo).clone()),
        _ => None,
    }
}

pub(super) struct Catalog {
    projects: BTreeMap<i64, Placement>,
    loose: BTreeSet<i64>,
    additions: Vec<Placement>,
    about: BTreeMap<String, String>,
    pub offline: bool,
}

impl Catalog {
    pub fn load(store: &Store, github: bool) -> Result<Self> {
        let all = store.snapshot()?.projects;
        let loose = store.loose_projects(&all);
        let inventory = github.then(repos::inventory).transpose();
        let offline = inventory.is_err();
        let inventory = inventory.ok().flatten().unwrap_or_default();
        let repositories: Vec<_> = inventory.keys().cloned().collect();
        let about = inventory
            .into_iter()
            .map(|(name, body)| (name.to_ascii_lowercase(), body))
            .collect();
        let mut projects = BTreeMap::new();
        for project in all.iter().filter(|p| !loose.contains(&p.id)) {
            let origin = store.github_display_repo(project.id, None).ok();
            let repo = origin.and_then(|old| {
                repositories
                    .iter()
                    .find(|r| r.eq_ignore_ascii_case(&old))
                    .cloned()
                    .or_else(|| {
                        (!repositories.is_empty())
                            .then(|| repos::canonical(&old))
                            .flatten()
                    })
                    .or(Some(old))
            });
            let repo = repo.or_else(|| readme_repo(store, project, &repositories));
            projects.insert(project.id, Placement::from_project(project.clone(), repo));
        }
        let additions = if loose.is_empty() {
            Vec::new()
        } else {
            discovery::discover(store, &all, projects.values(), &repositories)
        };
        Ok(Self {
            projects,
            loose,
            additions,
            about,
            offline,
        })
    }

    // Resolve redirects only for matching local checkouts. An old origin can
    // point at a project already in the sidebar under its new name.
    fn resolve(&self, choices: &mut Vec<Choice>, cache: &mut BTreeMap<String, Option<String>>) {
        let mut seen = BTreeSet::new();
        choices.retain_mut(|choice| {
            let place = &mut choice.place;
            let Some(old) = &place.repo else { return true };
            let key = old.to_ascii_lowercase();
            if place.id == 0
                && !self.about.is_empty()
                && !self.about.contains_key(&key)
                && (cache.len() < 16 || cache.contains_key(&key))
                && let Some(repo) = cache.entry(key).or_insert_with(|| repos::canonical(old))
                && self.about.contains_key(&repo.to_ascii_lowercase())
                && let Some(name) = short(repo)
            {
                place.original_repo = place.repo.replace(repo.clone());
                place.name = name.to_owned();
            }
            let Some(repo) = &place.repo else { return true };
            if !seen.insert(repo.to_ascii_lowercase()) {
                return false;
            }
            if place.id == 0
                && let Some(known) = self.projects.values().find(|p| {
                    p.repo
                        .as_ref()
                        .is_some_and(|r| r.eq_ignore_ascii_case(repo))
                })
            {
                let folder = place.previous_folder.take();
                let running = place.after_turn;
                place.clone_from(known);
                place.previous_folder = folder;
                place.after_turn = running;
            }
            true
        });
    }

    pub fn enrich(&self, db: &Connection, plan: &mut Vec<Proposal>) -> Result<()> {
        let mut redirects = BTreeMap::new();
        let mut lookup = db.prepare(
            "SELECT coalesce((SELECT substr(body,1,512) FROM current_messages
            WHERE thread=t.id AND role='user' ORDER BY id DESC LIMIT 1),''),
            parent IS NULL AND NOT EXISTS(SELECT 1 FROM threads WHERE parent=t.id),
            (SELECT path FROM thread_folders WHERE thread=t.id), status='running'
            FROM threads t WHERE id=?",
        )?;
        for p in &mut *plan {
            let (latest, independent, folder, running): (String, bool, Option<String>, bool) =
                lookup.query_row([p.id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            p.context.running = running;
            let movable = independent
                && match folder.as_deref() {
                    None => true,
                    Some(path) => {
                        crate::scratch::loose(path) && crate::scratch::brought(db, p.project, path)?
                    }
                };
            p.context.latest = clean(&latest, 120);
            if !self.loose.contains(&p.project) {
                p.placement = self.projects.get(&p.project).cloned();
            } else if movable {
                let options = self.projects.values().chain(&self.additions);
                p.context.choices =
                    discovery::choices(db, p, options, folder.as_deref(), &self.about)?;
                self.resolve(&mut p.context.choices, &mut redirects);
                p.placement = discovery::automatic(&p.context.choices);
            }
        }
        plan.retain(|p| !p.context.running || !p.context.choices.is_empty());
        Ok(())
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Context {
    pub latest: String,
    pub(super) running: bool,
    pub(super) choices: Vec<Choice>,
}

fn canonical_title(title: &str, old: &str, new: &str) -> String {
    let mut out = String::new();
    let mut start = 0;
    for (at, word) in title.match_indices(old) {
        let end = at.saturating_add(word.len());
        if whole(title, at, word.len()) {
            out.push_str(title.get(start..at).unwrap_or_default());
            out.push_str(new);
            start = end;
        }
    }
    out.push_str(title.get(start..).unwrap_or_default());
    out.chars()
        .take(60)
        .collect::<String>()
        .trim_end()
        .to_owned()
}

pub(super) fn finish(plan: &mut Vec<Proposal>) {
    plan.retain(|p| !p.context.running || p.placement.is_some());
    let mut used = BTreeSet::new();
    for p in &mut *plan {
        if let Some(v) = &p.placement
            && v.before != v.name
            && v.before.len() >= 3
        {
            p.title = canonical_title(&p.title, &v.before, &v.name);
        }
        let project = p.placement.as_ref().map_or((p.project, None), |v| {
            (v.id, v.new_folder().map(str::to_owned))
        });
        if !used.insert((project.clone(), p.title.to_lowercase())) {
            p.title = format!("{} #{}", clean(&p.title, 58), p.id);
            used.insert((project, p.title.to_lowercase()));
        }
    }
    plan.retain(changed);
}

pub(super) fn changed(p: &Proposal) -> bool {
    p.before != p.title
        || p.previous != p.group
        || p.placement
            .as_ref()
            .is_some_and(|v| v.id != p.project || v.name != v.before)
}

pub(super) fn projects(db: &Connection, plan: &[Proposal], undo: bool) -> Result<()> {
    let mut done = BTreeSet::new();
    for place in plan.iter().filter_map(|p| p.placement.as_ref()) {
        if done.insert(place.id) {
            place.save(db, undo)?;
        }
    }
    Ok(())
}

// Use the same turn boundary as a manual sidebar move. Undo can cancel the
// pending request without touching the folder or session of a live agent.
fn defer(db: &Connection, p: &Proposal, place: &Placement, undo: bool) -> Result<bool> {
    if !place.after_turn {
        return Ok(false);
    }
    if undo {
        return Ok(db.execute(
            "DELETE FROM thread_moves WHERE thread=? AND project=?",
            params![p.id, place.id],
        )? == 1);
    }
    let running: bool = db.query_row(
        "SELECT status='running' FROM threads WHERE id=?",
        [p.id],
        |r| r.get(0),
    )?;
    if !running {
        return Ok(false);
    }
    let n = db.execute(
        "INSERT INTO thread_moves(thread,project)
         SELECT id,?2 FROM threads WHERE id=?1 AND project=?3 AND parent IS NULL
         AND coalesce(source,'') NOT GLOB 'away:*'
         AND NOT EXISTS(SELECT 1 FROM threads WHERE parent=?1)
         AND (SELECT path FROM thread_folders WHERE thread=?1) IS ?4
         AND (?4 IS NULL OR EXISTS(SELECT 1 FROM loose_folders WHERE project=?3 AND path=?4))",
        params![p.id, place.id, p.project, place.previous_folder],
    )?;
    check(
        n == 1,
        "Conversation changed. Review its project before moving",
    )?;
    Ok(true)
}

pub(super) fn relocate(db: &Connection, p: &Proposal, undo: bool) -> Result<()> {
    let Some(place) = p.placement.as_ref().filter(|v| v.id != p.project) else {
        return Ok(());
    };
    if defer(db, p, place, undo)? {
        return Ok(());
    }
    let (from, to) = if undo {
        (place.id, p.project)
    } else {
        (p.project, place.id)
    };
    if let Some(path) = &place.previous_folder {
        check(
            crate::scratch::loose(path) && crate::scratch::brought(db, p.project, path)?,
            "The imported folder changed. Review this move again",
        )?;
        if !undo {
            check(
                db.execute(
                    "DELETE FROM thread_folders WHERE thread=? AND path=?",
                    params![p.id, path],
                )? == 1,
                "The thread folder changed. Review this move again",
            )?;
        }
    }
    let changed = db.execute(
        "UPDATE threads SET project=? WHERE id=? AND project=? AND parent IS NULL
        AND status!='running' AND coalesce(source,'') NOT GLOB 'away:*'
        AND NOT EXISTS(SELECT 1 FROM threads WHERE parent=?2)
        AND NOT EXISTS(SELECT 1 FROM thread_moves WHERE thread=?2)
        AND NOT EXISTS(SELECT 1 FROM thread_folders WHERE thread=?2)",
        params![to, p.id, from],
    )?;
    check(
        changed == 1,
        "Conversation changed. Review its project before moving",
    )?;
    if undo && let Some(path) = &place.previous_folder {
        crate::scratch::bring(db, (p.id, p.project), path)?;
    }
    db.execute("DELETE FROM bs_sessions WHERE thread=?", [p.id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_art_is_local_and_bound_to_the_discovered_checkout() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?.join("Bird");
        std::fs::create_dir(&root)?;
        std::fs::write(root.join("Bird.svg"), "logo")?;
        let mut place = Placement::from_project(
            Project {
                id: 0,
                name: "Bird".into(),
                roots: vec![root.display().to_string()],
            },
            None,
        );
        assert_eq!(place.preview_icon(), None);
        place.identity = Some(crate::folder::mark::of(&root.metadata()?));
        assert_eq!(place.preview_icon().as_deref(), Some(b"logo".as_slice()));
        std::fs::rename(&root, dir.path().join("saved"))?;
        std::fs::create_dir(&root)?;
        std::fs::write(root.join("Bird.svg"), "replacement")?;
        assert_eq!(place.preview_icon(), None);
        Ok(())
    }

    #[test]
    fn a_readme_title_can_identify_a_renamed_checkout_without_an_origin() {
        let mut repos = vec!["owner/NewProject".to_owned()];
        let page = "![logo](icon.png)\n\n# New Project\n";
        assert_eq!(from_readme(page, &repos), repos.first().cloned());
        repos.push("other/NewProject".into());
        assert_eq!(from_readme(page, &repos), None);
        assert_eq!(
            from_readme(
                &format!("{page}[app](https://github.com/owner/NewProject/releases)"),
                &repos
            ),
            repos.first().cloned()
        );
        assert_eq!(
            canonical_title("OldTool and OldToolkit", "OldTool", "NewProject"),
            "NewProject and OldToolkit"
        );
    }
}
