//! Files stay with this edit until Save or Send. A late picker or paste must
//! never attach to a different message, even if the same editor was reopened.
use super::{Action, FIELD, Icon, InPlace, Input, LABEL, Studio, Tag};
use crate::{
    Event, chips,
    controls::{CAPTION, button, small},
    pictures::{
        self, Incoming,
        intake::{Paste, sorted, stage_all},
    },
};
use omarchycode::{DraftFile, MAX_FILES, Message, mentions};
use rune::{ClipboardContent, El, FileDialogOptions, ScrollSpec, Tx, col, row, text};
use std::path::PathBuf;

#[derive(Default)]
pub struct Files {
    session: Tag,
    original: Vec<DraftFile>,
    pub selected: Vec<DraftFile>,
    pending: usize,
    next: Vec<Incoming>,
}

pub(super) fn originals(message: &Message) -> Vec<DraftFile> {
    if message.role != "user" {
        return Vec::new();
    }
    message
        .attachments
        .iter()
        .filter_map(DraftFile::from_attachment)
        .collect()
}

pub(super) fn editable(body: &str, files: &[DraftFile]) -> rune::TextEdit {
    if !files.is_empty() && !mentions::attached(body).is_empty() {
        let draft = crate::references::restore(body, None);
        if crate::references::markdown(&draft) == body {
            return draft;
        }
    }
    rune::TextEdit::new(body.to_owned())
}

impl Files {
    pub(super) fn new(original: Vec<DraftFile>) -> Self {
        Self {
            selected: original.clone(),
            original,
            ..Self::default()
        }
    }

    pub(super) fn loading(&self) -> bool {
        self.pending > 0
    }

    pub(super) fn changed(&self) -> bool {
        self.selected != self.original
    }

    pub(super) fn additions(self) -> Vec<DraftFile> {
        self.selected
            .into_iter()
            .filter(|f| !self.original.contains(f))
            .collect()
    }
}

impl Studio {
    pub(super) fn finish_queue_edit(&mut self, tx: &mut Tx) {
        if let Some(edit) = self.inplace.take() {
            let files = edit.files;
            let removed = files
                .original
                .into_iter()
                .filter(|f| !files.selected.contains(f));
            self.discard_edit_files(removed.collect());
        }
        self.focus_editor(tx);
    }

    pub(super) fn discard_edit_files(&mut self, files: Vec<DraftFile>) {
        if !files.is_empty() {
            self.ask_still(
                move |store| files.iter().try_for_each(|file| store.discard_file(file)),
                |s, result, _| {
                    s.got(result);
                },
            );
        }
    }

    pub(super) fn remove_edit_file(&mut self, at: usize, tx: &mut Tx) {
        let Some(edit) = self
            .inplace
            .as_mut()
            .filter(|e| !e.saving && e.earlier.is_none())
        else {
            return;
        };
        let Some(file) = edit.files.selected.get(at).cloned() else {
            return;
        };
        edit.files.selected.remove(at);
        crate::files::unnamed(&mut edit.text, file.reference());
        // Legacy links that cannot round-trip as chips stay in raw Markdown.
        for mention in mentions::find(&edit.text.text, false).into_iter().rev() {
            if matches!(mention.kind, mentions::Kind::File(ref id) | mentions::Kind::Image(ref id) if id == file.reference())
            {
                edit.text
                    .set_selection(mention.range.start, mention.range.end);
                edit.text.insert("");
            }
        }
        if !edit.files.original.contains(&file) {
            self.discard_edit_files(vec![file]);
        }
        tx.focus(FIELD, false);
    }

    fn file_session(&self) -> Option<Tag> {
        let edit = self.inplace.as_ref()?;
        (!edit.saving && edit.earlier.is_none() && self.panel.is_none() && !self.pending.quit)
            .then_some(edit.files.session)
    }

    pub(super) fn pick_edit_files(&self, tx: &mut Tx) {
        let Some(session) = self.file_session() else {
            return;
        };
        let options = FileDialogOptions {
            title: "Attach images or files".into(),
            ..FileDialogOptions::default()
        };
        tx.open_files(options, move |s: &mut Self, result, tx| {
            if s.file_session() != Some(session) {
                return;
            }
            match result {
                Ok(Some(files)) => s.drop_edit_files(&files, tx),
                Ok(None) => tx.focus(FIELD, false),
                Err(error) => s.note = Some(error.to_string()),
            }
        });
    }

    pub(super) fn drop_edit_files(&mut self, files: &[PathBuf], tx: &mut Tx) {
        if self.file_session().is_none() {
            return;
        }
        self.add_edit_files(
            files
                .iter()
                .take(MAX_FILES.saturating_add(1))
                .cloned()
                .map(Incoming::File)
                .collect(),
        );
        tx.focus(FIELD, false);
    }

