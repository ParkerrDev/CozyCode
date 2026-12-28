use super::{Event, Form, Input, Reply, Script, Studio, Summary, view::action};
use crate::controls::{Icon, LABEL, button, over_row, primary, small};
use rune::{El, TextEdit, Tx, col, el, row, text, text_input};

impl Studio {
    pub(super) fn edit_script(&mut self, index: Option<usize>, tx: &mut Tx) {
        let Some(summary) = self.current_summary() else {
            return;
        };
        let Ok(list) = &summary.scripts else { return };
        let old = index.and_then(|i| list.get(i));
        if self.tasks.workspace.saving || index.is_some() && old.is_none() {
            return;
        }
        self.tasks.workspace.form = Some(Form {
            folder: summary.folder.clone(),
            index,
            before: list.clone(),
            name: TextEdit::new(old.map_or_default(|s| s.name.clone())),
            command: TextEdit::new(old.map_or_default(|s| s.command.clone())),
        });
        self.tasks.workspace.menu = None;
        tx.focus("script-name", true);
        tx.scroll_into_view("script-editor");
    }

    pub(super) fn save_script(&mut self, delete: bool) {
        let Some(worker) = &self.worker else { return };
        let folder = self.card_folder();
        let state = &mut self.tasks.workspace;
        let Some(form) = state
            .form
            .as_ref()
            .filter(|f| Some(&f.folder) == folder.as_ref())
        else {
            return;
        };
        if state.saving {
            return;
        }
        let folder = form.folder.clone();
        let old = form.before.clone();
        let mut next = old.clone();
        let script = Script {
            name: form.name.text.trim().to_owned(),
            command: form.command.text.trim().to_owned(),
        };
        match form.index {
            Some(i) if delete && i < next.len() => {
                next.remove(i);
            }
            Some(i) if !delete => {
                let Some(entry) = next.get_mut(i) else { return };
                *entry = script;
            }
            None if !delete => next.push(script),
            _ => return,
        }
        let job = worker.task(move |store| {
            let result = store.save_scripts(folder.project, &folder.path, &old, &next);
            Event::Checkout(Box::new(Reply {
                saved: Some(result.map_err(|err| err.to_string())),
                summary: Summary::read(store, folder),
            }))
        });
        match job {
            Ok(()) => state.saving = true,
            Err(error) => self.note = Some(error.to_string()),
        }
    }

    pub(super) fn script_rows(&self, mut list: El) -> El {
        let summary = self.current_summary();
        if let Some(summary) = summary {
            if let Some(form) = self
                .tasks
                .workspace
                .form
                .as_ref()
                .filter(|f| f.folder == summary.folder)
            {
                return list.child(self.script_form(form));
            }
            let scripts = match &summary.scripts {
                Ok(scripts) => scripts,
                Err(reason) => {
                    return list.child(
                        self.workspace_line(
                            "scripts-error",
                            "Check project folder",
                            Icon::Alert,
                            Some(crate::Action::Show(crate::Panel::Folder)),
                        )
                        .help(reason.clone()),
                    );
                }
            };
            for (i, script) in scripts.iter().enumerate().take(64) {
                list = list.child(self.script_row(i, script));
            }
        }
        list.child(
            self.workspace_line(
                "script-add",
                "Add project script",
                Icon::Add,
                Some(action(Input::Edit(None))),
            )
            .disabled(summary.is_none() || self.tasks.workspace.saving),
        )
    }

    fn script_row(&self, i: usize, script: &Script) -> El {
        let c = self.data.colors;
        let edit = small(
            format!("script-edit-{i}"),
            "Edit script",
            Icon::Edit,
            c,
            action(Input::Edit(Some(i))),
        );
        let run = self
            .workspace_line(
                &format!("script-run-{i}"),
                &script.name,
                Icon::Play,
                Some(action(Input::Run(i))),
            )
            .help(script.command.clone())
            .grow(1.)
            .min_w(0.)
            .pr(32.);
        row()
            .hover_group()
            .child(run)
            .child(over_row(row().child(edit), false, c))
    }

    fn script_form(&self, form: &Form) -> El {
        let c = self.data.colors;
        let field = |key: &'static str, hint: &'static str, value: &TextEdit| {
            text_input(value, LABEL)
                .key(key)
                .label(hint)
                .placeholder(hint, c.muted)
                .single_line()
                .color(c.text)
                .h(30.)
                .px(7.)
                .w_full()
                .min_w(0.)
                .radius(c.round(7.))
                .border(1., if value.focused { c.signal } else { c.line })
                .disabled(self.tasks.workspace.saving)
        };
        let name = field("script-name", "Script name", &form.name)
            .on_edit_opt(|s: &mut Self| s.tasks.workspace.form.as_mut().map(|f| &mut f.name))
            .on_submit(|_: &mut Self, tx| tx.focus("script-command", false));
        let command = field("script-command", "Shell command", &form.command)
            .on_edit_opt(|s: &mut Self| s.tasks.workspace.form.as_mut().map(|f| &mut f.command))
            .on_submit(|s: &mut Self, _| s.save_script(false));
        let waiting = self.tasks.workspace.saving;
        let actions = row()
            .gap(4.)
            .center_y()
            .children(form.index.map(|_| {
                small(
                    "script-delete",
                    "Remove script",
                    Icon::Trash,
                    c,
                    action(Input::Delete),
                )
                .disabled(waiting)
            }))
            .child(el().grow(1.))
            .child(
                button("script-cancel", "Cancel", c, action(Input::Cancel))
                    .disabled(waiting)
                    .child(text("Cancel").font(LABEL).color(c.muted)),
            )
            .child(
                primary("script-save", "Save", c, action(Input::Save)).disabled(
                    waiting
                        || form.name.text.trim().is_empty()
                        || form.command.text.trim().is_empty(),
                ),
            );
        col()
            .key("script-editor")
            .gap(6.)
            .padding(6.)
            .child(name)
            .child(command)
            .child(actions)
    }
}
