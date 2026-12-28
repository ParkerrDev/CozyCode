//! What `@` offers, in T3 Code's order: threads, computers, models, projects,
//! then the files and folders of the working folder.
use super::{Item, What};
use crate::Studio;
use omarchycode::suggest::{self, Kind, ModelNames, Trigger};

const PATHS: usize = 80;
const NAMED: usize = 5;

fn named(label: &str, id: String, detail: String, what: What) -> Item {
    Item {
        id,
        label: label.to_owned(),
        detail,
        what,
    }
}

/// Best first, ties by name.
pub(super) fn ranked<T>(mut rows: Vec<(u32, String, T)>, most: usize) -> Vec<T> {
    rows.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    let rows = rows.into_iter().map(|(_, _, row)| row);
    rows.take(most).collect()
}

impl Studio {
    pub(super) fn suggestions(&self, trigger: &Trigger) -> Vec<Item> {
        match trigger.kind {
            Kind::Path => self.path_rows(&trigger.query),
            Kind::Slash => self.slash_rows(trigger),
            Kind::Skill => self.skill_rows(trigger, self.expands(trigger)),
            Kind::Pull => self.pull_rows(&trigger.query),
        }
    }

    /// Whether a skill's words take the place of its name.
    pub(super) fn expands(&self, trigger: &Trigger) -> bool {
        let rest = self.active.draft.text.get(trigger.start..);
        rest.is_some_and(|rest| rest.starts_with(':'))
    }

    fn path_rows(&self, query: &str) -> Vec<Item> {
        let plain = query.trim().to_lowercase();
        let mut rows = Vec::new();
        // A bare `@` picks files.
        if !plain.is_empty() {
            rows.extend(self.threads_named(&plain));
            rows.extend(self.machines_named(&plain));
            rows.extend(self.models_named(&plain));
            rows.extend(self.projects_named(&plain));
        }
        rows.extend(self.files_named(query));
        rows
    }

    fn files_named(&self, query: &str) -> Vec<Item> {
        if self.suggest.root.as_deref() != self.working_folder() {
            return Vec::new();
        }
        let entries = self.suggest.entries.iter();
        let found = entries
            .filter_map(|entry| {
                let score = suggest::entry(&entry.path, query)?;
                Some((score, entry.path.clone(), entry))
            })
            .collect();
        ranked(found, PATHS)
            .into_iter()
            .map(|entry| {
                let (folder, name) = entry.path.rsplit_once('/').unwrap_or(("", &entry.path));
                named(
                    name,
                    format!("path:{}", entry.path),
                    folder.to_owned(),
                    What::Path(entry.path.clone(), entry.folder),
                )
            })
            .collect()
    }

    /// Other threads. Of side chats only this thread's own are offered.
    fn threads_named(&self, query: &str) -> Vec<Item> {
        if self.data.workspace.is_none() {
            return Vec::new();
        }
        let here = self.active.target.thread;
        let threads = self.data.overview.threads.iter();
        let found = threads
            .enumerate()
            .filter(|(_, t)| Some(t.id) != here && (t.parent.is_none() || t.parent == here))
            .filter(|(_, t)| self.facts(t.id).is_none_or(|f| f.archived.is_none()))
            .filter_map(|(recent, t)| {
                let title = self.display_title(t);
                let score = suggest::skill(title, "", "", query)?;
                let detail = if t.parent.is_some() {
                    "Side chat".to_owned()
                } else if let Some(origin) = self.origin(t.id) {
                    format!("Thread on {}", self.computer_name(&origin.device))
                } else {
                    "Thread".to_owned()
                };
                let row = named(
                    title,
                    format!("thread:{}", t.id),
                    detail,
                    What::Thread(t.id),
                );
                Some((score, format!("{recent:010}"), row))
            })
            .collect();
        ranked(found, NAMED)
    }

    fn machines_named(&self, query: &str) -> Vec<Item> {
        let known = self.devices.computers.list.iter();
        known
            .filter(|m| m.name.to_lowercase().contains(query))
            .map(|m| {
                named(
                    &m.name,
                    format!("machine:{}", m.id),
                    "Machine".into(),
                    What::Machine(m.name.clone()),
                )
            })
            .collect()
    }

    /// Current models of the accounts that are signed in.
    fn models_named(&self, query: &str) -> Vec<Item> {
        let all: Vec<_> = self
            .preset_models()
            .into_iter()
            .filter(|m| !m.legacy && !m.id.is_empty())
            .map(|m| {
                let name = self.model_name(&m.provider, &m.id);
                let short = self.short_model(&m.provider, &m.id);
                let maker = m.id.split_once('/').map_or("", |(maker, _)| maker);
                let agent = crate::statistics::provider_label(self.agent_of(&m.provider));
                let names: ModelNames = [
                    name,
                    short,
                    maker.to_owned(),
                    agent,
                    m.provider.clone(),
                    m.id.clone(),
                ];
                (names, m)
            })
            .collect();
        let names: Vec<ModelNames> = all.iter().map(|(names, _)| names.clone()).collect();
        suggest::models(&names, query)
            .into_iter()
            .filter_map(|at| all.get(at))
            .map(|([_, short, maker, _, account, id], _)| {
                let detail = if maker.is_empty() { account } else { maker };
                named(
                    short,
                    format!("model:{account}:{id}"),
                    detail.clone(),
                    What::Mention(account.clone(), id.clone()),
                )
            })
            .collect()
    }

    fn projects_named(&self, query: &str) -> Vec<Item> {
        let mut exact = Vec::new();
        let mut partial = Vec::new();
        for project in self.data.overview.projects.iter().take(512) {
            let Some(root) = project.roots.first() else {
                continue;
            };
            let name = project.name.to_lowercase();
            let folder = root.rsplit('/').next().unwrap_or(root).to_lowercase();
            let list = if name == query || folder == query {
                &mut exact
            } else if name.contains(query) || folder.contains(query) {
                &mut partial
            } else {
                continue;
            };
            list.push(named(
                &project.name,
                format!("project:{}", project.id),
                root.clone(),
                What::Path(root.clone(), true),
            ));
        }
        exact.append(&mut partial);
        exact.truncate(NAMED);
        exact
    }
}
