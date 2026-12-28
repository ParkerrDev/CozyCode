//! Build a local inventory. Only a thread's relevant choices go to the model.
use super::{
    Placement, Proposal,
    catalog::{mentioned, short},
};
use crate::{
    Project, Result, Store,
    alerts::{origin_repo, repository},
    git::git,
};
use rusqlite::Connection;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

pub(super) fn origin(root: &Path) -> Option<String> {
    if !root.join(".git").exists() {
        return None;
    }
    let remote = git(root, &["remote", "get-url", "origin"]).ok()?;
    let repo = origin_repo(&remote)?;
    repository(repo).ok()?;
    Some(repo.to_owned())
}

// A local project need not have a remote or even Git. Require a build
// manifest, and check it again before registering the selected folder.
pub(super) fn standalone(path: &Path) -> bool {
    !path.join(".git").exists()
        && [
            "Cargo.toml",
            "package.json",
            "pyproject.toml",
            "go.mod",
            "Package.swift",
            "CMakeLists.txt",
            "build.gradle",
            "build.gradle.kts",
        ]
        .iter()
        .any(|file| {
            path.join(file)
                .symlink_metadata()
                .is_ok_and(|m| m.is_file())
        })
}

fn checkout(path: &Path) -> Option<Placement> {
    let name = path.file_name()?.to_str()?;
    if name.starts_with('.')
        || !super::valid(name, 100)
        || name.len() > 128
        || !(path.join(".git").is_dir() || standalone(path))
        || path.canonicalize().ok()? != path
    {
        return None;
    }
    let repo = origin(path);
    if repo.is_none()
        && path
            .parent()
            .is_some_and(|dir| dir.ends_with(".t3/scratch"))
    {
        return None;
    }
    let project = Project {
        id: 0,
        name: name.into(),
        roots: vec![path.to_str()?.into()],
    };
    let mut place = Placement::from_project(project, repo);
    place.standalone = place.repo.is_none() && standalone(path);
    place.identity = Some(crate::folder::mark::of(&fs::metadata(path).ok()?));
    Some(place)
}

fn parents(all: &[Project]) -> BTreeSet<PathBuf> {
    let mut dirs = BTreeSet::new();
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return dirs;
    };
    for part in [
        "",
        "Dev",
        "Dev/GitHub",
        "GitHub",
        "Projects",
        "Developer",
        "Code",
        "Work",
        "src",
        ".t3/projects",
        ".t3/scratch",
    ] {
        dirs.insert(home.join(part));
    }
    for root in all.iter().flat_map(|p| &p.roots) {
        let path = Path::new(root);
        if let Some(parent) = path.parent().filter(|p| p.parent().is_some()) {
            dirs.insert(parent.to_owned());
        }
        if path.parent().is_some() && !path.join(".git").exists() {
            dirs.insert(path.to_owned());
        }
    }
    dirs
}

fn local(all: &[Project]) -> Vec<Placement> {
    let roots: BTreeSet<_> = all
        .iter()
        .flat_map(|p| p.roots.iter().map(Path::new))
        .collect();
    let dirs = parents(all);
    let mut paths = BTreeSet::new();
    for dir in dirs.iter().take(128) {
        let walk = walkdir::WalkDir::new(dir)
            .min_depth(1)
            .max_depth(2)
            .follow_root_links(false)
            .into_iter()
            .filter_entry(|e| {
                e.file_type().is_dir()
                    && e.file_name().to_str().is_some_and(|name| {
                        !name.starts_with('.')
                            && !matches!(name, "node_modules" | "target" | "build" | "vendor")
                    })
            });
        for entry in walk.take(4096).flatten() {
            let path = entry.path();
            if !roots.contains(path)
                && (path.join(".git").is_dir()
                    || (path
                        .parent()
                        .is_some_and(|parent| !parent.join(".git").exists())
                        && standalone(path)))
            {
                paths.insert(path.to_owned());
            }
        }
    }
    paths
        .iter()
        .take(1024)
        .filter_map(|path| checkout(path))
        .collect()
}