    pub(super) fn paste_edit_files(&mut self, content: &ClipboardContent, tx: &mut Tx) -> bool {
        let Some(session) = self.file_session() else {
            return false;
        };
        let kind = sorted(content);
        match kind {
            Paste::Files => self.drop_edit_files(content.files(), tx),
            Paste::Image | Paste::Both => {
                if let Some(image) = content.image() {
                    self.add_edit_files(vec![Incoming::Data(image.png().to_vec(), "png")]);
                }
                return kind == Paste::Image;
            }
            Paste::Text => {
                return Self::paste_other(content, tx, move |s, file| {
                    if s.file_session() == Some(session) {
                        s.add_edit_files(vec![file]);
                    }
                });
            }
        }
        true
    }

    // Serialize batches so repeated pastes preserve their order and deduplicate
    // against files that were still being read when the next paste arrived.
    fn add_edit_files(&mut self, mut found: Vec<Incoming>) {
        let Some(edit) = self.inplace.as_mut() else {
            return;
        };
        let files = &mut edit.files;
        let room = MAX_FILES
            .saturating_sub(files.selected.len())
            .saturating_sub(files.pending)
            .saturating_sub(files.next.len());
        if found.len() > room {
            found.truncate(room);
            self.note = Some(pictures::FULL.into());
        }
        if found.is_empty() {
            return;
        }
        if files.loading() {
            files.next.extend(found);
            return;
        }
        let Some(worker) = &self.worker else { return };
        let session = files.session;
        let held = files.selected.clone();
        let before = held.iter().filter(|f| f.name.starts_with("image")).count();
        let count = found.len();
        let task = worker.task(move |store| {
            let (staged, trouble) = stage_all(store, found, before, held);
            Event::Then(
                true,
                Box::new(move |s, _| {
                    let Some(edit) = s.inplace.as_mut().filter(|e| e.files.session == session)
                    else {
                        s.discard_edit_files(staged);
                        return;
                    };
                    edit.files.selected.extend(staged);
                    edit.files.pending = 0;
                    if trouble.is_some() {
                        s.note = trouble;
                    }
                    let next = std::mem::take(&mut edit.files.next);
                    s.add_edit_files(next);
                }),
            )
        });
        match task {
            Ok(()) => files.pending = count,
            Err(error) => self.note = Some(error.to_string()),
        }
    }

    pub(super) fn edit_file_list(&self, edit: &InPlace) -> Option<El> {
        let files = &edit.files;
        if files.selected.is_empty() && !files.loading() {
            return None;
        }
        let rows = files
            .selected
            .iter()
            .enumerate()
            .map(|(at, file)| self.edit_file_row(edit, at, file));
        Some(
            col()
                .key("in-place-files")
                .w_full()
                .max_h(132.)
                .gap(3.)
                .scroll(ScrollSpec::default())
                .children(rows)
                .children(files.loading().then(|| {
                    text("Attaching…")
                        .font(CAPTION)
                        .color(self.data.colors.muted)
                })),
        )
    }

    fn edit_file_row(&self, edit: &InPlace, at: usize, file: &DraftFile) -> El {
        let c = self.data.colors;
        let open = if let Some((group, index)) = pictures::draft_group(&edit.files.selected, file) {
            Action::Picture(pictures::Input::Open(group, index))
        } else {
            Action::Chip(chips::Input::Preview(chips::Source::Draft(file.clone())))
        };
        let label = format!("Preview {}", file.name);
        let preview = button(format!("in-place-preview-{at}"), label, c, open)
            .help(file.name.clone())
            .min_w(0.)
            .grow(1.)
            .shrink()
            .gap(8.)
            .px(4.)
            .h(30.)
            .child(self.stash_thumbnail(file))
            .child(
                text(file.name.clone())
                    .min_w(0.)
                    .grow(1.)
                    .shrink()
                    .font(LABEL)
                    .color(c.text)
                    .truncate(),
            )
            .child(
                text(crate::files::size(u64::from(file.bytes)))
                    .font(CAPTION)
                    .color(c.muted),
            );
        let remove = small(
            format!("in-place-remove-{at}"),
            "Remove attachment",
            Icon::X,
            c,
            Action::InPlace(Input::Remove(at)),
        )
        .help(format!("Remove {}", file.name))
        .disabled(edit.saving);
        row()
            .w_full()
            .center_y()
            .gap(4.)
            .child(preview)
            .child(remove)
    }
}
