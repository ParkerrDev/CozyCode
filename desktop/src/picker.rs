mod catalog;
mod defaults;
mod switching;
pub use defaults::Defaults;
mod pool;
#[cfg(test)]
mod pool_tests;
mod render;
#[cfg(test)]
mod tests;
use crate::{Action, Change, Event, Panel, Studio};
pub use catalog::{Catalog, Choice, Preferences};
use omarchycode::Profile;
use rune::{Key, Tx};

#[derive(Clone, Debug)]
pub enum Destination {
    Pick(String, Option<String>, Option<String>),
    Restore(Box<omarchycode::QueuedSelection>),
}

#[derive(Default)]
pub struct Selector {
    pub(crate) queued: std::collections::BTreeMap<i64, omarchycode::QueuedSelection>,
    forcing: std::collections::BTreeMap<i64, Option<omarchycode::goal::Goal>>,
    pub keep_open: bool,
    pub available: Catalog,
    pub defaults: Defaults,
    pub plans: crate::models::plans::Plans,
    pub scores: crate::models::scores::Scores,
    pub sources: crate::models::sources::Sources,
    pub index: crate::models::index::State,
    pub slop: crate::models::slop::State,
    pub web: crate::models::web::State,
    loading: bool,
    pub(crate) catalog_at: Option<std::time::Instant>,
    /// The user asked for the list being read, so its outcome is worth a message.
    pub(crate) asked: bool,
    /// Accounts whose list could not be read since the picker last opened.
    pub(crate) failed: std::collections::BTreeSet<String>,
    hover: Option<String>,
    tab: Option<String>,
    cursor: Option<(String, String)>,
    query: String,
    level: Option<String>,
    listing: Listing,
    /// Accounts whose superseded models are unfolded.
    unfolded: std::collections::BTreeSet<String>,
}

/// What the open provider lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Listing {
    #[default]
    Models,
    All,
    Accounts,
}

#[derive(Clone)]
pub enum Input {
    Tab(Option<String>),
    All,
    /// Show or hide the accounts of the open provider.
    Accounts,
    /// The account to use for the open provider, or automatic.
    Account(Option<String>),
    /// Fold or unfold an account's superseded models.
    Legacy(String),
    Highlight(String, String),
    Select(String, String),
    Effort((String, String), String),
    Apply,
    Favorite(String, String),
    Hide(String, String),
    Add(String),
    Remove(String, String),
    Refresh,
    Sources(crate::models::sources::Step),
    /// The Artificial Analysis chart.
    Index(crate::models::index::Step),
    /// The Slopalytics charts.
    Slop(crate::models::slop::Step),
    /// The sites drawn in the page.
    Web(crate::models::web::Step),
    Plans,
    Plan(crate::models::plans::Command),
}

impl Selector {
    pub(crate) fn loading(&self) -> bool {
        self.loading
    }
}

impl Studio {
    pub fn read_catalog(&mut self) {
        let Some(worker) = &self.worker else { return };
        if self.selector.loading {
            return;
        }
        let profiles = self.data.profiles.clone();
        let live = self.library_ui.interactive;
        match worker.task(move |store| {
            // T3 Code's list of current models: fetched at most hourly, and
            // the newest copy on this computer until then.
            omarchycode::manifest::load(store.directory());
            if live {
                let _fresh = omarchycode::manifest::refresh(store.directory());
            }
            Event::Catalog(
                profiles.clone(),
                catalog::read(&profiles),
                defaults::read(&profiles),
            )
        }) {
            Ok(()) => self.selector.loading = true,
            Err(e) => self.note = Some(e.to_string()),
        }
    }

    pub fn accept_catalog(
        &mut self,
        profiles: &[omarchycode::Profile],
        available: Catalog,
        defaults: Defaults,
    ) {
        self.selector.loading = false;
        if self.data.profiles == profiles {
            self.selector.catalog_at = Some(std::time::Instant::now());
            self.load_scores();
            self.selector.defaults = defaults;
            self.saw_lists("cache", &available);
            for (name, models) in available {
                self.selector.available.entry(name).or_insert(models);
            }
            self.refresh_presets();
            self.ensure_native_models();
        } else {
            self.selector.available.clear();
            self.read_catalog();
        }
    }

