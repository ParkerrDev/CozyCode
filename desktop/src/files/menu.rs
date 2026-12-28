//! What the paperclip offers, as T3 Code's: files, a folder, a secret.
use super::{Input, Studio};
use crate::{
    Action, PaneAction,
    controls::{Icon, LABEL, button},
    layout::Pane,
};
use rune::{Align, El, FileDialogOptions, Side, Tx, col, text};

const WIDTH: f32 = 160.;

impl Studio {
    /// The paperclip. It opens a menu when there is more than files to choose.
    pub fn attach_button(&self, pane: &Pane) -> El {
        let act = |input| Action::InPane(pane.number, PaneAction::File(input));
        if self.is_away(pane) {
            return self.prompt_tool(
                pane,
                ("attach", "Attach files"),
                Icon::Clip,
                act(Input::Select),
            );
        }
        let help = if self.keep.ready() {
            "Attach"
        } else {
            "Attach files or a folder"
        };
        self.prompt_tool(pane, ("attach", help), Icon::Clip, act(Input::Menu))
            .has_popup(rune::HasPopup::Menu)
            .expanded(self.files_ui.menu == Some(pane.number))
    }

    pub fn attach_menu(&self) -> Option<El> {
        let n = self.files_ui.menu.filter(|_| self.panel.is_none())?;
        self.pane(n)?;
        let c = self.data.colors;
        let secret = ("Secret…", Icon::Key, Input::Secret);
        let offered = [
            ("Files…", Icon::File, Input::Select),
            ("Folder…", Icon::Folder, Input::Folder),
        ];
        let secret = self.keep.ready().then_some(secret);
        let rows = offered.into_iter().chain(secret);
        let rows = rows.enumerate().map(|(at, (words, icon, input))| {
            let act = Action::InPane(n, PaneAction::File(input));
            button(format!("attach-{at}"), words, c, act)
                .role("menuitem")
                .w_full()
                .h(30.)
                .px(8.)
                .gap(9.)
                .child(icon.draw(15., c.muted))
                .child(text(words).font(LABEL).color(c.text).grow(1.))
        });
        let menu = c
            .popover(col().key("attach-menu").w(WIDTH).padding(5.).gap(1.))
            .role("menu")
            .label("Attach")
            .modal_tx(true, |s: &mut Self, _| s.files_ui.menu = None)
            .children(rows.collect::<Vec<_>>());
        let place = (Side::Top, Align::Start, 6.);
        Some(self.attach(menu, format!("pane-{n}/attach"), place))
    }

    /// Asks for files and takes copies of them.
    pub(super) fn select_files(&self, tx: &mut Tx) {
        let (n, target) = (self.active.number, self.active.target);
        let options = FileDialogOptions {
            title: "Attach files".into(),
            ..FileDialogOptions::default()
        };
        tx.open_files(options, move |s: &mut Self, result, _| match result {
            Ok(Some(files)) => {
                if s.active.number != n
                    || s.active.target != target
                    || s.panel.is_some()
                    || s.pending.quit
                {
                    s.note = Some("Conversation changed. Choose the files again.".into());
                } else {
                    s.attach_files(files);
                }
            }
            Ok(None) => (),
            Err(error) => s.note = Some(error.to_string()),
        });
    }

    /// Asks for a folder and names it in the prompt.
    pub(super) fn select_folder(&self, tx: &mut Tx) {
        let (n, target) = (self.active.number, self.active.target);
        let options = FileDialogOptions {
            title: "Attach a folder".into(),
            directory: self.working_folder().map(Into::into),
            ..FileDialogOptions::default()
        };
        tx.open_folder(options, move |s: &mut Self, result, tx| match result {
            Ok(Some(folder)) if s.pane(n).is_some_and(|p| p.target == target) => {
                s.name_folder(n, &folder, tx);
            }
            Ok(Some(_)) => {
                s.note = Some("Conversation changed. Choose the folder again.".into());
            }
            Ok(None) => (),
            Err(error) => s.note = Some(error.to_string()),
        });
    }

    pub(super) fn name_folder(&mut self, n: u8, folder: &std::path::Path, tx: &mut Tx) {
        if self.name_path(n, folder, true) {
            self.draft_changed(tx);
            self.focus_editor(tx);
        } else {
            self.note = Some("This folder's name cannot be written in a prompt.".into());
        }
    }
}
