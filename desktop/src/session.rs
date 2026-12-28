use crate::{
    Pane, Studio, Target,
    grid::Splits,
    layout::{DRAFT_LIMIT, SLOTS},
    reading::Reading,
};
use anyhow::{Context, Result, ensure};
use omarchycode::Client;
pub use omarchycode::Session;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize)]
struct Workspace {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    selections: BTreeMap<i64, omarchycode::QueuedSelection>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    stash: Vec<crate::drafts::Local>,
    open: Vec<SavedPane>,
    parked: Vec<SavedPane>,
    focus: u8,
    zoom: bool,
    sidebar: bool,
    #[serde(default)]
    display: crate::settings::Display,
    #[serde(default)]
    usage_metric: crate::statistics::Metric,
    #[serde(default)]
    usage_range: omarchycode::statistics::Range,
    #[serde(default)]
    speech: crate::speech::Preferences,
    #[serde(default)]
    cite_key: bool,
    #[serde(default)]
    dictation: crate::dictation::Prefs,
    #[serde(default)]
    models: omarchycode::interface::WindowModels,
    #[serde(default)]
    collapsed: std::collections::BTreeSet<i64>,
    splits: Splits,
    reading: BTreeMap<i64, Reading>,
}

#[derive(Serialize, Deserialize)]
struct SavedPane {
    number: u8,
    target: Target,
    provider: String,
    draft: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    files: Vec<omarchycode::DraftFile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    quotes: Vec<omarchycode::Citation>,
    #[serde(default)]
    organizer: bool,
    #[serde(default, skip_serializing_if = "crate::outbox::Queue::is_empty")]
    queue: crate::outbox::Queue,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    queue_after: Option<String>,
}

impl SavedPane {
    fn capture(app: &Studio, pane: &Pane) -> Self {
        Self {
            number: pane.number,
            target: pane.target,
            provider: pane.provider.clone(),
            draft: if pane.draft.text.trim().is_empty() {
                String::new()
            } else {
                crate::references::markdown(&pane.draft)
            },
            files: pane.files.clone(),
            quotes: pane.citations(),
            organizer: pane.organizer,
            queue: pane.queue.clone(),
            queue_after: app.queue_after(pane),
        }
    }

    fn restore(mut self, app: &Studio) -> Pane {
        self.queue.resume_after = self.queue_after;
        let provider = self
            .target
            .thread
            .and_then(|id| app.thread(id))
            .map_or(self.provider, |t| t.provider.clone());
        let mut draft = crate::references::restore(&self.draft, app.data.workspace);
        draft.set_caret(draft.text.len());
        Pane {
            number: self.number,
            target: self.target,
            provider,
            draft,
            files: self.files,
            organizer: self.organizer,
            queue: self.queue,
            incoming: Vec::new(),
            after_files: None,
            fresh: false,
            quotes: self.quotes.into_iter().map(Into::into).collect(),
        }
    }
}

/// Check the saved layout with the replacement build before the old one exits.
pub(crate) fn check_saved(file: &std::path::Path) -> Result<()> {
    use std::io::Read;
    let meta = file.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= 16 << 20,
        "Invalid window session"
    );
    let saved: Workspace = serde_json::from_reader(std::fs::File::open(file)?.take(16 << 20))?;
    saved.validate()
}

impl Workspace {
    fn validate(&self) -> Result<()> {
        ensure!(
            (1..=SLOTS.len()).contains(&self.open.len()) && self.parked.len() <= DRAFT_LIMIT,
            "Invalid saved pane count"
        );
        ensure!(
            self.open.iter().any(|p| p.number == self.focus),
            "Missing focused pane"
        );
        ensure!(self.stash.len() <= DRAFT_LIMIT, "Too many file prompts");
        for item in self.stash.iter().take(DRAFT_LIMIT) {
            item.validate()?;
        }
        for p in self
            .open
            .iter()
            .chain(&self.parked)
            .take(DRAFT_LIMIT.saturating_add(SLOTS.len()))
        {
            p.queue.validate(p.target.thread)?;
            ensure!(
                p.files.len() <= omarchycode::MAX_FILES,
                "Too many attached files"
            );
            ensure!(
                p.quotes.len() <= omarchycode::MAX_CITATIONS,
                "Too many saved quotes"
            );
            for q in p.quotes.iter().take(omarchycode::MAX_CITATIONS) {
                q.validate()?;
            }
            ensure!(SLOTS.contains(&p.number), "Invalid pane number");
        }
        for p in self.open.iter().take(SLOTS.len()) {
            let repeats = self
                .open
                .iter()
                .filter(|other| {
                    other.number == p.number
                        || (p.target.thread.is_some() && other.target.thread == p.target.thread)
                })
                .count();
            ensure!(repeats == 1, "Duplicate pane or thread in saved workspace");
        }
        Ok(())
    }

