//! A prediction belongs to one completed reply. A late result cannot edit a draft.
use crate::{
    Action, Pane, Studio,
    controls::{CAPTION, button},
};
use omarchycode::switches::Switch;
use rune::{El, Key, KeyEvent, Mods, Tx, text};
use std::collections::BTreeMap;

type Turn = (i64, i64, i64);

#[derive(Default)]
pub(super) struct Next {
    replies: BTreeMap<Turn, Option<String>>,
    busy: bool,
    hidden: Option<(Turn, String)>,
}

fn suffix<'a>(line: &'a str, prefix: &str) -> Option<&'a str> {
    let (head, tail) = line.split_at_checked(prefix.len())?;
    (head.eq_ignore_ascii_case(prefix) && !tail.trim().is_empty()).then_some(tail)
}

impl Studio {
    fn offer_turn(&self) -> Option<Turn> {
        let pane = &self.active;
        let id = pane.target.thread?;
        let thread = self.thread(id)?;
        if thread.status != "idle"
            || thread.parent.is_some()
            || self.jobs.contains_key(&id)
            || self.panel.is_some()
            || pane.organizing()
            || self.is_away(pane)
            || pane.fresh
            || !pane.files.is_empty()
            || !pane.incoming.is_empty()
            || !pane.quotes.is_empty()
            || !pane.queue.is_empty()
            || self.shelf.open.is_some()
            || self.menu_over(pane.number)
            || self.pending.sending.is_some()
            || self.data.switch(Switch::Suggestions) == 0
        {
            return None;
        }
        let last = self.data.histories.get(&id)?.messages.last()?;
        (last.role == "assistant").then_some((id, last.id, last.version))
    }

    pub fn predict_prompt(&mut self) {
        if !self.library_ui.interactive
            || self.worker.is_none()
            || self.suggest.next.busy
            || !self.active.draft.text.is_empty()
            || self.effects.away
        {
            return;
        }
        let Some(turn) = self.offer_turn() else {
            return;
        };
        let next = &mut self.suggest.next;
        if next.replies.contains_key(&turn) {
            return;
        }
        if next.replies.len() >= 128 {
            next.replies.pop_first();
        }
        next.replies.insert(turn, None);
        next.busy = true;
        self.ask_still(
            move |store| store.follow_up(turn.0, turn.1),
            move |s, answer, _| {
                let next = &mut s.suggest.next;
                next.busy = false;
                if let Some(slot) = next.replies.get_mut(&turn) {
                    *slot = answer.ok().flatten();
                }
            },
        );
    }

    fn completion(&self) -> Option<(Turn, &str)> {
        let turn = self.offer_turn()?;
        let edit = &self.active.draft;
        if edit.preedit().is_some()
            || edit.anchor != edit.focus
            || edit.focus != edit.text.len()
            || edit.text.len() > 180
            || edit.text.contains('\n')
        {
            return None;
        }
        let next = &self.suggest.next;
        if next
            .hidden
            .as_ref()
            .is_some_and(|(at, line)| *at == turn && *line == edit.text)
        {
            return None;
        }
        if let Some(line) = next.replies.get(&turn).and_then(Option::as_deref)
            && let Some(rest) = suffix(line, &edit.text)
        {
            return Some((turn, rest));
        }
        if edit.text.trim().chars().take(3).count() < 3 {
            return None;
        }
        let history = self.data.histories.get(&turn.0)?;
        history
            .messages
            .iter()
            .rev()
            .take(80)
            .filter(|m| {
                m.role == "user"
                    && m.body.len() <= 180
                    && m.attachments.is_empty()
                    && !m.body.contains(['\n', '\u{fffc}'])
                    && m.body != omarchycode::goal::GO_ON
            })
            .find_map(|m| suffix(&m.body, &edit.text).map(|rest| (turn, rest)))
    }

