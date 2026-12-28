//! What a prompt can ask of the thread itself, as in T3 Code: a side chat
//! (`/side`, `/btw`), a fresh session (`/clear`) and a fork (`/fork`).
use crate::{
    Action, Pane, Studio, Target,
    controls::{BADGE, CAPTION, Icon, LABEL, small},
    layout::SLOTS,
    threads,
};
use omarchycode::story::Kind;
use rune::{El, Tx, col, row, text};
use std::ops::Range;

/// What the app does with a prompt instead of sending it.
#[derive(Debug, PartialEq, Eq)]
enum Asked {
    Side(Range<usize>),
    Clear,
    Fork,
}

/// Reads `/side question`, `/btw question`, `/clear` and `/fork`. A side
/// question is the part of the text after the command.
fn asked(words: &str) -> Option<Asked> {
    let lead = words.len().saturating_sub(words.trim_start().len());
    match words.trim() {
        "/clear" => return Some(Asked::Clear),
        "/fork" => return Some(Asked::Fork),
        _ => (),
    }
    let ends = |rest: &str| rest.is_empty() || rest.starts_with(char::is_whitespace);
    let text = words.get(lead..)?;
    let mut rest = ["/side", "/btw"]
        .into_iter()
        .find_map(|name| text.strip_prefix(name).filter(|rest| ends(rest)))?;
    // A second `/btw` is a slip of the hand.
    if text.starts_with("/btw") {
        for _ in 0..16 {
            let Some(more) = rest.trim_start().strip_prefix("/btw").filter(|r| ends(r)) else {
                break;
            };
            rest = more;
        }
    }
    let question = rest.trim_start();
    Some(Asked::Side(
        words.len().saturating_sub(question.len())..words.len(),
    ))
}

impl Studio {
    /// Does what the prompt asks of the thread itself. False when the prompt
    /// is for the agent.
    pub fn send_aside(&mut self) -> bool {
        let Some(asked) = asked(&self.active.draft.text) else {
            return false;
        };
        let bare = self.active.files.is_empty() && self.active.quotes.is_empty();
        match asked {
            Asked::Side(question) => self.ask_beside(question),
            // Without a thread to start over, the agent's own command goes out.
            Asked::Clear if bare && self.can_start_over() => {
                self.clear_words();
                self.start_over(true);
            }
            Asked::Clear => return false,
            Asked::Fork if !bare => {
                self.note = Some("Remove attachments and quotes before forking.".into());
            }
            Asked::Fork => match self.active.target.thread.filter(|_| self.can_fork()) {
                Some(id) => {
                    self.clear_words();
                    self.write(crate::Change::Snapshot(id, None));
                }
                None => self.note = Some("There is no finished response to fork from.".into()),
            },
        }
        true
    }

    fn clear_words(&mut self) {
        self.typed_left(self.active.number, omarchycode::typed::End::Sent);
        self.active.draft.clear();
        self.end_suggest();
        self.pending.draft_save.edited();
    }

    /// Whether the next message begins a new session.
    pub fn start_over(&mut self, fresh: bool) {
        self.active.fresh = fresh;
    }

    pub fn fork_last(&mut self, tx: &mut Tx) {
        if let Some(id) = self.active.target.thread {
            self.act(Action::Thread(threads::Input::Fork(id)), tx);
        }
    }

    /// Asks beside the thread. The side chat knows what was said here so far,
    /// and this thread's agent works on.
    fn ask_beside(&mut self, question: Range<usize>) {
        if let Some(reason) = self.no_side_chat() {
            self.note = Some(reason.into());
            return;
        }
        let Some(number) = SLOTS.into_iter().find(|n| self.pane(*n).is_none()) else {
            self.note = Some("Close a pane to open a side chat.".into());
            return;
        };
        let words = crate::chips::markdown_in(&self.active.draft, question);
        let target = Target {
            thread: None,
            parent: self.active.target.thread,
            ..self.active.target
        };
        let mut pane = Pane::new(number, target, self.active.provider.clone());
        pane.draft = crate::chips::restore(&words, self.data.workspace);
        let end = pane.draft.text.len();
        pane.draft.set_selection(end, end);
        pane.files = std::mem::take(&mut self.active.files);
        pane.quotes = std::mem::take(&mut self.active.quotes);
        self.clear_words();
        let asks = pane.composing();
        self.open_pane(pane);
        self.chips.focus = true;
        if asks {
            self.send();
        }
    }

    /// A side chat that just opened takes the keyboard.
    pub fn poll_side_chat(&mut self, tx: &mut Tx) -> bool {
        let takes = std::mem::take(&mut self.chips.focus) && self.panel.is_none();
        if takes {
            self.focus_editor(tx);
        }
        takes
    }

    /// The look of a line between two messages, with its icon in the gutter.
    pub fn fresh_row(&self, thread: i64, message: i64) -> Option<El> {
        let story = &self.data.histories.get(&thread)?.story;
        story
            .iter()
            .find(|e| e.kind == Kind::FreshSession && e.after == Some(message))?;
        let c = self.data.colors;
        let icon = Icon::Eraser.draw(16., c.muted);
        Some(
            row()
                .key(format!("fresh-{message}"))
                .max_w(self.column_width())
                .w_full()
                .min_h(24.)
                .px(2.)
                .py(6.)
                .center_y()
                .gap(6.)
                .child(row().w(24.).h(24.).center().child(icon))
                .child(text("New session").font(LABEL).color(c.muted)),
        )
    }

    /// Says over the prompt that the next message starts a new session.
    pub fn fresh_banner(&self, pane: &Pane) -> Option<El> {
        if !pane.fresh {
            return None;
        }
        let c = self.data.colors;
        let n = pane.number;
        let words = col()
            .grow(1.)
            .min_w(0.)
            .shrink()
            .child(
                text("Your next message starts a fresh session")
                    .font(BADGE)
                    .color(c.text)
                    .truncate(),
            )
            .child(
                text("The agent won't see earlier messages in this thread.")
                    .font(CAPTION)
                    .color(c.muted)
                    .wrap(),
            );
        let keep = small(
            format!("pane-{n}/keep-session"),
            "Keep the current session",
            Icon::X,
            c,
            Action::KeepSession(n),
        );
        Some(
            self.drawer(row().key(format!("pane-{n}/fresh")))
                .w_full()
                .max_w((self.column_width() - 44.).max(240.))
                .center_y()
                .gap(8.)
                .pl(12.)
                .pr(6.)
                .py(6.)
                .child(Icon::Eraser.draw(16., c.muted))
                .child(words)
                .child(keep),
        )
    }

    /// The composer, with what is said over it in one piece.
    pub fn under_banner(&self, pane: &Pane, card: El) -> El {
        match self.fresh_banner(pane) {
            Some(banner) => self
                .stretched(pane, col())
                .center_y()
                .w_full()
                .child(banner)
                .child(card),
            None => card,
        }
    }

    pub fn keep_session(&mut self, number: u8) {
        if let Some(pane) = self.pane_mut(number) {
            pane.fresh = false;
        }
    }
}

#[cfg(test)]
mod tests;
