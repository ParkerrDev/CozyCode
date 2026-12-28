//! Changing a message where it stands. The bubble itself takes the typing, so
//! the conversation around it stays in view.

mod files;
#[cfg(test)]
mod tests;

use crate::{
    Action, Change, Done, Studio,
    controls::{CAPTION, Icon, LABEL, button, tool},
    outbox::Tag,
    worker::Worker,
};
use rune::{El, Key, TextEdit, Tx, col, el, row, text, text_input};

pub const FIELD: &str = "in-place";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum What {
    /// A saved message at the version that was read.
    Message(i64, i64),
    /// One that waits in a thread's line.
    Queued(i64, Tag),
}

#[derive(Clone, Copy)]
pub enum Input {
    Open(i64, i64),
    Attach,
    Remove(usize),
    Save,
    Cancel,
    Select(i64, i64, i64),
    /// Send a new version here, preserving the other continuation.
    Again,
    /// Look at what it said that many edits ago. Zero is the text being edited.
    Back(u32),
}

pub struct InPlace {
    pub what: What,
    pub text: TextEdit,
    first: String,
    pub files: files::Files,
    earlier: Option<omarchycode::Revision>,
    saving: bool,
    // A queued send authorizes the destination shown when editing began.
    destination: Option<omarchycode::DeliveryTarget>,
}

impl InPlace {
    fn unsaved(&self) -> bool {
        crate::references::markdown(&self.text) != self.first
            || self.files.changed()
            || self.files.loading()
    }

    fn ready(&self) -> bool {
        !self.saving && !self.files.loading() && self.earlier.is_none()
    }

    fn body(&self) -> String {
        if self.text.text.trim().is_empty() && !self.files.selected.is_empty() {
            "Review the attached files.".into()
        } else {
            crate::references::markdown(&self.text)
        }
    }
}

impl Studio {
    /// Whether an edit would be lost by closing.
    pub fn editing_unsaved(&self) -> bool {
        self.inplace.as_ref().is_some_and(InPlace::unsaved)
    }

    /// Whether the typing goes to a message now and not to the composer.
    pub fn writing_in_place(&self) -> bool {
        self.inplace.as_ref().is_some_and(|e| e.text.focused)
    }

    pub fn edit_in_place(
        &mut self,
        what: What,
        body: String,
        files: Vec<omarchycode::DraftFile>,
        tx: &mut Tx,
    ) {
        if self
            .inplace
            .as_ref()
            .is_some_and(|e| e.saving || e.unsaved())
        {
            self.note = Some("Save or cancel the message you are changing first.".into());
            return;
        }
        let mut draft = files::editable(&body, &files);
        draft.set_caret(draft.text.len());
        draft.focused = true;
        self.inplace = Some(InPlace {
            what,
            text: draft,
            first: body,
            files: files::Files::new(files),
            earlier: None,
            saving: false,
            destination: match what {
                What::Queued(thread, _) => self.queue_destination(thread).ok(),
                What::Message(..) => None,
            },
        });
        self.note = None;
        tx.focus(FIELD, false);
    }

    pub fn in_place_input(&mut self, input: Input, tx: &mut Tx) {
        match input {
            Input::Open(id, version) => {
                if let Some(m) = self.message_by_id(id).filter(|m| m.version == version) {
                    let files = files::originals(m);
                    self.edit_in_place(What::Message(id, version), m.body.clone(), files, tx);
                }
            }
            Input::Attach => self.pick_edit_files(tx),
            Input::Remove(at) => self.remove_edit_file(at, tx),
            Input::Save => self.save_in_place(tx),
            Input::Cancel => self.leave_in_place(tx),
            Input::Again => self.send_in_place(tx),
            Input::Select(thread, current, next) => {
                if self.inplace.is_none() && !self.thread_running(thread) {
                    self.write(Change::SelectVersion(thread, current, next));
                }
            }
            Input::Back(depth) => self.look_back(depth),
        }
    }

    pub fn selected_version(&mut self, thread: i64, next: i64, before: Option<i64>, tx: &mut Tx) {
        self.find.invalidate(thread);
        self.reports.remove(&thread);
        self.position_page(thread, before);
        self.reading
            .entry(thread)
            .or_default()
            .landing
            .set(Some(next));
        tx.scroll_key_to(format!("message-{next}"), 24.);
    }