    pub fn open_picker(&mut self, tx: &mut Tx) {
        self.selector.keep_open = false;
        self.selector.failed.clear();
        self.load_scores();
        let favorites = self.prefs.favorites.iter().any(|(p, id)| {
            self.can_pick(p)
                && self.data.profiles.iter().any(|a| {
                    &a.name == p && {
                        let models = self.catalog_for(a);
                        models.iter().any(|m| &m.id == id && !self.hides(m))
                    }
                })
        });
        let active = &self.active.provider;
        let face = self.pool_of(active).and_then(|p| self.pool_face(&p));
        let tab = (!favorites).then(|| face.unwrap_or_else(|| active.clone()));
        if self.selector.available.is_empty() {
            self.read_catalog();
        }
        // A thread on a superseded model still finds it where it is.
        self.selector.unfolded.clear();
        let active = self.active.provider.clone();
        let current = self
            .account_models(&active)
            .into_iter()
            .any(|m| self.folded(&m) && self.current_choice(&m));
        if current {
            self.selector.unfolded.insert(active);
        }
        self.pick_tab(tab, tx);
    }

    fn pick_tab(&mut self, tab: Option<String>, tx: &mut Tx) {
        self.selector.hover = None;
        self.selector.tab = tab;
        self.selector.listing = Listing::Models;
        self.selector.cursor = None;
        self.selector.level = None;
        if self.panel != Some(Panel::Picker) {
            return;
        }
        self.field.clear();
        tx.focus("picker-filter", false);
        tx.scroll_to_instant("picker-entries", 0., 0.);
        self.ensure_native_models();
    }

    pub fn picker_shortcut(&mut self, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
        if self.panel != Some(Panel::Picker) {
            return false;
        }
        match event.key {
            Key::Command(digit @ '1'..='9') => {
                let index = digit
                    .to_digit(10)
                    .and_then(|n| usize::try_from(n).ok())
                    .unwrap_or_default()
                    .saturating_sub(1);
                if !self.pick_busy()
                    && let Some(choice) = self.choices().get(index)
                {
                    self.commit_pick(choice, tx);
                }
            }
            Key::Up | Key::Down if event.mods.cmd && event.mods.shift && !event.mods.alt => {
                if self.pick_busy() {
                    return true;
                }
                let pools: Vec<String> = self.pools();
                let faces = pools.iter().filter_map(|p| self.pool_face(p));
                let tabs = std::iter::once(None)
                    .chain(faces.filter(|name| self.can_pick(name)).map(Some))
                    .collect::<Vec<_>>();
                let pool = |name: &Option<String>| name.as_ref().and_then(|n| self.pool_of(n));
                let open = pool(&self.selector.tab);
                let current = tabs
                    .iter()
                    .position(|t| pool(t) == open)
                    .unwrap_or_default();
                let next = step(
                    current,
                    tabs.len().saturating_sub(1),
                    event.key == Key::Down,
                );
                if let Some(tab) = tabs.get(next) {
                    self.select_provider(tab.clone(), tx);
                    let key = tab
                        .as_ref()
                        .map_or_else(|| "favorites".into(), |v| format!("tab-{v}"));
                    tx.scroll_into_view(key);
                }
            }
            _ => return false,
        }
        true
    }

    fn enabled(&self, name: &str) -> bool {
        self.data.overview.providers.iter().any(|p| p.name == name)
    }
    fn transfers_to(&self, provider: &str) -> bool {
        matches!(
            self.panel,
            Some(Panel::Picker | Panel::Presets | Panel::Models)
        ) && self.can_transfer_to(provider)
    }

