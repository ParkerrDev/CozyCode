//! The checkout and conversation family below a thread's checklist.
pub(crate) mod editor;
mod scripts;
mod usage;
mod view;

use crate::{
    Studio,
    worker::{App, Change, Event},
};
use omarchycode::{
    Store,
    checkout::{Comparison, Script},
    threads::Place,
};
use rune::{TextEdit, Tx};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Menu {
    Roots,
    Files,
    Branch,
    Commit,
}

#[derive(Debug, Clone, Copy)]
pub enum Input {
    Fold,
    Menu(Menu),
    Previous,
    CopyBranch,
    Turn(i64),
    Root(usize),
    OpenFiles,
    Editor(editor::Editor),
    Stage,
    Commit,
    Terminal,
    T3,
    Review,
    Edit(Option<usize>),
    Run(usize),
    Cancel,
    Save,
    Delete,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Folder {
    project: i64,
    path: String,
    spaces: bool,
}

struct Summary {
    folder: Folder,
    place: Option<Place>,
    comparison: Option<Comparison>,
    editors: Vec<editor::Editor>,
    scripts: Result<Vec<Script>, String>,
}

impl Summary {
    fn read(store: &Store, folder: Folder) -> Self {
        let project = folder.project;
        let path = &folder.path;
        let scripts = store
            .project_scripts(project, path)
            .map_err(|e| e.to_string());
        let place = Place::of(std::path::Path::new(path));
        let comparison = place
            .as_ref()
            .and_then(|_| store.checkout_comparison(project, path, folder.spaces).ok());
        Self {
            folder,
            place,
            comparison,
            editors: editor::available(),
            scripts,
        }
    }
}

pub(crate) struct Reply {
    summary: Summary,
    saved: Option<Result<(), String>>,
}

struct Form {
    folder: Folder,
    index: Option<usize>,
    before: Vec<Script>,
    name: TextEdit,
    command: TextEdit,
}

#[derive(Default)]
pub(super) struct State {
    usage: usage::State,
    previous: Option<i64>,
    selected: Option<(i64, String)>,
    review: Option<(i64, String)>,
    menu: Option<(i64, Menu)>,
    summary: Option<Summary>,
    asked: Option<Instant>,
    loading: bool,
    saving: bool,
    form: Option<Form>,
}

impl Studio {
    // The folder picked for this card never changes the agent's scope.
    fn card_path(&self) -> Option<&str> {
        if self.is_away(&self.active) {
            return None;
        }
        if let Some(root) = self.working_folder() {
            return Some(root);
        }
        let roots = &self.project()?.roots;
        let selected = self
            .tasks
            .workspace
            .selected
            .as_ref()
            .filter(|(thread, path)| {
                Some(*thread) == self.active.target.thread && roots.contains(path)
            });
        selected
            .map(|(_, path)| path.as_str())
            .or_else(|| roots.first().map(String::as_str))
    }

    pub(crate) fn review_folder(&self) -> Option<&str> {
        if self.panel == Some(crate::Panel::Changes)
            && let Some((thread, path)) = &self.tasks.workspace.review
            && Some(*thread) == self.active.target.thread
        {
            return Some(path);
        }
        self.folder()
    }

    pub(crate) fn comparing_checkout(&self) -> bool {
        self.panel == Some(crate::Panel::Changes)
            && self
                .tasks
                .workspace
                .review
                .as_ref()
                .is_some_and(|(id, _)| Some(*id) == self.active.target.thread)
    }

    pub(crate) fn clear_card_review(&mut self) {
        self.tasks.workspace.review = None;
    }

    fn card_folder(&self) -> Option<Folder> {
        if self.is_away(&self.active) {
            return None;
        }
        Some(Folder {
            project: self.active.target.project,
            path: self.card_path()?.to_owned(),
            spaces: self.options.now.hide_whitespace,
        })
    }

    fn current_summary(&self) -> Option<&Summary> {
        let folder = self.card_folder()?;
        self.tasks
            .workspace
            .summary
            .as_ref()
            .filter(|s| s.folder == folder)
    }

    /// Never launch a diff while drawing, in a hidden card or for a remote copy.
    pub(crate) fn poll_workspace_card(&mut self, tx: &mut Tx) -> bool {
        let Some(thread) = self.active.target.thread else {
            return false;
        };
        if self.panel.is_some()
            || !self.tasks.beside()
            || !self.tasks_open(thread)
            || self.display.checkout_folded
            || !self.live.order("tasks").contains(&"checkout")
            || self.is_away(&self.active)
        {
            self.tasks.workspace.asked = None;
            self.tasks.workspace.usage.pause();
            return false;
        }
        self.poll_load(tx);
        self.poll_checkout(tx)
    }