    fn leave_in_place(&mut self, tx: &mut Tx) {
        if self.inplace.as_ref().is_some_and(|e| e.saving) {
            return;
        }
        if let Some(edit) = self.inplace.take() {
            self.discard_edit_files(edit.files.additions());
        }
        self.focus_editor(tx);
    }

    fn save_in_place(&mut self, tx: &mut Tx) {
        let Some(edit) = self.inplace.as_mut().filter(|e| e.ready()) else {
            return;
        };
        if !edit.unsaved() {
            return self.leave_in_place(tx);
        }
        let draft = edit.body();
        match edit.what {
            What::Message(id, version) => {
                edit.saving = true;
                let change = if edit.files.changed() {
                    Change::RevisePrompt(id, version, draft, edit.files.selected.clone())
                } else {
                    Change::Revise(id, version, Some(draft))
                };
                self.write(change);
            }
            What::Queued(thread, tag) => match self.save_queued(thread, tag, &draft) {
                Ok(()) => {
                    self.note = None;
                    self.finish_queue_edit(tx);
                }
                Err(error) => self.note = Some(error.to_string()),
            },
        }
    }

    fn send_in_place(&mut self, tx: &mut Tx) {
        let Some(edit) = self.inplace.as_ref().filter(|e| e.ready()) else {
            return;
        };
        if let What::Queued(thread, tag) = edit.what {
            let draft = edit.body();
            let target = edit.destination.clone();
            match self.send_queued_edit(thread, tag, &draft, target.as_ref()) {
                Ok(()) => self.finish_queue_edit(tx),
                Err(error) => {
                    let current = self.queue_destination(thread).ok();
                    if let Some(edit) = &mut self.inplace {
                        edit.destination = current;
                        tx.focus(FIELD, false);
                    }
                    self.note = Some(error.to_string());
                }
            }
        } else {
            self.answer_again();
        }
    }

    // A rejection before acceptance must not turn an edit into a follow-up.
    pub(crate) fn restore_edit(
        &mut self,
        thread: i64,
        input: &crate::worker::Submission,
        tx: &mut Tx,
    ) -> bool {
        let Some(edit) = input.edit else { return false };
        let (id, version) = edit.source();
        if self.active.target.thread != Some(thread) || self.inplace.is_some() {
            return false;
        }
        let Some(message) = self.message_by_id(id).filter(|m| m.version == version) else {
            return false;
        };
        self.edit_in_place(
            What::Message(id, version),
            message.body.clone(),
            files::originals(message),
            tx,
        );
        if let Some(editor) = &mut self.inplace {
            editor.files.selected.clone_from(&input.files);
            editor.text = files::editable(&input.prompt, &input.files);
            editor.text.set_caret(editor.text.text.len());
            editor.text.focused = true;
        }
        tx.scroll_key_to("in-place-row", 24.);
        true
    }

    fn answer_again(&mut self) {
        let Some(edit) = self.inplace.as_ref().filter(|e| e.ready()) else {
            return;
        };
        let What::Message(id, version) = edit.what else {
            return;
        };
        if self.jobs.len() >= 16 {
            self.note = Some("Stop a running agent before starting another.".into());
            return;
        }
        let owner = self.panes().find_map(|pane| {
            let thread = pane.target.thread?;
            let history = self.data.histories.get(&thread)?;
            history
                .messages
                .iter()
                .any(|m| m.id == id)
                .then_some((pane.number, thread))
        });
        let Some((number, thread)) = owner else {
            return;
        };
        if self.thread_running(thread) || self.switching_account(thread) || self.pending.write {
            self.note = Some("Wait for this turn to finish before editing.".into());
            return;
        }
        let draft = edit.body();
        let files = edit.files.changed().then(|| edit.files.selected.clone());
        self.activate(number);
        if self.active.queue.recovery_full() {
            self.note = Some("Review a paused message before sending.".into());
            return;
        }
        if let Some(edit) = &mut self.inplace {
            edit.saving = true;
        }
        self.write(Change::Resend(thread, id, version, draft, files));
    }

    fn look_back(&mut self, depth: u32) {
        let Some(edit) = self.inplace.as_mut() else {
            return;
        };
        if depth == 0 {
            edit.earlier = None;
            return;
        }
        let What::Message(id, version) = edit.what else {
            return;
        };
        let asked = self
            .worker
            .as_ref()
            .map(|w: &Worker| w.history(id, version, depth));
        if let Some(Err(error)) = asked {
            self.note = Some(error.to_string());
        }
    }