    /// Auto and the slider must see the same destinations before any panel opens.
    pub(crate) fn can_transfer_to(&self, provider: &str) -> bool {
        self.active.provider != provider
            && self.active.target.parent.is_none()
            && self.active.target.thread.is_some_and(|id| {
                self.thread(id).is_some_and(|t| t.parent.is_none())
                    && self
                        .data
                        .histories
                        .get(&id)
                        .is_some_and(|h| !h.messages.is_empty())
            })
    }
    /// The active thread's handoff that nothing was sent after yet.
    pub(crate) fn pending_handoff(&self) -> Option<&omarchycode::Transfer> {
        let id = self.active.target.thread?;
        let history = self
            .data
            .histories
            .get(&id)
            .filter(|h| h.before.is_none())?;
        let last = history.messages.last()?;
        history
            .transfers
            .get(&last.id)
            .filter(|t| t.state == omarchycode::TransferState::Pending)
    }
    /// A provider tab returns to the account that is still running.
    fn original_account(&self) -> Option<&String> {
        let id = self.active.target.thread?;
        self.selector
            .queued
            .get(&id)
            .map(|pick| &pick.original.provider)
            .filter(|name| !name.is_empty() && *name != &self.active.provider)
            .or_else(|| self.pending_handoff().map(|t| &t.sender))
    }

    fn returns_to(&self, provider: &str) -> bool {
        self.original_account().is_some_and(|name| name == provider)
    }
    pub(crate) fn can_pick(&self, p: &str) -> bool {
        (self.blank_draft(&self.active) || self.active.provider == p || self.transfers_to(p))
            && self.data.overview.providers.iter().any(|v| v.name == p)
    }

    fn account_models(&self, name: &str) -> Vec<Choice> {
        self.data
            .profiles
            .iter()
            .find(|p| p.name == name)
            .map_or_default(|p| self.catalog_for(p))
    }

    /// Superseded, and not one the user asked to keep at hand.
    pub(crate) fn folded(&self, m: &Choice) -> bool {
        m.legacy && !self.starred(m)
    }

    /// How many superseded models the open account has behind its fold.
    fn legacy_count(&self) -> usize {
        let Some(tab) = self
            .selector
            .tab
            .as_ref()
            .filter(|_| self.field.text.trim().is_empty())
        else {
            return 0;
        };
        self.pooled(tab).iter().filter(|m| self.folded(m)).count()
    }

    /// Every model of an account's provider, once each, superseded ones last.
    /// The account itself comes first, so a model it has runs on it.
    fn pooled(&self, tab: &String) -> Vec<Choice> {
        let mut accounts = self.pool_of(tab).map_or_default(|p| self.members(&p));
        accounts.retain(|p| self.can_pick(&p.name));
        accounts.sort_by_key(|p| &p.name != tab);
        let mut seen = std::collections::BTreeSet::new();
        let mut list = vec![];
        for p in accounts {
            let mut models = self.catalog_for(p);
            if models.is_empty() && &p.name == tab {
                models.push(own_choice(p));
            }
            models.retain(|m| !self.hides(m) && (m.id.is_empty() || seen.insert(m.id.clone())));
            list.extend(models);
        }
        list.sort_by_key(|m| self.folded(m));
        list.truncate(256);
        list
    }

    fn choosing_account(&self) -> bool {
        self.selector.listing == Listing::Accounts && self.field.text.trim().is_empty()
    }

    /// The rows on show: a provider's current models, then its superseded ones
    /// when they are unfolded. A search looks through both, everywhere.
    fn choices(&self) -> Vec<Choice> {
        if self.choosing_account() {
            return vec![];
        }
        let query = self.field.text.trim().to_lowercase();
        if let Some(tab) = self.selector.tab.as_ref().filter(|_| query.is_empty()) {
            let mut list = self.pooled(tab);
            list.retain(|m| self.selector.unfolded.contains(tab) || !self.folded(m));
            return list;
        }
        let mut list: Vec<Choice> = vec![];
        let pools = self.pools();
        let mut seen = std::collections::BTreeSet::new();
        for p in pools.iter().flat_map(|p| self.pool_faces(p)) {
            let pool = p.pool();
            let mut models = self.catalog_for(p);
            if models.is_empty() && !query.is_empty() {
                models.push(own_choice(p));
            }
            models.sort_by_key(|m| self.folded(m));
            for m in models {
                if self.hides(&m) {
                    continue;
                }
                let matched = if query.is_empty() {
                    if self.selector.listing == Listing::All {
                        !self.folded(&m) && self.can_pick(&m.provider)
                    } else {
                        self.starred(&m)
                    }
                } else {
                    m.matches(&query)
                };
                // The first account that has a model lists it for its pool.
                if matched && (m.id.is_empty() || seen.insert((pool.clone(), m.id.clone()))) {
                    list.push(m);
                }
            }
        }
        if list.len() > 256 {
            // Keep every provider represented even when one gateway lists hundreds.
            let mut counts = std::collections::BTreeMap::new();
            list.sort_by_cached_key(|m| {
                let count = counts.entry(self.pool_of(&m.provider)).or_insert(0_usize);
                *count = count.saturating_add(1);
                *count
            });
            list.truncate(256);
        }
        list
    }

