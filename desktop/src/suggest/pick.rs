//! What a picked row puts into the prompt, or does instead.
use super::{Input, What};
use crate::{Action, Panel, Studio};
use omarchycode::mentions::Kind;
use rune::Tx;

const UNREAD: &str =
    "Couldn't insert skill instructions. Choose a complete, readable local skill file.";

impl Studio {
    pub fn suggest_input(&mut self, input: Input, tx: &mut Tx) {
        match input {
            Input::Accept(turn, prefix, rest) => self.accept_hint(turn, &prefix, &rest, tx),
            Input::Pick(id) => self.pick_suggestion(&id, tx),
            Input::Skill(name) => {
                self.panel = None;
                let draft = &mut self.active.draft;
                let before = draft.text.get(..draft.focus).unwrap_or_default();
                let gap = if before.is_empty() || before.ends_with(char::is_whitespace) {
                    ""
                } else {
                    " "
                };
                draft.insert(&format!("{gap}${name} "));
                self.draft_changed(tx);
                self.focus_editor(tx);
            }
        }
    }

    /// Replaces the word at the caret, with the one space after it.
    fn complete(&mut self, start: usize, words: &str) {
        let draft = &mut self.active.draft;
        let mut end = draft.focus;
        if words.ends_with(' ') && draft.text.get(end..).is_some_and(|t| t.starts_with(' ')) {
            end = end.saturating_add(1);
        }
        draft.set_selection(start, end);
        draft.insert(words);
    }

    /// What a row points to, and what it is called in the prompt.
    fn mentioned(&mut self, what: &What, label: &str) -> Option<(Kind, String)> {
        Some(match what {
            What::Path(path, folder) => {
                if *folder {
                    self.saw_folder(path);
                }
                (Kind::Path(path.clone()), label.to_owned())
            }
            What::Skill(name, _) => (Kind::Skill(name.clone()), label.to_owned()),
            What::Thread(thread) => (Kind::Thread(self.thread_link(*thread)?), label.to_owned()),
            What::Machine(name) => (Kind::Machine(name.clone()), name.clone()),
            What::Mention(account, model) => {
                let kind = Kind::Model(account.clone(), model.clone());
                (kind, label.to_owned())
            }
            What::Pull(url, _) => (Kind::Pull(url.clone()), label.to_owned()),
            _ => return None,
        })
    }

    fn pick_suggestion(&mut self, id: &str, tx: &mut Tx) {
        let Some(trigger) = self.suggesting().cloned() else {
            return;
        };
        let Some(item) = self.suggest.items.iter().find(|i| i.id == id).cloned() else {
            return;
        };
        let start = trigger.start;
        if let What::Skill(name, _) = &item.what
            && self.expands(&trigger)
        {
            return self.spell_out(start, name);
        }
        if let Some((kind, name)) = self.mentioned(&item.what, &item.label) {
            let end = self.active.draft.focus;
            self.put_chip(start..end, &kind, &name);
        } else if !self.pick_command(start, item.what, tx) {
            return;
        }
        self.draft_changed(tx);
        self.focus_editor(tx);
    }

    /// Writes a command, or runs one of the app's. False when the prompt
    /// needs nothing more.
    fn pick_command(&mut self, start: usize, what: What, tx: &mut Tx) -> bool {
        match what {
            What::Command(name) => self.complete(start, &format!("/{name} ")),
            What::Goal => self.complete(start, "/goal "),
            What::Organize => {
                let draft = &self.active.draft;
                let rest = draft.text.get(draft.focus..).unwrap_or_default();
                self.complete(
                    start,
                    if rest.trim().is_empty() {
                        omarchycode::organize::DRAFT
                    } else {
                        "$organize-threads "
                    },
                );
            }
            What::Side | What::Btw if self.no_side_chat().is_some() => return false,
            What::Side => self.complete(start, "/side "),
            What::Btw => self.complete(start, "/btw "),
            What::Fork if !self.active.files.is_empty() || !self.active.quotes.is_empty() => {
                return false;
            }
            own => {
                self.complete(start, "");
                self.draft_changed(tx);
                self.run_own(&own, tx);
                return false;
            }
        }
        true
    }

    /// Puts what a skill says in the place of its name, unless the prompt
    /// changed while the file was read.
    fn spell_out(&mut self, start: usize, name: &str) {
        let known = self.known_abilities(&self.active.provider);
        let Some(skill) = known.and_then(|all| all.skills.iter().find(|s| s.name == name)) else {
            return;
        };
        let skill = skill.clone();
        let (number, target) = (self.active.number, self.active.target);
        let (before, end) = (self.active.draft.text.clone(), self.active.draft.focus);
        self.ask_still(
            move |_| skill.instructions(),
            move |s, words, tx| {
                let Ok(words) = words else {
                    s.note = Some(UNREAD.into());
                    return;
                };
                let pane = &s.active;
                if pane.number != number || pane.target != target || pane.draft.text != before {
                    return;
                }
                s.active.draft.set_selection(start, end);
                s.active.draft.insert(&format!("{words}\n"));
                s.draft_changed(tx);
                s.focus_editor(tx);
            },
        );
    }

    fn run_own(&mut self, command: &What, tx: &mut Tx) {
        match command {
            What::Model => self.show(Panel::Picker, tx),
            What::Secret => self.act(Action::Keep(crate::keep::Input::New), tx),
            What::Fork => self.fork_last(tx),
            What::Clear => {
                self.start_over(true);
                self.focus_editor(tx);
            }
            _ => (),
        }
    }

    /// Takes a press beside the menu and the prompt as leaving the menu.
    pub(super) fn left_suggest(&mut self, (x, y): (f32, f32)) {
        let [left, top, width, height] = self.suggest.card;
        let inside = x >= left && x <= left + width && y >= top && y <= top + height;
        if !inside {
            self.close_suggest();
        }
    }
}
