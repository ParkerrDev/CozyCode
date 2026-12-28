//! Skills and MCP servers that are the same everywhere: the section in
//! Settings that shows the sync, starts one and says how servers start.
use crate::{
    Action, Event, Studio,
    controls::spinning,
    settings::rows::{Line, outline, section, toggle},
};
use omarchycode::sync::{self, Last};
use rune::{El, row};
use std::time::{Duration, Instant};

const FRESH: Duration = Duration::from_secs(60);
/// Problems shown. The rest are in the sync's own report.
const SHOWN: usize = 4;

#[derive(Default)]
pub struct State {
    /// None where this computer takes part in no sync, or before it was asked.
    now: Option<sync::State>,
    asked: Option<Instant>,
    running: bool,
}

#[derive(Clone, Copy)]
pub enum Input {
    Now,
    Lazy(bool),
    Library(bool),
}

pub type Reply = Result<Option<sync::State>, String>;

/// `mac and jarvis`.
fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn standing(last: Option<&Last>) -> String {
    let Some(last) = last else {
        return "Has not run on this computer yet.".into();
    };
    // The date says nothing on the day itself, and a minute is close enough.
    let at = last.at.get(..16).unwrap_or(&last.at);
    if last.reached.is_empty() {
        format!("No other computer answered. Last run {at}.")
    } else {
        format!("In step with {}. Last run {at}.", listed(&last.reached))
    }
}

impl Studio {
    pub fn read_sync(&mut self) {
        let fresh = self.sync.asked.is_some_and(|at| at.elapsed() < FRESH);
        if fresh || self.sync.running || !self.library_ui.interactive {
            return;
        }
        let Some(worker) = &self.worker else { return };
        let task = worker.task(|_| Event::Sync(sync::state().map_err(|e| e.to_string())));
        self.sync.asked = task.is_ok().then(Instant::now);
    }

    pub fn sync_input(&mut self, input: Input) {
        let Some(worker) = self.worker.as_ref().filter(|_| !self.sync.running) else {
            return;
        };
        let task = worker.task(move |_| {
            let done = match input {
                Input::Now => sync::now(),
                Input::Lazy(on) => sync::set_lazy(on),
                Input::Library(on) => sync::library(on),
            };
            Event::Sync(done.map(Some).map_err(|e| e.to_string()))
        });
        self.sync.running = task.is_ok();
        if let (Input::Lazy(on), Some(now)) = (input, &mut self.sync.now) {
            // Shown at once. The answer puts it right if that did not work.
            now.lazy = on;
        }
    }

    pub fn sync_reply(&mut self, reply: Reply) {
        self.sync.running = false;
        self.sync.asked = Some(Instant::now());
        match reply {
            Ok(state) => self.sync.now = state,
            Err(why) => {
                self.note = Some(why);
                self.sync.asked = None;
            }
        }
    }

    pub(crate) fn sharing_hint(&self) -> El {
        use crate::controls::{CAPTION, button};
        use crate::insight::{Input as Open, Tab};
        let c = self.data.colors;
        let lib = self
            .sync
            .now
            .as_ref()
            .and_then(|state| state.library.as_ref());
        let label = match lib {
            Some(local) if !local.enabled => "Set up sharing",
            Some(local) if !local.problems.is_empty() => "Check sharing",
            Some(_) => "Sharing on",
            None => "Sync settings",
        };
        let action = Action::Insight(Open::Show(Tab::Sync));
        row()
            .center_y()
            .gap(10.)
            .flex_wrap()
            .child(
                button("library-sharing", label, c, action)
                    .h(24.)
                    .child(rune::text(label).font(CAPTION).color(c.text)),
            )
            .child(
                rune::text("Switches apply to Codex, Claude and OpenCode chats.")
                    .font(CAPTION)
                    .color(c.muted)
                    .wrap(),
            )
    }