    fn current_choice(&self, m: &Choice) -> bool {
        self.active.provider == m.provider
            && m.covers(self.effective_selection(&self.active).0.unwrap_or_default())
    }

    fn cursor(&self, models: &[Choice]) -> usize {
        if self.selector.query == self.field.text
            && let Some(key) = &self.selector.cursor
            && let Some(index) = models
                .iter()
                .position(|m| m.provider == key.0 && m.id == key.1)
        {
            return index;
        }
        if self.field.text.is_empty() && self.effective_selection(&self.active).0.is_some() {
            return models
                .iter()
                .position(|m| self.current_choice(m))
                .unwrap_or_default();
        }
        0
    }

    fn effort_index(&self, m: &Choice) -> usize {
        if self.selector.query == self.field.text
            && self.selector.cursor == Some(m.key())
            && let Some(level) = &self.selector.level
        {
            return m
                .options()
                .iter()
                .position(|l| l == level)
                .map_or(0, |i| i.saturating_add(1));
        }
        let (model, effort) = self.effective_selection(&self.active);
        if let Some(level) = self
            .selection_parts(&self.active.provider, model.unwrap_or_default(), effort)
            .1
            && let Some(i) = m.options().iter().position(|l| l == level)
        {
            return i.saturating_add(1);
        }
        0
    }

    fn highlight(&mut self, m: &Choice, tx: &mut Tx) {
        self.selector.cursor = Some(m.key());
        self.selector.query.clone_from(&self.field.text);
        self.selector.level = None;
        tx.scroll_into_view(m.row_key());
        tx.focus("picker-filter", false);
    }

    pub(crate) fn pick_busy(&self) -> bool {
        self.pending.quit
            || self.pending.write
            || self.active.target.thread.is_some_and(|id| {
                self.switching_account(id) || self.selector.forcing.contains_key(&id)
            })
    }

    /// Apply the provider immediately. Keep its list open for a more specific pick.
    fn select_provider(&mut self, tab: Option<String>, tx: &mut Tx) {
        if self.panel == Some(Panel::Picker) && self.pick_busy() {
            return;
        }
        self.pick_tab(tab.clone(), tx);
        let Some(name) = tab else { return };
        if self.panel != Some(Panel::Picker) {
            return;
        }
        if !self.can_pick(&name) || self.active.provider == name {
            return;
        }
        self.leave_auto();
        let Some(id) = self.active.target.thread else {
            self.active.provider = name;
            self.persist();
            return;
        };
        if let Some(pick) = self.selector.queued.get(&id)
            && pick.original.provider == name
        {
            self.write(Change::Handoff(
                id,
                self.active.provider.clone(),
                Destination::Restore(Box::new(pick.clone())),
            ));
            self.selector.keep_open = self.pending.write;
            return;
        }
        let Some(profile) = self.data.profiles.iter().find(|p| p.name == name) else {
            return;
        };
        let (current, _) = self.effective_selection(&self.active);
        let same = self.pool_of(&self.active.provider) == Some(profile.pool());
        let default = self.selector.defaults.get(&name).map(|d| d.0.as_str());
        let choices = self.account_models(&name);
        let selected = current
            .filter(|_| same)
            .and_then(|id| choices.iter().find(|m| m.covers(id)))
            .or_else(|| default.and_then(|id| choices.iter().find(|m| m.covers(id))))
            .cloned()
            .unwrap_or_else(|| own_choice(profile));
        self.commit_pick(&selected, tx);
        self.selector.keep_open = self.pending.write;
    }

