//! What a prompt points to, drawn as T3 Code's chips: an icon and a name in
//! the color of their kind, in the prompt and in messages that were sent.
mod draft;
mod look;
mod open;
mod said;
#[cfg(test)]
mod tests;
mod tone;

pub use draft::{markdown_in, place_files, put, restore, worded};
use look::Look;
pub use look::file_icon;
pub use open::{Input, Source};

use crate::Studio;
use rune::Waker;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

/// Paths looked at in one round, and those remembered.
const ROUND: usize = 64;
const HELD: usize = 2048;

/// What was drawn without being known yet.
#[derive(Default)]
struct Wanted {
    paths: BTreeSet<String>,
    pulls: BTreeSet<String>,
}

/// What a mentioned path turned out to be.
#[derive(Clone, Copy, Default)]
struct Seen {
    folder: bool,
    bytes: Option<u64>,
}

impl Seen {
    fn at(path: &str) -> Self {
        let found = std::fs::metadata(path).ok();
        Self {
            folder: found.as_ref().is_some_and(std::fs::Metadata::is_dir),
            bytes: found.filter(std::fs::Metadata::is_file).map(|m| m.len()),
        }
    }
}

#[derive(Default)]
pub struct State {
    wake: Option<Waker>,
    /// What the paths are, once somebody looked.
    seen: BTreeMap<String, Seen>,
    asked: BTreeSet<String>,
    wanted: RefCell<Wanted>,
    /// Drafts whose words were read for chips, by pane.
    read: BTreeMap<u8, draft::Basis>,
    /// The prompt takes the keyboard at the next look.
    pub focus: bool,
    card: Option<open::Card>,
    page: Option<open::Page>,
}

/// A path as the disk has it. Relative ones start at the working folder.
fn whole(path: &str, folder: Option<&str>) -> Option<String> {
    if let Some(rest) = path.strip_prefix("~/") {
        let home = std::env::var("HOME").ok()?;
        return Some(format!("{home}/{rest}"));
    }
    if path.starts_with('/') {
        return Some(path.to_owned());
    }
    Path::new(folder?).join(path).to_str().map(str::to_owned)
}

impl State {
    pub fn start(&mut self, wake: Waker) {
        self.wake = Some(wake);
    }

    fn want(&self, note: impl FnOnce(&mut Wanted)) {
        note(&mut self.wanted.borrow_mut());
        if let Some(wake) = &self.wake {
            wake();
        }
    }
}

impl Studio {
    /// What a mentioned path is. The first look at one is taken beside the
    /// window, and until then it counts as a file.
    fn seen(&self, path: &str, folder: Option<&str>) -> Seen {
        if path.ends_with('/') {
            return Seen {
                folder: true,
                bytes: None,
            };
        }
        let Some(path) = whole(path, folder) else {
            return Seen::default();
        };
        if let Some(known) = self.chips.seen.get(&path) {
            return *known;
        }
        if !self.chips.asked.contains(&path) && self.chips.asked.len() < HELD {
            self.chips.want(|w| {
                w.paths.insert(path);
            });
        }
        Seen::default()
    }

    /// A pull request was drawn that nothing is known about yet.
    fn want_pull(&self, url: &str) {
        let known = |w: &Wanted| w.pulls.contains(url);
        if !self.chips.asked.contains(url)
            && self.chips.asked.len() < HELD
            && !known(&self.chips.wanted.borrow())
        {
            self.chips.want(|w| {
                w.pulls.insert(url.to_owned());
            });
        }
    }

    /// A folder that was just picked, so it never shows as a file.
    pub fn saw_folder(&mut self, path: &str) {
        let folder = self.working_folder().map(str::to_owned);
        if let Some(path) = whole(path, folder.as_deref()) {
            let seen = Seen {
                folder: true,
                bytes: None,
            };
            self.chips.seen.insert(path, seen);
        }
    }

    /// Looks up what was drawn without being known.
    pub fn poll_chips(&mut self) -> bool {
        let wanted = std::mem::take(&mut *self.chips.wanted.borrow_mut());
        if !wanted.pulls.is_empty() {
            self.chips
                .asked
                .extend(wanted.pulls.into_iter().take(ROUND));
            self.read_pulls();
        }
        let paths: Vec<String> = wanted
            .paths
            .into_iter()
            .filter(|path| !self.chips.asked.contains(path))
            .take(ROUND)
            .collect();
        if paths.is_empty() || self.worker.is_none() {
            return false;
        }
        self.chips.asked.extend(paths.iter().cloned());
        self.ask_still(
            move |_| {
                let look = |path: String| {
                    let seen = Seen::at(&path);
                    (path, seen)
                };
                Ok(paths.into_iter().map(look).collect::<Vec<_>>())
            },
            |s, found, _| s.chips.seen.extend(found.unwrap_or_default()),
        );
        false
    }
}