pub(super) fn discover<'a>(
    store: &Store,
    all: &[Project],
    known: impl Iterator<Item = &'a Placement>,
    repos: &[String],
) -> Vec<Placement> {
    let mut seen: BTreeSet<_> = known
        .filter_map(|p| p.repo.as_ref().map(|r| r.to_ascii_lowercase()))
        .collect();
    let mut places = local(all);
    // Multiple checkouts can have the same origin. Choose between them only
    // after matching the paths in this particular conversation.
    seen.extend(
        places
            .iter()
            .filter_map(|p| p.repo.as_ref().map(|r| r.to_ascii_lowercase())),
    );
    for repo in repos {
        let Ok(key) = repository(repo) else { continue };
        if !seen.insert(key) {
            continue;
        }
        let Some(name) = short(repo) else { continue };
        let path = store.directory().join("repositories").join(repo);
        if path.exists() {
            if let Some(place) = checkout(&path)
                && place
                    .repo
                    .as_ref()
                    .is_some_and(|s| s.eq_ignore_ascii_case(repo))
            {
                places.push(place);
            }
            continue;
        }
        let Some(root) = path.to_str() else { continue };
        let project = Project {
            id: 0,
            name: name.into(),
            roots: vec![root.into()],
        };
        places.push(Placement::from_project(project, Some(repo.clone())));
    }
    places
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Choice {
    pub place: Placement,
    pub evidence: &'static str,
    score: u8,
}

// Keep links and paths in the local matcher. A result can identify a repo
// even when the person started with "build me an app" or "continue".
struct Evidence {
    subject: String,
    history: String,
    outcome: String,
    phrases: BTreeSet<String>,
    terms: BTreeSet<String>,
    goal: String,
}

fn key(text: &str) -> String {
    text.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn phrases(text: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for line in text.split(['\n', ',', ';', '!', '?', '/', ':']) {
        let words: Vec<_> = line.split_whitespace().take(256).map(key).collect();
        for (at, _) in words.iter().enumerate() {
            let mut part = String::new();
            for word in words.iter().skip(at).take(5) {
                part.push_str(word);
                if part.len() >= 4 {
                    names.insert(part.clone());
                }
            }
        }
    }
    names
}

fn terms(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|v| {
            v.len() >= 5
                && !matches!(
                    *v,
                    "about"
                        | "their"
                        | "these"
                        | "using"
                        | "which"
                        | "would"
                        | "could"
                        | "please"
                        | "there"
                        | "should"
                        | "github"
                        | "project"
                        | "build"
                        | "agent"
                        | "agents"
                        | "files"
                        | "https"
                        | "other"
                        | "omarchy"
                )
        })
        .take(1024)
        .map(str::to_owned)
        .collect()
}

impl Evidence {
    fn read(db: &Connection, p: &Proposal) -> Result<Self> {
        let mut subject = format!(
            "{}\n{}\n{}\n{}",
            p.before, p.previous, p.title, p.context.latest
        );
        let goal: String = db.query_row(
            "SELECT coalesce((SELECT substr(wanted,1,1024) FROM goals WHERE thread=?),'')",
            [p.id],
            |r| r.get(0),
        )?;
        subject.push('\n');
        subject.push_str(&goal);
        let mut history = String::new();
        let mut outcome = String::new();
        let mut links =
            db.prepare("SELECT url FROM github_links WHERE thread=? ORDER BY rowid DESC LIMIT 32")?;
        for url in links.query_map([p.id], |r| r.get::<_, String>(0))? {
            history.push_str(&url?);
            history.push('\n');
        }
        let mut query = db.prepare(
            "SELECT role,substr(body,1,3072) || CASE WHEN length(body)>3072 THEN substr(body,-1024) ELSE '' END
             FROM current_messages WHERE thread=?1 AND role IN ('user','assistant')
             AND (id IN (SELECT id FROM current_messages WHERE thread=?1 AND role IN ('user','assistant') ORDER BY id LIMIT 8)
             OR id IN (SELECT id FROM current_messages WHERE thread=?1 AND role IN ('user','assistant') ORDER BY id DESC LIMIT 32)
             OR id IN (SELECT id FROM current_messages WHERE thread=?1 AND role IN ('user','assistant')
               AND instr(body,'/')
               ORDER BY id DESC LIMIT 48))
             ORDER BY id DESC LIMIT 88")?;
        let rows = query.query_map([p.id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (role, body) = row?;
            if role == "assistant" && outcome.is_empty() {
                outcome = body.to_lowercase();
            }
            if role == "user" && subject.len() < 8192 {
                subject.push('\n');
                subject.push_str(&body);
            }
            history.push('\n');
            history.push_str(&body);
        }
        let subject = subject.to_lowercase();
        let phrases = phrases(&subject);
        let terms = terms(&subject);
        Ok(Self {
            subject,
            history: history.to_lowercase(),
            outcome,
            phrases,
            terms,
            goal: goal.to_lowercase(),
        })
    }

    fn checkout_path(&self, root: &str) -> bool {
        if mentioned(&self.history, root) {
            return true;
        }
        let Some(home) = std::env::var_os("HOME") else {
            return false;
        };
        Path::new(root)
            .strip_prefix(home)
            .is_ok_and(|part| mentioned(&self.history, &format!("~/{}", part.display())))
    }

    fn generic(&self, p: &Placement) -> bool {
        // A GitHub profile name occurs in every URL under that account.
        if p.repo
            .as_deref()
            .and_then(|r| r.split_once('/'))
            .is_some_and(|(owner, repo)| owner.eq_ignore_ascii_case(repo))
        {
            return true;
        }
        let word = p.name.to_lowercase();
        matches!(
            word.as_str(),
            "resume"
                | "keep"
                | "work"
                | "notes"
                | "test"
                | "setup"
                | "build"
                | "docs"
                | "code"
                | "project"
                | "help"
                | "tools"
        ) && ![format!("`{word}`"), format!("${word}"), format!("/{word}/")]
            .iter()
            .any(|token| self.history.contains(token))
    }

    fn score(
        &self,
        p: &Placement,
        about: Option<&str>,
        folder: Option<&str>,
    ) -> Option<(u8, &'static str)> {
        let linked = p
            .repo
            .as_ref()
            .is_some_and(|repo| mentioned(&self.history, repo) || mentioned(&self.subject, repo));
        let path = p.roots.iter().any(|root| self.checkout_path(root));
        let imported =
            folder.is_some_and(|dir| p.roots.iter().any(|r| Path::new(r).starts_with(dir)));
        let named = mentioned(&self.goal, &p.name) || mentioned(&self.outcome, &p.name);
        if path && (linked || imported || named) {
            return Some((9, "checkout path confirmed by conversation"));
        }
        if linked && named {
            return Some((8, "linked repository named in goal or last reply"));
        }
        if imported {
            return Some((7, "checkout in original thread folder"));
        }
        if linked {
            return Some((6, "repository link"));
        }
        if path {
            return Some((6, "checkout path"));
        }
        let by_name = self.by_name(p);
        if by_name.is_some_and(|(score, _)| score >= 3) {
            return by_name;
        }
        if let Some(text) = about {
            let words = terms(&text.to_lowercase());
            if words.intersection(&self.terms).take(2).count() == 2 {
                return Some((2, "matches repository description"));
            }
        }
        by_name
    }

    fn by_name(&self, p: &Placement) -> Option<(u8, &'static str)> {
        if self.generic(p) {
            return None;
        }
        if mentioned(&self.goal, &p.name) {
            return Some((5, "named in goal"));
        }
        if p.name.len() >= 5 && mentioned(&self.outcome, &p.name) {
            return Some((5, "named in last reply"));
        }
        for name in [&p.name, &p.before] {
            if mentioned(&self.subject, name) {
                return Some((4, "thread name or request"));
            }
            let normalized = key(name);
            if self.phrases.contains(&normalized) {
                return Some((3, "matching words"));
            }
            if let Some(base) = normalized.strip_suffix("mcp")
                && base.len() >= 5
                && self.phrases.contains(base)
            {
                return Some((2, "tool name"));
            }
            if name.len() >= 5 && mentioned(&self.history, name) {
                return Some((1, "mentioned in conversation"));
            }
        }
        None
    }
}

pub(super) fn choices<'a>(
    db: &Connection,
    p: &Proposal,
    options: impl Iterator<Item = &'a Placement>,
    folder: Option<&str>,
    about: &BTreeMap<String, String>,
) -> Result<Vec<Choice>> {
    let evidence = Evidence::read(db, p)?;
    let mut choices: Vec<_> = options
        .filter_map(|place| {
            let description = place
                .repo
                .as_ref()
                .and_then(|r| about.get(&r.to_ascii_lowercase()));
            let (score, reason) = evidence.score(place, description.map(String::as_str), folder)?;
            let mut place = place.clone();
            place.after_turn = p.context.running;
            place.previous_folder = folder.map(str::to_owned);
            Some(Choice {
                place,
                score,
                evidence: reason,
            })
        })
        .collect();
    rank(&mut choices, &evidence);
    Ok(choices)
}

fn rank(choices: &mut Vec<Choice>, evidence: &Evidence) {
    // A reference to /work/app/src also matches /work. A containing
    // directory alone is no reason to choose it over the actual checkout.
    let paths: Vec<_> = choices
        .iter()
        .filter(|c| c.score >= 6)
        .flat_map(|c| c.place.roots.iter())
        .filter(|root| evidence.checkout_path(root))
        .map(PathBuf::from)
        .collect();
    choices.retain(|c| {
        c.evidence != "checkout path"
            || c.place.roots.iter().any(|root| {
                evidence.checkout_path(root)
                    && !paths
                        .iter()
                        .any(|path| path != Path::new(root) && path.starts_with(root))
            })
    });
    choices.sort_by_key(|c| std::cmp::Reverse(c.score));
    let mut seen = BTreeSet::new();
    choices.retain(|c| {
        c.place
            .repo
            .as_ref()
            .is_none_or(|r| seen.insert(r.to_ascii_lowercase()))
    });
    choices.truncate(8);
}

pub(super) fn automatic(choices: &[Choice]) -> Option<Placement> {
    let first = choices.first()?;
    let strong = first.score >= 6
        && choices
            .get(1)
            .is_none_or(|c| c.score < 6 || (first.score >= 8 && c.score < first.score));
    let unique = choices.len() == 1
        && (3..=5).contains(&first.score)
        && (first.place.id != 0 || first.place.name.len() >= 5);
    (strong || unique).then(|| first.place.clone())
}