    fn commit_pick(&mut self, m: &Choice, tx: &mut Tx) {
        if self.pick_busy() || !self.can_pick(&m.provider) {
            return;
        }
        self.selector.keep_open = false;
        let option = self
            .effort_index(m)
            .checked_sub(1)
            .and_then(|i| m.options().get(i));
        if self.selector.query == self.field.text
            && self.selector.cursor == Some(m.key())
            && self
                .selector
                .level
                .as_ref()
                .is_some_and(|v| !v.is_empty() && Some(v) != option)
        {
            self.note = Some("That option is no longer available. Choose another.".into());
            return;
        }
        let (id, level) = m.selection(option.map(String::as_str));
        self.leave_auto();
        if id.is_none() && self.active.target.thread.is_none() {
            self.choose(m.provider.clone(), tx);
        } else {
            self.pick_model(m.provider.clone(), id, level);
        }
    }

    pub(crate) fn pick_model(
        &mut self,
        provider: String,
        id: Option<String>,
        level: Option<String>,
    ) {
        if self.transfers_to(&provider)
            && let Some(origin) = self.active.target.thread
        {
            self.write(Change::Handoff(
                origin,
                self.active.provider.clone(),
                Destination::Pick(provider, id, level),
            ));
        } else {
            self.write(Change::Pick(self.active.target, provider, id, level));
        }
    }

    /// The provider's named default takes the place of the generic Default row.
    fn effort_rows(&self, m: &Choice) -> (usize, Option<usize>) {
        let default = m
            .options()
            .iter()
            .position(|level| level == &m.default)
            .and_then(|i| i.checked_add(1));
        let selected = match self.effort_index(m) {
            0 => default.unwrap_or_default(),
            i => i,
        };
        (selected, default)
    }

    fn select_option(&mut self, m: &Choice, i: usize) {
        self.selector.level = if i == 0 {
            Some(String::new())
        } else {
            m.options().get(i.saturating_sub(1)).cloned()
        };
    }

    fn picker_key(&mut self, key: &Key, tx: &mut Tx) -> bool {
        if !matches!(
            key,
            Key::Up | Key::Down | Key::Enter | Key::Right | Key::Left | Key::Escape
        ) {
            return false;
        }
        let list = self.choices();
        let index = self.cursor(&list);
        let current = list.get(index);
        match key {
            Key::Escape | Key::Left if self.selector.level.is_some() => self.selector.level = None,
            Key::Escape if self.selector.listing == Listing::Accounts => self.toggle_accounts(tx),
            Key::Escape if !self.field.text.is_empty() => self.field.clear(),
            Key::Escape => self.dismiss(tx),
            Key::Enter => self.act(Action::Pick(Input::Apply), tx),
            Key::Right
                if self.field.focus == self.field.text.len()
                    && self.field.focus == self.field.anchor
                    && let Some(m) = current
                    && !m.options().is_empty() =>
            {
                let (level, _) = self.effort_rows(m);
                self.highlight(m, tx);
                self.select_option(m, level);
            }

            Key::Up | Key::Down => {
                let Some(m) = current else { return true };
                let down = *key == Key::Down;
                if self.selector.level.is_some() && self.selector.query == self.field.text {
                    let (level, default) = self.effort_rows(m);
                    let count = m.options().len();
                    let mut next = step(level, count, down);
                    if next == 0 && default.is_some() {
                        next = step(next, count, down);
                    }
                    self.select_option(m, next);
                    tx.scroll_into_view(format!("effort-{next}"));
                } else if let Some(next) = list.get(step(index, list.len().saturating_sub(1), down))
                {
                    self.highlight(next, tx);
                }
            }
            _ => return false,
        }
        true
    }

