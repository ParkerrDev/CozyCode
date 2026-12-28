//! File tokens belong to this device. Move them between the composer and
//! its window session in a single save, outside the synced text catalog.
use super::{Input, Shelf};
use crate::{Panel, Studio, layout::DRAFT_LIMIT, references};
use anyhow::{Result, ensure};
use omarchycode::{DraftFile, MAX_FILES, MAX_PROMPT_BYTES, drafts::Draft};
use rune::Tx;
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Local {
    project: i64,
    after: i64,
    body: String,
    files: Vec<DraftFile>,
}

impl Local {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            (1..=MAX_FILES).contains(&self.files.len()),
            "Invalid stash file count"
        );
        ensure!(
            self.body.len() <= MAX_PROMPT_BYTES,
            "Stashed prompt too long"
        );
        Ok(())
    }

    fn id(&self) -> Option<&str> {
        self.files.first().map(DraftFile::token)
    }

    fn preview(&self) -> Option<Draft> {
        let mut body = references::restore(&self.body, None).text.clone();
        if body.trim().is_empty() {
            body.clone_from(&self.files.first()?.name);
        }
        Some(Draft {
            seq: self.after,
            id: self.id()?.to_owned(),
            body,
            parallel: false,
        })
    }
}

impl Shelf {
    pub(crate) fn refresh_files(&mut self) {
        self.local_rows = self
            .local
            .iter()
            .rev()
            .filter(|item| item.project == self.project)
            .filter_map(Local::preview)
            .collect();
    }

    pub(super) fn files(&self, id: &str) -> &[DraftFile] {
        self.local
            .iter()
            .find(|item| item.project == self.project && item.id() == Some(id))
            .map_or(&[], |item| &item.files)
    }
}

impl Studio {
    pub(crate) fn visible_stash_files(&self) -> impl Iterator<Item = &DraftFile> {
        let visible = self.shelf.open.is_some() || self.panel == Some(Panel::Stash);
        self.shelf
            .local
            .iter()
            .rev()
            .filter(move |item| visible && item.project == self.active.target.project)
            .flat_map(|item| item.files.iter().take(3))
    }

    pub(super) fn local_input(&mut self, input: &Input, tx: &mut Tx) -> bool {
        let result = match input {
            Input::Save(n) if self.pane(*n).is_some_and(|p| !p.files.is_empty()) => {
                self.save_local(*n, tx)
            }
            Input::Restore(id) | Input::Remove(id) if id.starts_with("tasto:") => {
                self.take_local(id, matches!(input, Input::Restore(_)), tx)
            }
            _ => return false,
        };
        if let Err(error) = result {
            self.note = Some(error.to_string());
        }
        true
    }

    fn save_local(&mut self, n: u8, tx: &mut Tx) -> Result<()> {
        let pane = &self.active;
        ensure!(
            pane.number == n && !pane.organizing() && !self.pending.write,
            "Finish the current change before saving files."
        );
        ensure!(
            pane.incoming.is_empty(),
            "Wait for the attachments to finish loading."
        );
        ensure!(
            pane.quotes.is_empty(),
            "Keep quoted messages in this conversation."
        );
        ensure!(
            self.shelf.local.len() < DRAFT_LIMIT,
            "Restore or delete a file prompt first."
        );
        let item = Local {
            project: pane.target.project,
            after: self.shelf.rows.first().map_or(0, |d| d.seq),
            body: references::markdown(&pane.draft),
            files: pane.files.clone(),
        };
        item.validate()?;
        self.shelf.local.push(item);
        let draft = std::mem::take(&mut self.active.draft);
        let files = std::mem::take(&mut self.active.files);
        if let Err(error) = self.save_workspace() {
            self.shelf.local.pop();
            self.active.draft = draft;
            self.active.files = files;
            return Err(error);
        }
        self.typed_left(n, omarchycode::typed::End::Stashed);
        self.shelf.refresh_files();
        self.shelf.open = None;
        self.focus_editor(tx);
        self.draft_changed(tx);
        Ok(())
    }

    fn append_local(&mut self, item: &Local) -> Result<()> {
        ensure!(
            !self.pending.write && self.active.incoming.is_empty() && !self.active.organizing(),
            "Finish the current change before restoring files."
        );
        ensure!(
            self.active
                .target
                .thread
                .is_none_or(|id| self.waiting_on(id).is_none()),
            "Answer the pending request before restoring a prompt."
        );
        let pane = &mut self.active;
        ensure!(
            pane.files.len().saturating_add(item.files.len()) <= MAX_FILES,
            "Too many attached files."
        );
        let mut combined = references::markdown(&pane.draft);
        if !combined.is_empty() && !item.body.is_empty() {
            combined.push_str("\n\n");
        }
        combined.push_str(&item.body);
        ensure!(
            combined.len() <= MAX_PROMPT_BYTES,
            "Combined prompt exceeds 128 KiB."
        );
        pane.draft = references::restore(&combined, self.data.workspace);
        pane.draft.set_caret(pane.draft.text.len());
        pane.files.extend_from_slice(&item.files);
        Ok(())
    }

