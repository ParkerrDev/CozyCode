//! Up and Down browse sent prompts. Draft revisions stay in the undo history.
use crate::Studio;
use rune::{Cx, Key, KeyEvent, Mods};
use std::cell::Cell;

#[derive(Default)]
pub struct State {
    edges: Cell<Option<(bool, bool)>>,
    at: Option<Position>,
    request: u64,
    waiting: bool,
}

struct Position {
    pane: u8,
    thread: i64,
    id: i64,
    source: String,
    shown: String,
}

impl State {
    pub fn reset(&mut self) {
        self.at = None;
        self.waiting = false;
        self.request = self.request.saturating_add(1);
    }
}

impl Studio {
    /// Use the actual wrapped field, including chips and scrolled lines.
    pub fn observe_prompt_edges(&self, cx: &Cx<Self>) {
        let key = self.active.prompt();
        let edges = cx.caret(&key).zip(cx.window_layout(&key)).map(
            |([_, y, _, line], [_, top, _, height])| {
                let middle = y + line / 2.;
                (middle < top + line, middle > top + height - line)
            },
        );
        self.recall.edges.set(edges);
    }

    fn at_prompt_edge(&self, older: bool) -> bool {
        let pane = &self.active;
        let edit = &pane.draft;
        if !edit.focused
            || edit.anchor != edit.focus
            || edit.preedit().is_some()
            || !pane.incoming.is_empty()
            || !pane.files.is_empty()
            || !pane.quotes.is_empty()
            || self.panel.is_some()
            || self.menu_over(pane.number)
            || pane
                .target
                .thread
                .and_then(|id| self.jobs.get(&id))
                .is_some_and(|j| j.permission.is_some())
        {
            return false;
        }
        if edit.text.is_empty() {
            return true;
        }
        let Some((before, after)) = edit.text.split_at_checked(edit.focus) else {
            return false;
        };
        let (first, last) = self.recall.edges.get().unwrap_or((false, false));
        if older {
            before.is_empty() || first && !before.contains('\n')
        } else {
            after.is_empty() || last && !after.contains('\n')
        }
    }

    pub fn recall_key(&mut self, event: &KeyEvent) -> bool {
        let older = match event.key {
            Key::Up => true,
            Key::Down => false,
            _ => return false,
        };
        let Some(thread) = self.active.target.thread else {
            return false;
        };
        if event.mods != Mods::NONE || !self.at_prompt_edge(older) || self.worker.is_none() {
            return false;
        }
        let pane = self.active.number;
        let position =
            self.recall.at.as_ref().filter(|p| {
                p.thread == thread && p.pane == pane && p.shown == self.active.draft.text
            });
        if position.is_none() && (!older || !self.active.draft.text.is_empty()) {
            if !older {
                self.recall.reset();
            }
            return false;
        }
        if older && self.recall.waiting {
            return true;
        }
        let at = position.map(|p| p.id);
        let source = position.map_or_default(|p| p.source.clone());
        self.recall.request = self.recall.request.saturating_add(1);
        self.read_prompt((pane, thread), at, source, older);
        true
    }

    fn read_prompt(
        &mut self,
        (pane, thread): (u8, i64),
        at: Option<i64>,
        source: String,
        older: bool,
    ) {
        let shown = self.active.draft.text.clone();
        let request = self.recall.request;
        self.recall.waiting = true;
        self.ask_still(
            move |store| store.recall_prompt(thread, at, &source, older),
            move |s, answer, tx| {
                if request != s.recall.request {
                    return;
                }
                s.recall.waiting = false;
                if s.active.number != pane
                    || s.active.target.thread != Some(thread)
                    || shown != s.active.draft.text
                    || !s.at_prompt_edge(older)
                {
                    return;
                }
                let Some(next) = s.got(answer) else { return };
                let Some((id, source)) = next else {
                    if !older {
                        s.put_prompt("", tx);
                    }
                    return;
                };
                s.put_prompt(&source, tx);
                let edit = &mut s.active.draft;
                edit.set_caret(edit.text.len());
                let shown = edit.text.clone();
                s.close_suggest();
                s.recall.at = Some(Position {
                    pane,
                    thread,
                    id,
                    source,
                    shown,
                });
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{pump_until, workspace};
    use anyhow::{Context, Result};
    use rune::Runtime;

    fn press(rt: &mut Runtime<Studio>, key: Key) -> Result<()> {
        rt.key(KeyEvent {
            key,
            mods: Mods::NONE,
        });
        rt.settle_all();
        rt.frame(0.);
        pump_until(rt, |s| !s.recall.waiting)?;
        rt.frame(0.);
        Ok(())
    }

    fn prompts(words: &[&str]) -> Result<(tempfile::TempDir, Runtime<Studio>)> {
        let dir = tempfile::tempdir()?;
        let mut rt = workspace(&dir, 1)?;
        let thread = rt.state.active.target.thread.context("thread")?;
        let db = rusqlite::Connection::open(dir.path().join("state.db"))?;
        db.create_scalar_function(
            "reusable",
            1,
            rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC,
            |_| Ok(true),
        )?;
        for word in words {
            db.execute(
                "INSERT INTO messages(thread,role,body) VALUES(?,'user',?)",
                rusqlite::params![thread, word],
            )?;
        }
        rt.update(|s, tx| {
            s.setup(std::sync::Arc::new(|| {}));
            s.panel = None;
            s.focus_editor(tx);
            tx.settle();
        });
        rt.frame(0.);
        Ok((dir, rt))
    }

    #[test]
    fn arrows_skip_goal_and_repeated_prompts_and_return_to_blank() -> Result<()> {
        let (_dir, mut rt) = prompts(&["first", "second", "second", omarchycode::goal::GO_ON])?;
        for (key, text) in [
            (Key::Up, "second"),
            (Key::Up, "first"),
            (Key::Up, "first"),
            (Key::Down, "second"),
            (Key::Down, ""),
        ] {
            press(&mut rt, key)?;
            assert_eq!(rt.state.active.draft.text, text);
        }
        rt.paste("draft");
        press(&mut rt, Key::Up)?;
        assert_eq!(rt.state.active.draft.text, "draft");
        Ok(())
    }

    #[test]
    fn a_wrapped_prompt_moves_the_caret_before_browsing() -> Result<()> {
        let long = "many words ".repeat(60);
        let (_dir, mut rt) = prompts(&["earlier", &long])?;
        press(&mut rt, Key::Up)?;
        press(&mut rt, Key::Up)?;
        assert_eq!(rt.state.active.draft.text, long.trim());
        assert!(rt.state.active.draft.focus < long.trim().len());
        Ok(())
    }

    #[test]
    fn multiline_history_leaves_vertical_navigation_and_edits_alone() -> Result<()> {
        let (_dir, mut rt) = prompts(&["first", "two\nlines"])?;
        press(&mut rt, Key::Up)?;
        press(&mut rt, Key::Up)?;
        assert_eq!(rt.state.active.draft.text, "two\nlines");
        assert!(rt.state.active.draft.focus <= 3);
        press(&mut rt, Key::Up)?;
        assert_eq!(rt.state.active.draft.text, "first");
        rt.paste("!");
        press(&mut rt, Key::Down)?;
        assert_eq!(rt.state.active.draft.text, "first!");
        Ok(())
    }
}