    pub fn handle_pick(&mut self, event: Input, tx: &mut Tx) {
        match event {
            Input::Favorite(p, id) => self.mark_model((p, id), true),
            Input::Hide(p, id) => self.mark_model((p, id), false),
            Input::Accounts => return self.toggle_accounts(tx),
            Input::Account(name) => return self.pin_account(name, tx),
            Input::Remove(p, id) => {
                let key = (p, id);
                self.prefs.custom.remove(&key);
                self.prefs.favorites.remove(&key);
                self.prefs.hidden.remove(&key);
            }
            Input::Add(p) => {
                let id = self.name.text.trim();
                if !self
                    .data
                    .profiles
                    .iter()
                    .any(|a| a.name == p && a.accepts_model(id))
                    || self.prefs.custom.len() >= 256
                {
                    self.note = Some("Check the model ID and the account’s model flags.".into());
                    return;
                }
                self.prefs.custom.insert((p, id.into()));
                self.name.clear();
                self.note = None;
            }
            Input::Plan(cmd) => return self.plan_input(cmd, tx),
            Input::Plans => return self.toggle_plans(),
            Input::Sources(step) => return self.source_step(step, tx),
            Input::Index(step) => return self.index_step(step, tx),
            Input::Slop(step) => return self.slop_step(step, tx),
            Input::Web(step) => return self.web_step(&step, tx),
            Input::Refresh => return self.refresh_models(),
            Input::Legacy(name) => return self.fold_legacy(name),
            Input::All => {
                self.name.clear();
                self.pick_tab(None, tx);
                self.selector.listing = Listing::All;
                return;
            }
            Input::Tab(tab) => {
                self.name.clear();
                self.select_provider(tab, tx);
                return;
            }
            e => {
                self.select_choice(e, tx);
                return;
            }
        }
        self.change_interface();
    }
    fn fold_legacy(&mut self, name: String) {
        if !self.selector.unfolded.remove(&name) {
            self.selector.unfolded.insert(name);
        }
    }

    fn select_choice(&mut self, e: Input, tx: &mut Tx) {
        if self.panel != Some(Panel::Picker) {
            return;
        }
        let list = self.choices();
        let Some(m) = list.get(self.cursor(&list)) else {
            return;
        };
        match e {
            Input::Highlight(p, id) => {
                if let Some(selected) = list.iter().find(|m| m.provider == p && m.id == id) {
                    self.highlight(selected, tx);
                }
            }
            Input::Select(p, id) => {
                // Match the clicked identity even when a refresh reordered the list.
                if let Some(selected) = list.iter().find(|m| m.provider == p && m.id == id) {
                    self.commit_pick(selected, tx);
                } else {
                    self.note = Some("That model is no longer available. Choose another.".into());
                }
            }
            Input::Effort(identity, value) if m.key() == identity => {
                self.highlight(m, tx);
                self.selector.level = Some(value);
                self.commit_pick(m, tx);
            }
            Input::Apply
                if self.selector.query == self.field.text
                    && self
                        .selector
                        .cursor
                        .as_ref()
                        .is_some_and(|key| key != &m.key()) =>
            {
                self.note = Some("That model is no longer available. Choose another.".into());
                self.selector.cursor = None;
                self.selector.level = None;
            }
            Input::Apply => self.commit_pick(m, tx),
            _ => (),
        }
    }
}

fn step(i: usize, last: usize, down: bool) -> usize {
    if down {
        if i >= last { 0 } else { i.saturating_add(1) }
    } else {
        i.checked_sub(1).unwrap_or(last)
    }
}

impl Studio {
    pub(crate) fn ensure_native_models(&mut self) {
        if self.selector.loading || !self.library_ui.interactive {
            return;
        }
        let browse = matches!(
            self.panel,
            Some(Panel::Picker | Panel::Presets | Panel::Fallback)
        );
        if !browse && !self.prefs.auto {
            return;
        }
        let profile = self.data.profiles.iter().take(64).find(|p| {
            let missing = self
                .selector
                .available
                .get(&p.name)
                .is_none_or(Vec::is_empty);
            let native = matches!(p.command.as_str(), "opencode" | "agy" | "grok" | "codex");
            native
                && missing
                && p.fixed_model().is_none()
                && !self.selector.failed.contains(&p.name)
                && self.enabled(&p.name)
                && !matches!(
                    self.standing(p).block(crate::limits::now()),
                    Some(
                        omarchycode::fallback::Block::SignedOut
                            | omarchycode::fallback::Block::Offline
                            | omarchycode::fallback::Block::Disabled
                    )
                )
        });
        if let Some(p) = profile.cloned() {
            self.discover_models(p);
        }
    }