    fn take_local(&mut self, id: &str, restore: bool, tx: &mut Tx) -> Result<()> {
        let project = self.active.target.project;
        let Some(index) = self
            .shelf
            .local
            .iter()
            .position(|item| item.project == project && item.id() == Some(id))
        else {
            return Ok(());
        };
        let item = self.shelf.local.remove(index);
        let draft = self.active.draft.clone();
        let count = self.active.files.len();
        let change = if restore {
            self.append_local(&item)
        } else {
            Ok(())
        };
        if let Err(error) = change.and_then(|()| self.save_workspace()) {
            self.active.draft = draft;
            self.active.files.truncate(count);
            self.shelf.local.insert(index, item);
            return Err(error);
        }
        self.shelf.refresh_files();
        self.shelf.clamp_highlight();
        if restore {
            self.shelf.open = None;
            self.draft_changed(tx);
            self.dismiss(tx);
        } else {
            self.ask_still(
                move |store| {
                    item.files
                        .iter()
                        .try_for_each(|file| store.discard_file(file))
                },
                |s, result, _| {
                    if let Err(error) = result {
                        s.note = Some(error.to_string());
                    }
                },
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        check::{click, open},
        tests::{pump_until, workspace},
    };
    use anyhow::Context;
    use rune::{Key, KeyEvent, Mods};

    #[test]
    fn file_stash_survives_restart_without_syncing_and_restores_after_text() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut rt = workspace(&dir, 1)?;
        let store = rt.state.store.clone().context("store")?;
        let project = rt.state.active.target.project;
        let file = store.stage_bytes("check.txt", b"private content")?;
        rt.update(|s, _| s.setup(std::sync::Arc::new(|| {})));
        pump_until(&mut rt, Studio::shelf_ready)?;
        rt.paste("Review ");
        rt.frame(0.);
        let point = crate::pictures::Point::of(&rt.state.active);
        rt.state.active.take_files(vec![file.clone()], &point);
        let original = references::markdown(&rt.state.active.draft);
        rt.frame(0.);
        click(&mut rt, "pane-1/save-draft")?;
        assert_eq!(rt.state.active.files, [] as [DraftFile; 0]);
        assert_eq!(rt.state.active.draft.text, "");
        assert_eq!(store.project_drafts(project, 0)?, [] as [Draft; 0]);
        drop(rt);

        let mut rt = open(&dir, (1420., 900.))?;
        rt.update(|s, _| s.setup(std::sync::Arc::new(|| {})));
        pump_until(&mut rt, Studio::shelf_ready)?;
        rt.paste("Current");
        rt.frame(0.);
        click(&mut rt, "pane-1/stashed")?;
        assert_eq!(rt.state.visible_stash_files().count(), 1);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::NONE,
        });
        rt.frame(0.);
        assert_eq!(
            rt.state.active.files.as_slice(),
            std::slice::from_ref(&file),
            "{:?}",
            rt.state.note
        );
        assert_eq!(
            references::markdown(&rt.state.active.draft),
            format!("Current\n\n{original}")
        );
        assert!(rt.state.shelf.local.is_empty());
        assert_eq!(file.content(&store)?, b"private content");
        Ok(())
    }

    #[test]
    fn file_only_shortcut_rolls_back_failed_writes_and_delete_releases_bytes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut rt = workspace(&dir, 1)?;
        let store = rt.state.store.clone().context("store")?;
        let file = store.stage_bytes("shot.png", b"\x89PNG\r\n\x1a\n")?;
        rt.update(|s, _| s.setup(std::sync::Arc::new(|| {})));
        pump_until(&mut rt, Studio::shelf_ready)?;
        rt.state.active.files.push(file.clone());
        let session = rt.state.session.take();
        rt.update(|s, tx| s.draft_input(Input::Stash(1), tx));
        assert_eq!(
            rt.state.active.files.as_slice(),
            std::slice::from_ref(&file),
            "{:?}",
            rt.state.note
        );
        assert!(rt.state.shelf.local.is_empty());
        rt.state.session = session;
        rt.update(|s, tx| s.draft_input(Input::Stash(1), tx));
        assert_eq!(rt.state.active.files, [] as [DraftFile; 0]);
        assert_eq!(rt.state.shelf.local.len(), 1);
        rt.frame(0.);
        click(&mut rt, "pane-1/stashed")?;
        rt.state.note = None;
        let session = rt.state.session.take();
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::NONE,
        });
        rt.frame(0.);
        assert_eq!(rt.state.active.files, [] as [DraftFile; 0]);
        assert_eq!(rt.state.shelf.local.len(), 1);
        assert_eq!(
            rt.state.note.as_deref(),
            Some("Desktop session unavailable")
        );
        rt.state.session = session;
        rt.key(KeyEvent {
            key: Key::Backspace,
            mods: Mods {
                ctrl: true,
                ..Mods::NONE
            },
        });
        rt.frame(0.);
        assert!(rt.state.shelf.local.is_empty());
        pump_until(&mut rt, |_| file.content(&store).is_err())?;
        assert!(rt.state.shelf.open.is_none());
        assert!(rt.state.shelf.local.is_empty());
        Ok(())
    }
}
