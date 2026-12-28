//! The pull requests `#` offers: the project's latest ones, and what GitHub
//! finds for a number or a word that is not among them.
use super::{Item, What, items::ranked};
use crate::{Event, Studio, worker};
use omarchycode::{github::forge, suggest};
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

/// How long the list is used before it is read again.
const FRESH: Duration = Duration::from_secs(60);
const SHOWN: usize = 12;
/// Pull requests kept for one project.
const HELD: usize = 400;

/// What came back from GitHub.
#[derive(Debug)]
pub struct Pulled {
    project: i64,
    /// What was looked for. Nothing means the latest ones.
    query: String,
    found: Result<Answer, String>,
}

#[derive(Debug)]
struct Answer {
    /// The project's repository, when it has one.
    repo: Option<String>,
    rows: Vec<forge::Item>,
}

#[derive(Default)]
pub struct Pulls {
    project: Option<i64>,
    repo: Option<String>,
    rows: Vec<forge::Item>,
    failed: bool,
    at: Option<Instant>,
    asking: bool,
    /// What was looked for on GitHub since the list was read.
    looked: BTreeSet<String>,
}

fn scope(project: i64, text: &str) -> forge::Scope {
    forge::Scope {
        text: text.to_owned(),
        standing: forge::Standing::All,
        order: forge::Order::Updated,
        project: Some(project),
        ..forge::Scope::new(forge::Kind::Pull)
    }
}

/// Reads the latest ones, those a word names, or the one with a number.
fn read(
    store: &omarchycode::Store,
    project: i64,
    repo: Option<&str>,
    query: &str,
) -> Result<Answer, String> {
    if let (Some(repo), Ok(number)) = (repo, query.parse::<u64>()) {
        // A number nobody used is no failure.
        let found = store.forge_report(forge::Kind::Pull, repo, number).ok();
        return Ok(Answer {
            repo: Some(repo.to_owned()),
            rows: found.map(|report| report.item).into_iter().collect(),
        });
    }
    let board = store
        .forge_board(&scope(project, query), None)
        .map_err(|e| e.to_string())?;
    let source = board.sources.iter().find(|s| s.project == project);
    Ok(Answer {
        repo: source.map(|s| s.repo.clone()),
        rows: board.rows,
    })
}

impl Studio {
    /// A pull request of this project that was read lately.
    pub fn known_pull(&self, url: &str) -> Option<&forge::Item> {
        self.suggest.pulls.rows.iter().find(|p| p.url == url)
    }

    pub fn read_pulls(&mut self) {
        let project = self.active.target.project;
        let pulls = &self.suggest.pulls;
        let fresh = pulls.project == Some(project) && pulls.at.is_some_and(|t| t.elapsed() < FRESH);
        if !fresh {
            self.ask_pulls(String::new());
        }
    }

    fn ask_pulls(&mut self, query: String) {
        if self.suggest.pulls.asking || !self.library_ui.interactive {
            return;
        }
        let Some(worker) = &self.worker else { return };
        let project = self.active.target.project;
        let repo = self.suggest.pulls.repo.clone();
        let asked = worker.task(move |store| {
            let found = read(store, project, repo.as_deref(), &query);
            let pulled = Pulled {
                project,
                query,
                found,
            };
            Event::Suggest(worker::Found::Pulls(Box::new(pulled)))
        });
        self.suggest.pulls.asking = asked.is_ok();
    }

    /// One question at a time: the next goes out once an answer came, so
    /// typing a word asks for its end and not for every letter.
    pub(super) fn look_for_pulls(&mut self, query: &str) {
        self.read_pulls();
        let pulls = &self.suggest.pulls;
        let query = query.trim().to_lowercase();
        let here = pulls.project == Some(self.active.target.project);
        if query.is_empty() || !here || pulls.repo.is_none() || pulls.looked.contains(&query) {
            return;
        }
        let known = |number: u64| pulls.rows.iter().any(|p| p.number == number);
        if !query.parse().is_ok_and(known) {
            self.ask_pulls(query);
        }
    }

    pub(super) fn accept_pulls(&mut self, pulled: Pulled) {
        let pulls = &mut self.suggest.pulls;
        pulls.asking = false;
        let latest = pulled.query.is_empty();
        if latest {
            *pulls = Pulls {
                project: Some(pulled.project),
                at: Some(Instant::now()),
                ..Pulls::default()
            };
        } else if pulls.project != Some(pulled.project) {
            return;
        } else {
            pulls.looked.insert(pulled.query);
        }
        match pulled.found {
            Ok(answer) => {
                pulls.repo = answer.repo;
                for row in answer.rows {
                    if pulls.rows.len() < HELD && pulls.rows.iter().all(|p| p.url != row.url) {
                        pulls.rows.push(row);
                    }
                }
            }
            Err(_) => pulls.failed = latest,
        }
    }

    /// Whether an answer is still on its way for what was typed.
    pub(super) const fn finding_pulls(&self) -> bool {
        self.suggest.pulls.asking
    }

    pub(super) fn no_pulls(&self, query: &str) -> String {
        let pulls = &self.suggest.pulls;
        if pulls.failed {
            "Pull requests could not be read for this project.".into()
        } else if pulls.repo.is_none() {
            "Pull requests are not available for this project.".into()
        } else if query.is_empty() {
            "No pull requests found in this repository.".into()
        } else {
            format!("No pull request matches {query}.")
        }
    }

    /// The thread's own pull request comes first, then the best match, then
    /// the latest.
    pub(super) fn pull_rows(&self, query: &str) -> Vec<Item> {
        let pulls = &self.suggest.pulls;
        if pulls.project != Some(self.active.target.project) {
            return Vec::new();
        }
        let thread = self.active.target.thread.and_then(|id| self.thread(id));
        let linked = thread.and_then(|t| t.pull.as_deref());
        let found = pulls
            .rows
            .iter()
            .filter_map(|p| {
                let words = format!("{} {}", p.title, p.head);
                let score = suggest::pull(p.number, &words, query)?;
                let newest = i64::MAX.saturating_sub(p.updated);
                let other = u8::from(linked != Some(p.url.as_str()));
                let row = Item {
                    id: format!("pull:{}", p.url),
                    label: format!("#{}", p.number),
                    detail: p.title.clone(),
                    what: What::Pull(p.url.clone(), p.phase),
                };
                Some((u32::from(other), format!("{score:010}{newest:020}"), row))
            })
            .collect();
        ranked(found, SHOWN)
    }
}
