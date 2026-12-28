//! The live reset choices stay in this dialog. Never send a default response.
use super::{
    Input, Review,
    view::{act, outline},
};
use crate::{
    Studio,
    controls::{BODY, CAPTION, CODE, primary},
};
use omarchycode::{ClaudeMenu, ResetKey};
use rune::{El, Key, KeyEvent, ScrollSpec, Tx, col, el, row, text};
use std::time::Duration;

pub(super) enum Session {
    Review(Option<u64>),
    Menu(Box<ClaudeMenu>, String),
}

impl Studio {
    pub fn reset_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        let Some(review) = &self.accounts.limits.review else {
            return false;
        };
        let menu = matches!(review.claude, Some(Session::Menu(..)));
        match event.key {
            Key::Escape => self.limits(Input::Cancel, tx),
            Key::Up if menu => self.claude_select(ResetKey::Up),
            Key::Down if menu => self.claude_select(ResetKey::Down),
            Key::Enter if menu => self.claude_select(ResetKey::Choose),
            _ => return false,
        }
        true
    }

    pub(super) fn close_reset(&mut self) {
        let state = &mut self.accounts.limits;
        let Some(review) = state.review.as_ref() else {
            return;
        };
        if review.claude.is_some() && review.token.is_none() {
            if !matches!(review.claude, Some(Session::Menu(..))) {
                return;
            }
            state.review = None;
            self.accounts.next_usage = None;
            self.refresh();
        } else {
            state.review = None;
        }
    }

    pub(super) fn claude_select(&mut self, key: ResetKey) {
        let Some(review) = &mut self.accounts.limits.review else {
            return;
        };
        if let Some(Session::Menu(menu, view)) = review.claude.as_mut()
            && ClaudeMenu::interactive(view)
            && let Err(error) = menu.select(view, key)
        {
            self.note = Some(error.to_string());
        }
    }

    pub fn poll_reset(&mut self, tx: &mut Tx) -> bool {
        let state = &mut self.accounts.limits;
        let Some(review) = &mut state.review else {
            return false;
        };
        let Some(Session::Menu(menu, view)) = review.claude.as_mut() else {
            return false;
        };
        tx.wake_after(Duration::from_millis(75));
        match menu.update() {
            Ok(screen) if screen == view => return false,
            Ok(screen) if applied(screen) => {
                let name = review.name.clone();
                state.status = Some((name.clone(), "Claude applied the reset.".into()));
                state.review = None;
                self.accounts.next_usage = None;
                if let Some(worker) = &self.worker {
                    let _job = worker.task(move |store| {
                        let _limit = store.clear_account_limit(&name);
                        crate::Event::Refresh
                    });
                }
            }
            Ok(screen) => screen.clone_into(view),
            Err(error) => {
                state.status = Some((review.name.clone(), error.to_string()));
                state.review = None;
                self.accounts.next_usage = None;
                self.refresh();
            }
        }
        true
    }

    pub(super) fn claude_dialog(&self, width: f32, height: f32, review: &Review) -> El {
        let c = self.data.colors;
        let live = matches!(review.claude, Some(Session::Menu(..)));
        let w = (width - 32.).min(if live { 700. } else { 460. });
        let h = (height - 32.).min(if live { 620. } else { 274. });
        let title = format!("Claude · {}", review.name);
        let body = col()
            .gap(10.)
            .child(text(title).font(BODY).color(c.text).wrap())
            .child(
                text(review.account.clone())
                    .font(CAPTION)
                    .color(c.muted)
                    .wrap(),
            );
        let (body, buttons) = self.reset_choices(review, body);
        self.pop_centred(
            c.popover(col().key("limits-dialog"))
                .role("alertdialog")
                .label("Claude usage reset")
                .w(w)
                .h(h)
                .padding(20.)
                .gap(12.)
                .pin(Some((width - w) / 2.), Some((height - h) / 2.), None, None)
                .modal_tx(true, |s: &mut Self, tx| s.limits(Input::Cancel, tx))
                .child(
                    body.scroll(ScrollSpec::default())
                        .grow(1.)
                        .min_h(0.)
                        .shrink(),
                )
                .child(buttons),
        )
    }
    fn reset_choices(&self, review: &Review, mut body: El) -> (El, El) {
        let c = self.data.colors;
        let live = matches!(review.claude, Some(Session::Menu(..)));
        let starting = !live && review.token.is_none();
        let close = if live { "Close" } else { "Cancel" };
        let mut buttons = row().gap(8.).child(el().grow(1.)).child(
            outline("limits-cancel", close, c, act(Input::Cancel))
                .h(32.)
                .disabled(starting),
        );
        if let Some(Session::Menu(_, screen)) = review.claude.as_ref() {
            let message = if screen.is_empty() {
                "Waiting for Claude…"
            } else {
                screen
            };
            body = body.child(text(message.to_owned()).font(CODE).color(c.text).wrap());
            if ClaudeMenu::interactive(screen) {
                for (id, label, key) in [("up", "↑", ResetKey::Up), ("down", "↓", ResetKey::Down)]
                {
                    buttons = buttons.child(
                        outline(format!("reset-{id}"), label, c, act(Input::Select(key)))
                            .h(32.)
                            .w(36.),
                    );
                }
                buttons = buttons.child(primary(
                    "reset-select",
                    "Select",
                    c,
                    act(Input::Select(ResetKey::Choose)),
                ));
            }
        } else {
            body = body.child(text(held(review)).font(BODY).color(c.text).wrap())
                .child(text("Claude may apply a five-hour reset immediately or ask you to choose one. This cannot be undone.")
                    .font(BODY).color(c.muted).wrap());
            let label = if starting {
                "Starting…"
            } else {
                "Use one reset"
            };
            buttons = buttons.child(
                primary("limits-use-credit", label, c, act(Input::Confirm)).disabled(starting),
            );
        }
        (body, buttons)
    }
}

fn held(review: &Review) -> String {
    let Some(Session::Review(Some(n))) = &review.claude else {
        return "Claude hasn’t reported a reset balance.".into();
    };
    let noun = if *n == 1 { "reset" } else { "resets" };
    let mut line = format!("Last reported · {n} {noun}");
    if let Some(left) = review
        .expires
        .as_deref()
        .and_then(|s| super::time_until(s, super::now()))
        && let Some(when) = omarchycode::quota::span_until(left, 0)
    {
        line = format!("{line} · Expires in {when}");
    }
    line
}

fn applied(screen: &str) -> bool {
    screen.lines().take(24).any(|line| {
        let text = line.trim().trim_start_matches('⎿').trim_start();
        [
            "Reset used",
            "5-hour limit reset",
            "Weekly limits reset",
            "Limits reset",
            "Fable reset used",
        ]
        .iter()
        .any(|prefix| {
            text == *prefix
                || text
                    .strip_prefix(prefix)
                    .is_some_and(|s| s.starts_with(" · "))
        })
    })
}
