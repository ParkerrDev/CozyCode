//! Taking a file out of a draft, also when its text names it.
use super::{Input, Studio, Task, cards::names};
use crate::{
    Action, PaneAction,
    controls::{BODY, TITLE, button},
    worker::Change,
};
use omarchycode::{DraftFile, mentions};
use rune::{El, TextEdit, TextStyle, Tx, col, el, row, text};

/// Takes every chip of a file out of the text, each with one space beside it.
pub(crate) fn unnamed(draft: &mut TextEdit, reference: &str) {
    let mut found: Vec<_> = draft
        .pills()
        .filter(|(_, id)| {
            matches!(mentions::chip::of(id), Some((mentions::Kind::Image(r) | mentions::Kind::File(r), _)) if r == reference)
        })
        .map(|(range, _)| range)
        .collect();
    found.reverse();
    for range in found {
        let after = draft.text.get(range.end..);
        let before = draft.text.get(..range.start);
        let (start, end) = if after.is_some_and(|t| t.starts_with(' ')) {
            (range.start, range.end.saturating_add(1))
        } else if before.is_some_and(|t| t.ends_with(' ')) {
            (range.start.saturating_sub(1), range.end)
        } else {
            (range.start, range.end)
        };
        draft.set_selection(start, end);
        draft.insert("");
    }
}

impl Studio {
    pub(super) fn remove_file(&mut self, index: usize, sure: bool, tx: &mut Tx) {
        self.files_ui.asked = None;
        let Some(file) = self.active.files.get(index).cloned() else {
            return;
        };
        if names(&self.active, &file) {
            if !sure {
                self.files_ui.asked = Some((index, file));
                tx.focus("file-remove-confirm", false);
                return;
            }
            unnamed(&mut self.active.draft, file.reference());
            self.draft_changed(tx);
            self.focus_editor(tx);
        }
        self.write(Change::Files(Task::Remove(index, file)));
    }

    /// The question before an image that the text names is taken out.
    pub fn with_file_question(&self, root: El, width: f32, height: f32) -> El {
        let Some((index, file)) = &self.files_ui.asked else {
            return root;
        };
        let scrim = el()
            .key("file-remove-scrim")
            .w(width)
            .h(height)
            .pin(Some(0.), Some(0.), None, None)
            .fill(self.data.colors.background.alpha(0.6));
        root.child(self.animate_panel(scrim))
            .child(self.file_question(*index, file, width, height))
    }

    fn file_question(&self, index: usize, file: &DraftFile, width: f32, height: f32) -> El {
        let c = self.data.colors;
        let n = self.active.number;
        let act = |input| Action::InPane(n, PaneAction::File(input));
        let title = format!("Remove {} from the message?", file.name);
        let w = (width - 32.).min(448.);
        let cancel = button("file-remove-cancel", "Cancel", c, act(Input::Keep))
            .px(14.)
            .border(1., c.line)
            .child(text("Cancel").font(TITLE).color(c.text));
        let remove = button("file-remove-confirm", "Remove", c, act(Input::Drop(index)))
            .px(14.)
            .fill(c.error)
            .hover(c.error.mix(c.text, 0.12))
            .press(c.error.mix(c.background, 0.2))
            .child(text("Remove").font(TITLE).color(rune::Color::WHITE));
        let words = "It is referenced in your text; removing it also removes every reference.";
        self.pop_centred(
            c.popover(col().key("file-remove"))
                .role("alertdialog")
                .label(title.clone())
                .w(w)
                .padding(24.)
                .gap(12.)
                .pin(
                    Some((width - w) / 2.),
                    Some((height * 0.5 - 110.).max(16.)),
                    None,
                    None,
                )
                .modal_tx(true, |s: &mut Self, tx| {
                    s.file_action(Input::Keep, tx);
                })
                .child(
                    text(title)
                        .font(TextStyle::new(18., 610.))
                        .color(c.text)
                        .wrap(),
                )
                .child(text(words).font(BODY).color(c.muted).wrap())
                .child(el().h(4.))
                .child(
                    row()
                        .gap(8.)
                        .child(el().grow(1.))
                        .child(cancel)
                        .child(remove),
                ),
        )
    }
}