    fn refresh_models(&mut self) {
        let target = self.selector.tab.as_ref().unwrap_or(&self.active.provider);
        let Some(profile) = self
            .data
            .profiles
            .iter()
            .find(|p| p.name == *target)
            .cloned()
        else {
            return;
        };
        if !matches!(
            profile.command.as_str(),
            "codex" | "opencode" | "agy" | "grok"
        ) {
            self.read_catalog();
            return;
        }
        self.discover_models(profile);
        self.selector.asked = self.selector.loading;
    }

    fn discover_models(&mut self, profile: omarchycode::Profile) {
        if self.selector.loading {
            return;
        }
        let Some(worker) = &self.worker else { return };
        let job = worker.task(move |_| {
            let list = catalog::discover(&profile).map_err(|e| e.to_string());
            Event::Discovery(Box::new(profile), list)
        });
        match job {
            Ok(()) => self.selector.loading = true,
            Err(e) => self.note = Some(e.to_string()),
        }
    }

    pub fn discovery_result(
        &mut self,
        p: &omarchycode::Profile,
        result: Result<Vec<Choice>, String>,
    ) {
        self.selector.loading = false;
        let asked = std::mem::take(&mut self.selector.asked);
        if !self.data.profiles.contains(p) {
            self.read_catalog();
            return;
        }
        let failure = match result {
            Ok(models) if !models.is_empty() => {
                self.selector.failed.remove(&p.name);
                self.saw_lists("list", &Catalog::from([(p.name.clone(), models.clone())]));
                self.selector.available.insert(p.name.clone(), models);
                self.refresh_presets();
                self.ensure_native_models();
                return;
            }
            Ok(_) => format!("{} returned no models. Kept the previous list.", p.name),
            Err(e) => format!("{} could not refresh models. {e}", p.name),
        };
        self.selector.failed.insert(p.name.clone());
        if asked {
            self.note = Some(failure);
        }
        self.ensure_native_models();
    }
}

impl Studio {
    /// A model's name as its provider lists it, or the readable form of its slug.
    pub fn model_name(&self, provider: &str, id: &str) -> String {
        self.selector
            .available
            .get(provider)
            .and_then(|choices| choices.iter().find(|c| c.id == id))
            .map(|c| c.display().0)
            .filter(|s| !s.is_empty())
            .map_or_else(
                || {
                    let name = omarchycode::names::model_name(id);
                    name.rsplit_once('/')
                        .map_or_else(|| name.clone(), |(_, model)| model.to_owned())
                },
                str::to_owned,
            )
    }

    /// The name beside the provider's own mark, where its family goes without saying.
    pub fn short_model(&self, provider: &str, id: &str) -> String {
        let name = self.model_name(provider, id);
        let command = self
            .data
            .profiles
            .iter()
            .find(|p| p.name == provider)
            .map_or("", |p| p.command.as_str());
        let native: &[&str] = match command {
            "codex" => &["GPT-", "GPT "],
            "claude" => &["Claude "],
            "agy" | "antigravity" => &["Gemini "],
            _ => &[],
        };
        omarchycode::names::short_name(&name, native).unwrap_or(name)
    }
}

/// The row of an account that picks its own model.
fn own_choice(p: &Profile) -> Choice {
    Choice {
        provider: p.name.clone(),
        name: format!("{} default", p.name),
        ..Choice::default()
    }
}

fn provider_name(provider: &str) -> &str {
    match provider {
        "Claude" => "Claude Code",
        _ => provider,
    }
}

pub fn effort_label(level: &str) -> String {
    if level == "xhigh" {
        return "Extra High".into();
    }
    let mut chars = level.chars();
    chars.next().map_or_else(String::new, |c| {
        format!("{}{}", c.to_uppercase(), chars.as_str())
    })
}