    fn library_rows(&self, lib: &sync::Library) -> Vec<El> {
        let c = self.data.colors;
        let mut rows = Vec::new();
        let title = "Share across agents";
        let info = if lib.enabled {
            format!(
                "{} skill folders · {} MCP clients · {}",
                lib.roots,
                lib.clients,
                lib.at.get(..16).unwrap_or(&lib.at)
            )
        } else {
            "Link local skills and share compatible MCP servers on this computer.".into()
        };
        let mut actions = row().center_y().gap(8.);
        if self.sync.running {
            actions = actions.child(spinning(15., c.muted));
        } else {
            if lib.enabled {
                actions = actions.child(outline(
                    "sync-library-now",
                    "Refresh",
                    c,
                    Action::Sync(Input::Library(true)),
                ));
            }
            actions = actions.child(toggle(
                "sync-library",
                title,
                lib.enabled,
                c,
                Action::Sync(Input::Library(!lib.enabled)),
            ));
        }
        rows.push(Line::new("sync-library-line", title, &info).show(c, actions));
        for (i, problem) in lib.problems.iter().take(SHOWN).enumerate() {
            rows.push(
                Line::new(&format!("local-issue-{i}"), "Needs a look", problem).show(c, row()),
            );
        }
        rows
    }

    pub fn sync_section(&self) -> Option<El> {
        let c = self.data.colors;
        let state = self.sync.now.as_ref()?;
        let mut rows = state
            .library
            .as_ref()
            .map_or_else(Vec::new, |lib| self.library_rows(lib));
        if state.library.is_some() && !state.enrolled {
            return Some(section(c, "On this computer", rows));
        }
        let button = if self.sync.running {
            row().w(84.).h(30.).center().child(spinning(15., c.muted))
        } else {
            outline("sync-now", "Sync now", c, Action::Sync(Input::Now))
        };
        let standing = standing(state.last.as_ref());
        let title = "Sync with other computers";
        rows.push(Line::new("sync-line", title, &standing).show(c, button));
        let problems = state.last.iter().flat_map(|l| &l.problems).filter(|p| {
            !state
                .library
                .as_ref()
                .is_some_and(|lib| lib.problems.contains(p))
        });
        for (at, problem) in problems.take(SHOWN).enumerate() {
            let key = format!("sync-problem-{at}");
            rows.push(Line::new(&key, "Needs a look", problem).show(c, row()));
        }
        let title = "Start MCP servers when they are used";
        let about = "Agents start faster, and a server nobody uses takes no memory. \
                     Off starts all of them with every agent.";
        rows.push(Line::new("sync-lazy-line", title, about).show(
            c,
            toggle(
                "sync-lazy",
                title,
                state.lazy,
                c,
                Action::Sync(Input::Lazy(!state.lazy)),
            ),
        ));
        Some(section(c, "Shared library", rows))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::open;
    use anyhow::Result;

    #[test]
    fn the_section_says_how_the_sync_stands() -> Result<()> {
        let names: Vec<String> = ["mac", "jarvis", "pi"].map(String::from).into();
        assert_eq!(listed(&names), "mac, jarvis and pi");
        let mut last = Last {
            at: "2026-12-23 19:21:47".into(),
            reached: names.into_iter().take(1).collect(),
            problems: vec!["jarvis did not answer".into()],
        };
        assert_eq!(
            standing(Some(&last)),
            "In step with mac. Last run 2026-12-23 19:21."
        );
        last.reached.clear();
        assert!(standing(Some(&last)).starts_with("No other computer answered."));
        let dir = tempfile::tempdir()?;
        let mut rt = open(&dir, (1420., 900.))?;
        assert!(rt.state.sync_section().is_none());
        rt.state.sync_reply(Ok(Some(sync::State {
            last: Some(last),
            lazy: true,
            enrolled: true,
            library: Some(sync::Library {
                enabled: true,
                clients: 4,
                roots: 3,
                ..sync::Library::default()
            }),
        })));
        rt.update(|s, tx| {
            s.set_section(crate::settings::Page::Skills);
            s.show(crate::Panel::Settings, tx);
        });
        rt.frame(0.);
        crate::check::click(&mut rt, "library-Sync")?;
        assert!(rt.state.sync_section().is_some());
        assert!(rt.find("sync-library").is_some() && rt.find("sync-library-now").is_some());
        assert!(rt.find("sync-lazy").is_some() && rt.find("sync-now").is_some());
        Ok(())
    }
}