    pub fn accept_history(
        &mut self,
        id: i64,
        version: i64,
        result: Result<omarchycode::Revision, String>,
    ) {
        let Some(edit) = self
            .inplace
            .as_mut()
            .filter(|e| e.what == What::Message(id, version))
        else {
            return;
        };
        match result {
            Ok(earlier) => edit.earlier = Some(earlier),
            Err(error) => self.note = Some(error),
        }
    }

    /// Closes the editor once its change is saved.
    pub fn edited_in_place(&mut self, done: &Done) {
        if matches!(done, Done::Saved | Done::Start(..))
            && self.inplace.as_ref().is_some_and(|e| e.saving)
        {
            self.inplace = None;
        }
    }

    /// The change was refused, so the words stay open for another try.
    pub fn refused_in_place(&mut self) {
        if let Some(edit) = &mut self.inplace {
            edit.saving = false;
        }
    }

    fn in_place_key(&mut self, ev: &rune::KeyEvent, reply: bool, tx: &mut Tx) -> bool {
        match ev.key {
            Key::Escape => self.leave_in_place(tx),
            Key::Enter if !reply && (ev.mods.cmd || !ev.mods.shift) => self.send_in_place(tx),
            Key::Enter if ev.mods.cmd => self.save_in_place(tx),
            _ => return false,
        }
        true
    }

    /// The editor in place of a person's bubble.
    pub fn bubble_editor(&self, edit: &InPlace) -> El {
        let c = self.data.colors;
        let width = (self.column_width() * 0.8).min(900.);
        row()
            .key("in-place-row")
            .w_full()
            .max_w(self.column_width())
            .justify_end()
            .child(el().w(28.))
            .child(
                self.editor_card(edit, false)
                    .grow(1.)
                    .max_w(width)
                    .radius(c.round(16.))
                    .fill(c.bubble),
            )
    }

    /// The editor in place of an agent's reply.
    pub fn reply_editor(&self, edit: &InPlace) -> El {
        let c = self.data.colors;
        self.editor_card(edit, true)
            .w_full()
            .radius(c.round(12.))
            .fill(c.text.alpha(0.03))
    }

    /// The editor for a message, when that is the one being changed.
    pub fn message_editor(&self, message: &omarchycode::Message) -> Option<El> {
        let edit = self
            .inplace
            .as_ref()
            .filter(|e| matches!(e.what, What::Message(id, _) if id == message.id))?;
        Some(if message.role == "user" {
            self.bubble_editor(edit)
        } else {
            self.reply_editor(edit)
        })
    }

    fn editor_card(&self, edit: &InPlace, reply: bool) -> El {
        let c = self.data.colors;
        let body = if let Some(earlier) = &edit.earlier {
            col()
                .w_full()
                .gap(6.)
                .child(
                    text(earlier.body.clone())
                        .font(self.message_style())
                        .color(c.muted)
                        .wrap_anywhere()
                        .selectable(true)
                        .w_full(),
                )
                .children((!earlier.files.is_empty()).then(|| {
                    text(earlier.files.join(" · "))
                        .font(CAPTION)
                        .color(c.muted)
                        .wrap_anywhere()
                }))
        } else {
            let field = text_input(&edit.text, self.message_style())
                .key(FIELD)
                .label("Message")
                .placeholder("Message", c.muted)
                .color(c.text)
                .wrap_anywhere()
                .w_full()
                .on_edit_opt(|s: &mut Self| s.inplace.as_mut().map(|e| &mut e.text))
                .on_input_key(move |s: &mut Self, ev, tx| s.in_place_key(ev, reply, tx))
                .disabled(edit.saving);
            if reply {
                field
            } else {
                field
                    .pill_style(move |id| crate::inline::chip(id, c))
                    .on_input_paste(Self::paste_edit_files)
            }
        };
        let card = col()
            .key("in-place-card")
            .min_w(0.)
            .shrink()
            .padding(12.)
            .gap(10.)
            .border(1., c.accent.alpha(0.55))
            .child(body);
        let card = if reply || edit.earlier.is_some() {
            card
        } else {
            card.children(self.edit_file_list(edit))
                .on_drop_files(Self::drop_edit_files)
        };
        card.child(self.editor_tools(edit, reply))
    }