    fn apply(self, app: &mut Studio, shared: Vec<i64>, primary: bool) {
        app.shelf.local = self.stash;
        app.selector.queued = self.selections;
        app.sidebar = self.sidebar;
        app.display = self.display;
        app.accounts.statistics.metric = self.usage_metric;
        app.accounts.statistics.range = self.usage_range;
        app.speech.prefs = self.speech;
        app.citing.shortcut = self.cite_key;
        app.speech.dictation.prefs = self.dictation;
        app.prefs = self.models.values;
        app.collapsed = self
            .collapsed
            .into_iter()
            .take(crate::sidebar::FOLDS)
            .collect();
        app.splits = self.splits;
        app.reading = self.reading;
        for saved in self.parked.into_iter().take(DRAFT_LIMIT) {
            let pane = saved.restore(app);
            if pane.has_draft() {
                app.drafts.push(pane);
            }
        }
        let shared_changed = !self
            .open
            .iter()
            .filter_map(|p| p.target.thread)
            .eq(shared.iter().copied());
        if primary
            && shared_changed
            && self.open.iter().all(|pane| {
                pane.queue.is_empty()
                    && pane.draft.trim().is_empty()
                    && pane.files.is_empty()
                    && pane.quotes.is_empty()
            })
        {
            app.open_threads(shared);
            return;
        }
        app.expanded = self.zoom && self.open.len() > 1;
        app.places.set(self.open.iter().map(|p| p.number).collect());
        for saved in self.open.into_iter().take(SLOTS.len()) {
            let pane = saved.restore(app);
            if pane.number == self.focus {
                app.active = pane;
            } else {
                app.others.insert(pane.number, pane);
            }
        }
    }
}

impl Studio {
    pub fn restore(&mut self, initial: String) {
        if let Err(error) = self.load_workspace() {
            self.note = Some(format!("Could not restore desktop session. {error}"));
        }
        if !initial.is_empty() {
            self.launch_draft(initial);
        }
        self.active.draft.focused = true;
        self.track_threads();
    }

    fn load_workspace(&mut self) -> Result<()> {
        let Some(store) = self.store.clone() else {
            return Ok(());
        };
        let mut args = std::env::args_os().skip(1).peekable();
        if args.peek().is_some_and(|v| v == "--check-ui") {
            args.next();
        }
        let preferred = args
            .next()
            .filter(|v| v == "--resume-window")
            .and_then(|_| args.next()?.to_str()?.parse().ok());
        let session = Session::reserve_preferred(&store, Client::Desktop, preferred)?;
        let shared = store.layout()?;
        if let Some(saved) = session.load::<Workspace>()? {
            saved.validate()?;
            saved.apply(self, shared, session.primary);
        } else if session.primary {
            self.open_threads(shared);
        }
        self.session = Some(session);
        self.restore_interface();
        Ok(())
    }

    pub fn restore_interface(&mut self) {
        let Ok(saved) = &self.data.interface else {
            self.note = Some("Could not load model and chat preferences.".into());
            return;
        };
        self.prefs.clone_from(&saved.value.models);
        self.display.chat = saved.value.chat;
        self.display.wide = saved.value.wide;
        self.display.compact = saved.value.compact;
        self.display.recent = saved.value.recent;
    }

    pub fn change_interface(&mut self) {
        let (Some(store), Ok(snapshot)) = (&self.store, &mut self.data.interface) else {
            self.note = Some("Model and chat preferences are unavailable.".into());
            return;
        };
        let next = omarchycode::interface::Interface {
            models: self.prefs.clone(),
            chat: self.display.chat,
            wide: self.display.wide,
            compact: self.display.compact,
            recent: self.display.recent,
        };
        match store.save_interface(snapshot.revision, &next) {
            Ok(revision) => {
                snapshot.revision = revision;
                snapshot.value = next;
            }
            Err(e) => {
                self.restore_interface();
                self.note = Some(e.to_string());
                self.refresh();
            }
        }
    }

    pub fn draft_changed(&mut self, tx: &mut rune::Tx) {
        self.recall.reset();
        self.style_drafts();
        self.sync_suggest();
        self.schedule_session_save(tx);
    }

    pub(crate) fn schedule_session_save(&mut self, tx: &mut rune::Tx) {
        if self.session.is_some() {
            self.pending.draft_save.edited();
            if let Some(wait) = self.pending.draft_save.wait() {
                tx.wake_after(wait);
            }
        }
    }

    pub fn poll_draft_save(&mut self, tx: &mut rune::Tx) -> bool {
        const WARNING: &str = "Draft changes are only in this window. Retrying.";
        let Some(wait) = self.pending.draft_save.wait() else {
            return false;
        };
        if self.pending.quit {
            return false;
        }
        if !wait.is_zero() {
            tx.wake_after(wait);
            return false;
        }
        if let Err(error) = self.save_workspace() {
            self.note = Some(format!("{WARNING} {error}"));
            self.pending.draft_save.failed();
            if let Some(delay) = self.pending.draft_save.wait() {
                tx.wake_after(delay);
            }
            return true;
        }
        if self
            .note
            .as_deref()
            .is_some_and(|note| note.starts_with(WARNING))
        {
            self.note = None;
            return true;
        }
        false
    }

    pub fn save_workspace(&self) -> Result<()> {
        let workspace = Workspace {
            stash: self.shelf.local.clone(),
            selections: self.selector.queued.clone(),
            open: self.panes().map(|p| SavedPane::capture(self, p)).collect(),
            parked: self
                .drafts
                .iter()
                .filter(|p| p.has_draft())
                .map(|p| SavedPane::capture(self, p))
                .collect(),
            focus: self.active.number,
            zoom: self.expanded,
            sidebar: self.sidebar,
            display: self.display,
            usage_metric: self.accounts.statistics.metric,
            usage_range: self.accounts.statistics.range,
            speech: self.speech.prefs.clone(),
            cite_key: self.citing.shortcut,
            dictation: self.speech.dictation.prefs,
            models: omarchycode::interface::WindowModels {
                imported_t3: true,
                values: self.prefs.clone(),
            },
            collapsed: self.collapsed.clone(),
            splits: self.splits,
            reading: self.reading.clone(),
        };
        workspace.validate()?;
        self.session
            .as_ref()
            .context("Desktop session unavailable")?
            .save(&workspace)?;
        self.pending.draft_save.saved();
        Ok(())
    }
}