    pub fn prompt_hint(&self, pane: &Pane) -> Option<El> {
        if pane.number != self.active.number {
            return None;
        }
        let (turn, rest) = self.completion()?;
        let c = self.data.colors;
        let accept = super::Input::Accept(turn, pane.draft.text.clone(), rest.to_owned());
        let mut hint = button(
            "accept-suggestion",
            format!("Accept suggestion: {rest}"),
            c,
            Action::Suggest(accept),
        )
        .h(21.)
        .px(5.)
        .gap(5.)
        .shrink()
        .min_w(0.)
        .help("Tab to insert, Escape to dismiss");
        if !pane.draft.text.is_empty() {
            hint = hint.child(
                text(format!("…{rest}"))
                    .font(CAPTION)
                    .color(c.muted)
                    .truncate()
                    .min_w(0.)
                    .shrink(),
            );
        }
        Some(hint.child(text("Tab").font(CAPTION).color(c.muted)))
    }

    pub fn predicted_placeholder(&self, pane: &Pane) -> Option<&str> {
        if pane.number != self.active.number || !pane.draft.text.is_empty() {
            return None;
        }
        self.completion().map(|(_, rest)| rest)
    }

    pub fn accept_hint(&mut self, turn: Turn, prefix: &str, rest: &str, tx: &mut Tx) {
        if self.active.draft.text == prefix && self.completion() == Some((turn, rest)) {
            self.active.draft.insert(rest);
            self.draft_changed(tx);
            self.focus_editor(tx);
        }
    }

    pub fn hint_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        if event.mods != Mods::NONE || !matches!(event.key, Key::Tab | Key::Escape) {
            return false;
        }
        let Some((turn, rest)) = self.completion() else {
            return false;
        };
        if event.key == Key::Escape {
            self.suggest.next.replies.insert(turn, None);
            self.suggest.next.hidden = Some((turn, self.active.draft.text.clone()));
        } else {
            let insertion = rest.to_owned();
            self.active.draft.insert(&insertion);
            self.draft_changed(tx);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use crate::{check::click, tests::fixture};
    use rune::Key;

    #[test]
    fn delayed_accept_cannot_replace_new_words_or_another_pane() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let mut rt = fixture(&dir, 2, 1)?;
        let turn = rt
            .state
            .offer_turn()
            .ok_or_else(|| anyhow::anyhow!("missing turn"))?;
        rt.update(|s, tx| {
            let offer = "Review the patch";
            s.suggest.next.replies.insert(turn, Some(offer.to_owned()));
            s.put_prompt("New words", tx);
            s.accept_hint(turn, "", offer, tx);
            assert_eq!(s.active.draft.text, "New words");
            s.activate(2);
            s.accept_hint(turn, "", offer, tx);
            assert_eq!(s.active.draft.text, "");
        });
        Ok(())
    }

    #[test]
    fn tab_completes_without_sending_and_escape_hides_the_offer() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let mut rt = fixture(&dir, 1, 2)?;
        rt.update(crate::Studio::focus_editor);
        rt.frame(0.);
        let turn = rt
            .state
            .offer_turn()
            .ok_or_else(|| anyhow::anyhow!("missing completed turn"))?;
        rt.update(|s, _| {
            s.suggest
                .next
                .replies
                .insert(turn, Some("Review the patch".into()));
        });
        rt.frame(0.);
        assert!(rt.find("accept-suggestion").is_some());
        rt.key(Key::Escape.into());
        rt.frame(0.);
        assert!(rt.find("accept-suggestion").is_none());
        rt.paste("pro");
        rt.frame(0.);
        rt.key(Key::Tab.into());
        rt.frame(0.);
        assert_eq!(rt.state.active.draft.text, "prompt 2");
        rt.update(|s, tx| {
            s.put_prompt("", tx);
            s.suggest.next.hidden = None;
            s.suggest
                .next
                .replies
                .insert(turn, Some("Review the patch".into()));
        });
        rt.frame(0.);
        click(&mut rt, "accept-suggestion")?;
        assert_eq!(rt.state.active.draft.text, "Review the patch");
        assert!(rt.state.jobs.is_empty());
        Ok(())
    }
}