    fn poll_checkout(&mut self, tx: &mut Tx) -> bool {
        let Some(folder) = self.card_folder() else {
            return false;
        };
        let Some(worker) = &self.worker else {
            return false;
        };
        let wait = Duration::from_secs(if self.busy() { 5 } else { 15 });
        let same = self.current_summary().is_some();
        let state = &mut self.tasks.workspace;
        if state.loading || state.saving || state.form.as_ref().is_some_and(|f| f.folder == folder)
        {
            return false;
        }
        if same && let Some(left) = state.asked.and_then(|t| wait.checked_sub(t.elapsed())) {
            tx.wake_after(left);
            return false;
        }
        let work = worker.task(move |store| {
            Event::Checkout(Box::new(Reply {
                summary: Summary::read(store, folder),
                saved: None,
            }))
        });
        if let Err(error) = work {
            self.note = Some(error.to_string());
            return true;
        }
        state.loading = true;
        tx.wake_after(wait);
        false
    }

    pub(crate) fn checkout_read(&mut self, reply: Reply) {
        let state = &mut self.tasks.workspace;
        if let Some(result) = reply.saved {
            state.saving = false;
            match result {
                Ok(()) => state.form = None,
                Err(message) => self.note = Some(message),
            }
        } else {
            state.loading = false;
            if state.saving {
                return;
            }
        }
        state.asked = Some(Instant::now());
        state.summary = Some(reply.summary);
    }

    pub(super) fn workspace_input(&mut self, action: Input, tx: &mut Tx) {
        let Some(thread) = self.active.target.thread else {
            return;
        };
        let state = &mut self.tasks.workspace;
        match action {
            Input::Fold => {
                self.display.checkout_folded = !self.display.checkout_folded;
                state.menu = None;
                state.asked = None;
                self.schedule_session_save(tx);
                tx.scroll_to_bottom_instant(format!("tasks-{thread}"));
            }
            Input::Menu(menu) => {
                let key = (thread, menu);
                state.menu = (state.menu != Some(key)).then_some(key);
            }
            Input::Previous => {
                state.previous = (state.previous != Some(thread)).then_some(thread);
            }
            Input::CopyBranch => {
                state.menu = None;
                if let Some(place) = self.workspace_place() {
                    tx.copy(place.branch.clone());
                    self.note = Some("Branch copied".into());
                }
            }
            Input::Turn(prompt) => self.select_turn(thread, prompt, tx),
            Input::Root(i) => {
                state.menu = None;
                if let Some(path) = self.project().and_then(|p| p.roots.get(i)) {
                    self.tasks.workspace.selected = Some((thread, path.clone()));
                }
            }
            Input::Review => {
                state.menu = None;
                self.tasks.workspace.review = self.card_path().map(|p| (thread, p.to_owned()));
                self.show(crate::Panel::Changes, tx);
            }
            Input::Editor(editor) => self.open_checkout(App::Editor(editor)),
            Input::Stage => self.open_checkout(App::Stage),
            Input::Commit => self.open_checkout(App::Commit),
            Input::OpenFiles => self.open_checkout(App::Files),
            Input::Terminal => self.open_checkout(App::Terminal),
            Input::T3 => self.open_checkout(App::T3),
            Input::Edit(index) => self.edit_script(index, tx),
            Input::Run(index) => self.run_script(index),
            Input::Cancel => state.form = None,
            Input::Save | Input::Delete => self.save_script(matches!(action, Input::Delete)),
        }
        tx.animated();
    }

    fn workspace_place(&self) -> Option<&Place> {
        match self.current_summary() {
            Some(summary) => summary.place.as_ref(),
            None => self.data.sidebar.places.get(self.card_path()?),
        }
    }

    fn open_checkout(&mut self, app: App) {
        self.tasks.workspace.menu = None;
        if let Some(folder) = self.card_folder() {
            self.write(Change::Launch(app, folder.project, folder.path));
        }
    }

    fn run_script(&mut self, index: usize) {
        let Some(summary) = self.current_summary() else {
            return;
        };
        let Ok(list) = &summary.scripts else { return };
        if let Some(script) = list.get(index) {
            let folder = &summary.folder;
            self.write(Change::Launch(
                App::Script(script.clone()),
                folder.project,
                folder.path.clone(),
            ));
        }
    }
}

#[cfg(test)]
mod tests;
