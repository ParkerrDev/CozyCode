//! Files that go along with a message: chosen, taken out, attached again and
//! saved.
mod cards;
mod menu;
pub use cards::size;
mod remove;
pub(crate) use remove::unnamed;
#[cfg(test)]
mod tests;

use crate::{Action, Studio, pictures::Incoming, worker::Change};
use omarchycode::{DraftFile, MAX_FILES, Store};
use rune::{FileDialogOptions, Tx};
use std::{collections::BTreeSet, path::PathBuf};

#[derive(Clone, Copy)]
pub enum Input {
    /// Open or close what the paperclip offers.
    Menu,
    Select,
    Folder,
    Secret,
    Remove(usize),
    /// The same, after the person was asked.
    Drop(usize),
    /// Not after all.
    Keep,
    Reuse(i64),
    Save(i64),
    /// Unfold or fold the cards of a message.
    More(i64),
}

#[derive(Default)]
pub struct State {
    /// The pane whose paperclip is open.
    pub menu: Option<u8>,
    /// The file whose removal waits for a yes.
    asked: Option<(usize, DraftFile)>,
    /// Messages whose cards all show.
    open: BTreeSet<i64>,
}

#[derive(Clone, Debug)]
pub enum Task {
    Remove(usize, DraftFile),
    Reuse(i64),
    Save(i64, PathBuf),
}

#[derive(Clone, Debug)]
pub enum Applied {
    Added(Vec<DraftFile>),
    Removed(usize),
    Saved,
}

impl Task {
    pub fn apply(self, store: &Store) -> omarchycode::Result<Applied> {
        match self {
            Self::Remove(index, file) => {
                store.discard_file(&file)?;
                Ok(Applied::Removed(index))
            }
            Self::Reuse(id) => Ok(Applied::Added(vec![store.stage_attachment(id)?])),
            Self::Save(id, path) => {
                store.export_attachment(id, &path)?;
                Ok(Applied::Saved)
            }
        }
    }
}

impl Studio {
    pub fn file_action(&mut self, input: Input, tx: &mut Tx) {
        self.close_picture_menu();
        let open = self.files_ui.menu.take();
        match input {
            Input::Menu => {
                let n = self.active.number;
                self.files_ui.menu = (open != Some(n)).then_some(n);
            }
            Input::Folder => self.select_folder(tx),
            Input::Secret => self.act(Action::Keep(crate::keep::Input::New), tx),
            Input::Select => self.select_files(tx),
            Input::Remove(index) => self.remove_file(index, false, tx),
            Input::Drop(index) => self.remove_file(index, true, tx),
            Input::Keep => {
                self.files_ui.asked = None;
                self.focus_editor(tx);
            }
            Input::More(message) => {
                if !self.files_ui.open.remove(&message) {
                    self.files_ui.open.insert(message);
                }
            }
            Input::Reuse(id) if self.active.files.len() < MAX_FILES => {
                self.write(Change::Files(Task::Reuse(id)));
            }
            Input::Reuse(_) => self.note = Some(crate::pictures::FULL.into()),
            Input::Save(id) => {
                let options = FileDialogOptions {
                    title: "Save a copy".into(),
                    ..FileDialogOptions::default()
                };
                tx.save_file(options, move |s: &mut Self, result, _| match result {
                    Ok(Some(path)) if !s.pending.write && !s.pending.quit => {
                        s.write(Change::Files(Task::Save(id, path)));
                    }
                    Ok(Some(_)) => {
                        s.note = Some("Another change is being saved. Try again.".into());
                    }
                    Ok(None) => (),
                    Err(error) => s.note = Some(error.to_string()),
                });
            }
        }
    }

    pub fn attach_files(&mut self, files: Vec<PathBuf>) {
        let files = files.into_iter().map(Incoming::File).collect();
        self.attach_incoming(self.active.number, files);
    }

    pub fn files_applied(&mut self, result: Applied) {
        match result {
            Applied::Added(files) => {
                let point = crate::pictures::Point::of(&self.active);
                self.active.take_files(files, &point);
            }
            Applied::Removed(index) if index < self.active.files.len() => {
                self.active.files.remove(index);
            }
            Applied::Removed(_) => {
                self.note = Some("Draft changed. Check the files before sending.".into());
            }
            Applied::Saved => {
                self.note = Some("Saved a copy.".into());
                return;
            }
        }
        if let Err(e) = self.save_workspace() {
            self.note = Some(e.to_string());
        }
    }
}
