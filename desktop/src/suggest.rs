//! T3 Code's composer menu: `@` files, folders, projects and threads, `/`
//! commands and skills, `$` or `:` skills, `#` pull requests.
mod items;
mod next;
mod pick;
mod pulls;
mod slash;
#[cfg(test)]
mod tests;
mod view;
pub use pulls::Pulled;
pub use view::origin_badge;

use crate::{Event, Studio, Target, worker};
use omarchycode::{
    abilities::Origin,
    github::forge,
    suggest::{Kind, Trigger, detect},
};
use rune::{Key, KeyEvent, TextEdit, Tx};

/// A file or folder of the working folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    path: String,
    folder: bool,
}

/// What picking a row does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum What {
    Path(String, bool),
    Thread(i64),
    /// Another computer, by its name.
    Machine(String),
    /// A model to name in the prompt: its account and its id.
    Mention(String, String),
    /// Choose what answers here.
    Model,
    Secret,
    /// Go on until something is done.
    Goal,
    Side,
    /// The other name of a side question.
    Btw,
    Fork,
    Clear,
    Command(String),
    Skill(String, Origin),
    /// Ask for conversations to be grouped and renamed.
    Organize,
    Pull(String, forge::Phase),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    id: String,
    label: String,
    detail: String,
    what: What,
}

#[derive(Clone)]
pub enum Input {
    Accept((i64, i64, i64), String, String),
    Pick(String),
    /// Put a skill into the prompt from another page.
    Skill(String),
}

/// Everything the rows depend on. They are made again only when it changes.
#[derive(Clone, PartialEq)]
struct Basis {
    trigger: Trigger,
    provider: String,
    thread: Option<i64>,
    revision: u64,
    abilities: u64,
    models: usize,
    skills_in_slash: bool,
}

/// What a closed menu is remembered by.
const fn mark(trigger: &Trigger) -> (Kind, usize) {
    (trigger.kind, trigger.start)
}

#[derive(Default)]
pub struct State {
    next: next::Next,
    root: Option<String>,
    entries: Vec<Entry>,
    reading: bool,
    pulls: pulls::Pulls,
    basis: Option<Basis>,
    items: Vec<Item>,
    /// The row under the keyboard, by id, so a list that grows keeps it.
    at: Option<String>,
    /// The mark whose menu was closed, so typing on keeps it closed.
    closed: Option<(Kind, usize)>,
    /// The prompt as it was last looked at. Only an edit opens the menu.
    seen: Option<(u8, Target, String)>,
    /// Counts what arrived from outside.
    revision: u64,
    /// Where the composer lies: left, top, width and height.
    pub card: [f32; 4],
}

fn trigger(draft: &TextEdit) -> Option<Trigger> {
    if !draft.focused || draft.anchor != draft.focus {
        return None;
    }
    detect(&draft.text, draft.focus)
}

/// The files of a folder and the folders they stand in.
fn entries(files: Vec<String>) -> Vec<Entry> {
    let mut folders = std::collections::BTreeSet::new();
    for path in &files {
        let mut rest = path.as_str();
        for _ in 0..32 {
            let Some((folder, _)) = rest.rsplit_once('/') else {
                break;
            };
            if !folders.insert(folder.to_owned()) {
                break;
            }
            rest = folder;
        }
    }
    folders
        .into_iter()
        .map(|path| Entry { path, folder: true })
        .chain(files.into_iter().map(|path| Entry {
            path,
            folder: false,
        }))
        .collect()
}

impl Studio {
    /// The word being completed, when its menu shows.
    fn suggesting(&self) -> Option<&Trigger> {
        let basis = self.suggest.basis.as_ref()?;
        (self.panel.is_none() && self.suggest.closed != Some(mark(&basis.trigger)))
            .then_some(&basis.trigger)
    }

    /// Whether the menu lies over what stands on the composer of pane `n`.
    pub fn menu_over(&self, n: u8) -> bool {
        n == self.active.number && self.suggesting().is_some()
    }

    /// Whether the prompt was edited since it was last looked at. Another
    /// prompt in its place is no edit.
    fn edited(&mut self) -> bool {
        let pane = &self.active;
        let same = |seen: &(u8, Target, String)| seen.0 == pane.number && seen.1 == pane.target;
        match self.suggest.seen.as_mut().filter(|seen| same(seen)) {
            Some(seen) if seen.2 == pane.draft.text => false,
            Some(seen) => {
                seen.2.clone_from(&pane.draft.text);
                true
            }
            None => {
                let text = pane.draft.text.clone();
                self.suggest.seen = Some((pane.number, pane.target, text));
                false
            }
        }
    }

    #[cfg(test)]
    pub fn suggest_reading(&self) -> bool {
        self.suggest.reading
    }