    fn edit_clip(&self, edit: &InPlace) -> El {
        tool(
            "in-place-attach",
            "Attach images or files",
            Icon::Clip,
            self.data.colors,
            Action::InPlace(Input::Attach),
        )
        .disabled(edit.saving)
    }

    fn editor_tools(&self, edit: &InPlace, reply: bool) -> El {
        let c = self.data.colors;
        let act = |key: &str, label: &'static str, input| {
            button(format!("in-place-{key}"), label, c, Action::InPlace(input))
                .h(28.)
                .px(10.)
                .radius(c.soft(8.))
        };
        let quiet = |key: &str, label: &'static str, input| {
            act(key, label, input).child(text(label).font(LABEL).color(c.muted))
        };
        let mut bar = row()
            .w_full()
            .center_y()
            .gap(4.)
            .flex_wrap()
            .children((!reply && edit.earlier.is_none()).then(|| self.edit_clip(edit)))
            .children(self.version_steps(edit))
            .child(el().grow(1.));
        if edit.earlier.is_some() {
            return bar.child(quiet("return", "Back to editing", Input::Back(0)));
        }
        bar = bar.child(quiet("cancel", "Cancel", Input::Cancel).disabled(edit.saving));
        let (key, label, action) = if reply {
            if matches!(edit.what, What::Message(..)) && !edit.unsaved() {
                bar = bar.child(quiet("again", "Answer again", Input::Again));
            }
            ("save", "Save", Input::Save)
        } else {
            let help = if matches!(edit.what, What::Queued(..)) {
                "Save in queue"
            } else {
                "Save without sending"
            };
            bar = bar.child(
                quiet("save", "Save", Input::Save)
                    .help(help)
                    .disabled(!edit.ready()),
            );
            ("again", "Send", Input::Again)
        };
        bar.child(
            act(key, label, action)
                .fill(c.accent)
                .hover(c.accent.mix(c.text, 0.09))
                .disabled(
                    !edit.ready()
                        || (edit.text.text.trim().is_empty() && edit.files.selected.is_empty()),
                )
                .child(text(label).font(LABEL).color(c.ink())),
        )
    }

    pub fn prompt_steps(&self, pane: &crate::Pane, current: i64, busy: bool) -> Option<El> {
        let thread = pane.target.thread?;
        let versions = self.data.histories.get(&thread)?.versions.get(&current)?;
        let c = self.data.colors;
        let arrow = |key: &str, label, icon, to: Option<i64>| {
            to.map(|next| {
                let input = Input::Select(thread, current, next);
                tool(
                    format!("version-{key}-{current}"),
                    label,
                    icon,
                    c,
                    Action::InPlace(input),
                )
                .disabled(busy || self.inplace.is_some())
            })
        };
        Some(
            row()
                .center_y()
                .children(arrow(
                    "previous",
                    "Restore previous conversation version",
                    Icon::Back,
                    versions.previous,
                ))
                .child(
                    text(format!("{}/{}", versions.position, versions.total))
                        .font(CAPTION)
                        .color(c.muted),
                )
                .children(arrow(
                    "next",
                    "Restore next conversation version",
                    Icon::Chevron,
                    versions.next,
                )),
        )
    }

    /// Steps through what the message said before its edits.
    fn version_steps(&self, edit: &InPlace) -> Option<El> {
        let What::Message(id, _) = edit.what else {
            return None;
        };
        if !self.message_by_id(id).is_some_and(|m| m.edited) {
            return None;
        }
        let c = self.data.colors;
        let (depth, total) = edit
            .earlier
            .as_ref()
            .map_or((0, None), |e| (e.depth, Some(e.total)));
        let label = total.map_or_else(
            || "Earlier versions".to_owned(),
            |total| {
                let at = total.saturating_sub(depth).saturating_add(1);
                format!("Version {at} of {total}")
            },
        );
        let last = total.is_some_and(|total| depth >= total);
        Some(
            row()
                .center_y()
                .gap(2.)
                .children((!last).then(|| {
                    tool(
                        "in-place-older",
                        "Older version",
                        Icon::Back,
                        c,
                        Action::InPlace(Input::Back(depth.saturating_add(1))),
                    )
                }))
                .children((depth > 0).then(|| {
                    tool(
                        "in-place-newer",
                        "Newer version",
                        Icon::Chevron,
                        c,
                        Action::InPlace(Input::Back(depth.saturating_sub(1))),
                    )
                }))
                .child(text(label).font(CAPTION).color(c.muted)),
        )
    }
}