    /// Files a test puts in the project of the active pane.
    #[cfg(test)]
    pub fn suggest_files(&mut self, root: &str, files: &[&str]) {
        self.suggest.root = Some(root.to_owned());
        self.suggest.entries = entries(files.iter().map(|f| (*f).to_owned()).collect());
    }

    /// Forgets the menu, because the prompt was sent or left.
    pub fn end_suggest(&mut self) {
        self.suggest.closed = None;
        self.suggest.basis = None;
        self.suggest.items.clear();
        self.suggest.at = None;
    }

    /// Closes the menu until another word asks for one.
    pub fn close_suggest(&mut self) {
        self.suggest.closed = self.suggesting().map(mark).or(self.suggest.closed);
    }

    /// Follows the word at the caret, and reads what it needs from outside.
    /// Moving the caret can only close the menu, as in T3 Code.
    pub fn sync_suggest(&mut self) {
        let edited = self.edited();
        let before = self.suggest.basis.as_ref().map(|b| mark(&b.trigger));
        let Some(trigger) =
            trigger(&self.active.draft).filter(|t| edited || before == Some(mark(t)))
        else {
            return self.end_suggest();
        };
        if self.suggest.closed.is_some_and(|at| at != mark(&trigger)) {
            self.suggest.closed = None;
        }
        match trigger.kind {
            Kind::Path => self.read_entries(before != Some(mark(&trigger))),
            Kind::Pull => self.look_for_pulls(&trigger.query),
            Kind::Slash | Kind::Skill => self.ask_abilities(&self.active.provider.clone()),
        }
        let basis = Basis {
            provider: self.active.provider.clone(),
            thread: self.active.target.thread,
            revision: self.suggest.revision,
            abilities: self.abilities.revision,
            models: self.selector.available.len(),
            skills_in_slash: self.options.now.skills_in_slash,
            trigger,
        };
        if self.suggest.basis.as_ref() == Some(&basis) {
            return;
        }
        let moved = self
            .suggest
            .basis
            .as_ref()
            .is_none_or(|b| b.trigger != basis.trigger);
        self.suggest.items = self.suggestions(&basis.trigger);
        self.suggest.basis = Some(basis);
        let kept = self.suggest.at.as_ref();
        if moved || !self.suggest.items.iter().any(|i| Some(&i.id) == kept) {
            self.suggest.at = self.suggest.items.first().map(|i| i.id.clone());
        }
    }

    /// Refresh on a new mention. A tool may have created or renamed files
    /// since the last one. Keep the previous results while reading.
    fn read_entries(&mut self, opening: bool) {
        let Some(root) = self.working_folder().map(str::to_owned) else {
            return;
        };
        if self.suggest.reading || (!opening && self.suggest.root.as_ref() == Some(&root)) {
            return;
        }
        let Some(worker) = &self.worker else { return };
        let folder = root.clone();
        let asked = worker.task(move |_| {
            let files = omarchycode::folder_files(std::path::Path::new(&folder));
            Event::Suggest(worker::Found::Files(
                folder,
                files.map(entries).map_err(|e| e.to_string()),
            ))
        });
        self.suggest.reading = asked.is_ok();
    }

    pub fn accept_suggest(&mut self, found: worker::Found) {
        match found {
            worker::Found::Files(root, files) => {
                self.suggest.reading = false;
                self.suggest.root = Some(root);
                self.suggest.entries = files.unwrap_or_else(|error| {
                    self.note = Some(format!("Could not list this folder's files. {error}"));
                    Vec::new()
                });
            }
            worker::Found::Pulls(found) => self.accept_pulls(*found),
        }
        self.suggest.revision = self.suggest.revision.saturating_add(1);
        self.sync_suggest();
    }

    /// Up, Down, Enter, Tab and Escape while the menu is open.
    pub fn suggest_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        self.sync_suggest();
        if self.suggesting().is_none() {
            return false;
        }
        let count = self.suggest.items.len();
        let now = self
            .suggest
            .items
            .iter()
            .position(|i| Some(&i.id) == self.suggest.at.as_ref());
        let next = match event.key {
            Key::Escape => {
                self.close_suggest();
                return true;
            }
            _ if count == 0 => return false,
            Key::Down => now.map_or(0, |i| i.saturating_add(1)),
            Key::Up => now
                .and_then(|i| i.checked_sub(1))
                .unwrap_or(count.saturating_sub(1)),
            Key::Enter | Key::Tab if !event.mods.shift && !event.mods.cmd && !event.mods.ctrl => {
                let Some(id) = self.suggest.at.clone() else {
                    return false;
                };
                self.suggest_input(Input::Pick(id), tx);
                return true;
            }
            _ => return false,
        };
        let next = next.checked_rem(count).unwrap_or_default();
        self.suggest.at = self.suggest.items.get(next).map(|i| i.id.clone());
        if let Some(id) = &self.suggest.at {
            tx.scroll_into_view(view::row_key(id));
        }
        true
    }
}
