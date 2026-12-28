//! Continuing on another account when one runs out of usage. The order comes
//! from `omarchycode::fallback`; this gathers what it needs to know, and
//! makes the switch when a send or a finished turn meets a limit.
pub(crate) mod chain;
#[cfg(test)]
mod chain_tests;
mod switch;
#[cfg(test)]
mod tests;
mod view;

use switch::Route;
pub use switch::{Plan, Reply};

use crate::{Pane, Studio, picker::Choice, presets::Preset, worker::Submission};
use omarchycode::{
    AccountStatus, Profile, UsageWindow,
    fallback::{Access, Block, Candidate, Limit, Mode, Order, Window, rank},
    ladder::{Billing, Rate, Rung, Strategy, billing},
};
use std::collections::BTreeMap;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// The most accounts one message is carried across.
const HOPS: u8 = 4;
/// The most accounts one switch tries.
const TRIES: usize = 8;

#[derive(Default)]
pub struct State {
    /// How many switches led to a thread whose turn is not answered yet.
    hops: BTreeMap<i64, u8>,
    /// Reserve the original thread while checking the next account.
    switching: BTreeMap<i64, u8>,
    /// A provider that is dragged: its place, the one it is over and how far.
    carry: Option<(usize, usize, f32)>,
    /// The providers as they stood when the drag began.
    held: Vec<String>,
    /// The providers the composer names, kept for a moment between frames.
    next: std::cell::RefCell<Option<chain::Next>>,
}

#[derive(Clone)]
pub enum Input {
    Mode(Mode),
    Earlier(String),
    Later(String),
    /// Use a provider as a fallback or leave it out.
    Skip(String),
    Strategy(Strategy),
    /// Read scores and usage again.
    Refresh,
    Carry(usize, usize, f32),
    Drop(usize, usize),
}

/// The model to keep: what the thread runs now.
#[derive(Clone, Debug, Default)]
struct Wanted {
    command: String,
    model: Option<String>,
    effort: Option<String>,
}

impl Wanted {
    fn compatible(&self, choice: &Choice) -> Option<String> {
        let level = self.effort.as_ref()?;
        if choice.variants.is_empty()
            && choice.levels.is_empty()
            && self.model.as_deref() == Some(&choice.id)
        {
            return Some(level.clone());
        }
        let scale = [
            "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
        ];
        let supported = choice.options();
        if supported.contains(level) {
            return Some(level.clone());
        }
        let end = scale.iter().position(|v| v == level)?;
        scale
            .get(..end)?
            .iter()
            .rev()
            .find_map(|v| supported.iter().find(|s| s == v).cloned())
    }
}

fn window(raw: &UsageWindow) -> Window {
    Window {
        label: raw.label.clone(),
        left: crate::limits::left(raw),
        resets_at: raw
            .resets_at
            .as_deref()
            .and_then(|at| OffsetDateTime::parse(at, &Rfc3339).ok())
            .map(OffsetDateTime::unix_timestamp),
        minutes: raw.minutes,
    }
}

impl Studio {
    pub(crate) fn historical_limit(
        &self,
        pane: &Pane,
        message: &omarchycode::Message,
    ) -> Option<String> {
        if message.role != "error" || !message.body.contains(omarchycode::fallback::OUT_OF_USAGE) {
            return None;
        }
        let history = self.data.histories.get(&pane.target.thread?)?;
        let (_, sent) = history.prompts.range(..message.id).next_back()?;
        let name = self.account_label(&sent.provider);
        Some(message.body.replacen(
            omarchycode::fallback::OUT_OF_USAGE,
            &format!("{name} is out of usage"),
            1,
        ))
    }

    pub(crate) fn account_label(&self, name: &str) -> String {
        self.data
            .profiles
            .iter()
            .find(|p| p.name == name)
            .map_or_else(|| name.to_owned(), Profile::account_label)
    }

    pub(crate) fn switching_account(&self, id: i64) -> bool {
        self.fallback.switching.contains_key(&id)
    }

    pub(crate) fn finished_switches(&mut self, id: i64) {
        self.fallback.hops.remove(&id);
    }

    /// The model an account keeps for this thread: the one it runs now, when
    /// the account takes it and has not used up its own limit.
    fn kept_model(&self, p: &Profile, choices: &[Choice], wanted: &Wanted) -> Option<Preset> {
        if p.command != wanted.command {
            return None;
        }
        let model = wanted.model.as_ref()?;
        let choice = choices.iter().find(|m| m.covers(model));
        if choice.is_none() && (!choices.is_empty() || !p.accepts_model(model)) {
            return None;
        }
        if self.spent_for(&p.name, model) && !self.spent_for(&p.name, "") {
            return None;
        }
        Some(Preset {
            provider: p.name.clone(),
            model: model.clone(),
            effort: choice.map_or_else(|| wanted.effort.clone(), |m| wanted.compatible(m)),
        })
    }

    fn fallback_rung(&self, p: &Profile, preset: Preset, rate: Rate) -> Rung {
        Rung {
            billing: billing(&p.command, &preset.model),
            windows: self.windows_for(&p.name, &preset.model),
            standing: self.stop_standing(&preset),
            pool: p.pool(),
            rate,
            preset,
        }
    }

    /// Compare what would actually run, keeping the requested effort when available.
    fn replacement(&self, p: &Profile, wanted: &Wanted, choices: &[Choice]) -> Option<Preset> {
        let rate = self.account_rate(&p.name);
        let mut options: Vec<_> = choices
            .iter()
            .take(256)
            .filter(|m| !self.folded(m) && !self.spent_for(&p.name, &m.id))
            .filter_map(|m| {
                let level = wanted.compatible(m);
                let exact = level.is_some() && level == wanted.effort;
                let default = m
                    .options()
                    .contains(&m.default)
                    .then_some(m.default.as_str());
                let (id, effort) = m.selection(level.as_deref().or(default));
                let preset = Preset {
                    provider: p.name.clone(),
                    model: id?,
                    effort,
                };
                let rung = self.fallback_rung(p, preset, rate);
                let score = rung.standing.as_ref()?.intelligence;
                Some((exact, score, rung))
            })
            .collect();
        if options.iter().any(|r| r.0) {
            options.retain(|r| r.0);
        }
        let best = options.iter().map(|r| r.1).reduce(f64::max)?;
        let strategy = self.strategy();
        let now = crate::limits::now();
        options
            .into_iter()
            .filter(|r| best - r.1 <= strategy.same_level())
            .min_by(|(_, a, left), (_, b, right)| {
                let time = |r: &Rung| r.standing.as_ref().and_then(|s| s.time);
                let quick = omarchycode::measured_order(time(left), time(right), false);
                let cost = left.spend(now).total_cmp(&right.spend(now));
                let quality = b.total_cmp(a);
                match strategy {
                    Strategy::Fastest => quick.then(cost).then(quality),
                    Strategy::Smartest => quality.then(cost),
                    Strategy::Balanced | Strategy::Saver => cost.then(quality),
                }
            })
            .map(|(_, _, r)| r.preset)
    }

    /// What an account could run for this thread, and whether it is the same.
    fn best_model(&self, p: &Profile, wanted: &Wanted) -> (Option<Preset>, bool) {
        let choices: Vec<Choice> = self
            .catalog_for(p)
            .into_iter()
            .filter(|m| !self.hides(m))
            .take(256)
            .collect();
        if let Some(preset) = self.kept_model(p, &choices, wanted) {
            return (Some(preset), true);
        }
        let top = self.replacement(p, wanted, &choices);
        // Scores rank models. They never get to choose the user's effort.
        let default = self.selector.defaults.get(&p.name).map(|d| d.0.as_str());
        let selected = top
            .and_then(|best| choices.iter().find(|m| m.covers(&best.model)))
            .or_else(|| {
                choices
                    .iter()
                    .find(|m| Some(m.id.as_str()) == default && !self.spent_for(&p.name, &m.id))
            })
            .or_else(|| {
                choices
                    .iter()
                    .find(|m| !m.legacy && !self.spent_for(&p.name, &m.id))
            });
        let preset = selected.and_then(|m| {
            let effort = wanted.compatible(m);
            let (model, effort) = m.selection(effort.as_deref());
            Some(Preset {
                provider: p.name.clone(),
                model: model?,
                effort,
            })
        });
        (preset, false)
    }

    fn access(&self, p: &Profile) -> Access {
        let Some(account) = self
            .data
            .overview
            .providers
            .iter()
            .find(|v| v.name == p.name)
        else {
            return Access::Disabled;
        };
        let linked = self
            .data
            .usage
            .iter()
            .chain(&self.data.accounts)
            .find(|u| u.name == p.name);
        let out = match self.accounts.known.get(&p.name) {
            Some(Ok(status)) => *status == AccountStatus::SignedOut,
            // A profile without its own folder shares Codex's own sign-in,
            // which is checked before a switch.
            _ => {
                account.usage_status == "Not connected"
                    || p.home.is_some() && linked.is_some_and(|u| !u.signed_in)
            }
        };
        if out {
            return Access::SignedOut;
        }
        if account.usage_status == "Offline" {
            return Access::Offline;
        }
        // A provider whose usage could just be read is signed in.
        let read = account.usage_status == "Current" && account.peak.is_some();
        if read || matches!(p.command.as_str(), "codex" | "claude" | "opencode") {
            Access::Ready
        } else {
            Access::Unchecked
        }
    }

    pub(crate) fn windows_of(&self, name: &str) -> Vec<Window> {
        if let Some(linked) = self
            .data
            .usage
            .iter()
            .chain(&self.data.accounts)
            .find(|u| u.name == name && !u.windows.is_empty())
        {
            return linked.windows.iter().take(16).map(window).collect();
        }
        let account = self.data.overview.providers.iter().find(|p| p.name == name);
        account
            .and_then(crate::limits::single_account)
            .map_or_default(|a| a.windows.iter().take(16).map(window).collect())
    }

    /// What an account has left and whether it can run, without a model.
    pub(crate) fn standing(&self, p: &Profile) -> Candidate {
        Candidate {
            account: p.name.clone(),
            pool: p.pool(),
            model: None,
            effort: None,
            label: String::new(),
            same_model: false,
            score: None,
            time: None,
            spend: None,
            local: false,
            // Without a model only the limits on everything count.
            windows: self.windows_for(&p.name, ""),
            access: self.access(p),
            limit: self.data.fallback.limits.get(&p.name).cloned(),
        }
    }

    /// Every account ranked for a thread running this model.
    fn ranked(&self, wanted: &Wanted, refused: Option<(&str, &Limit)>) -> Order {
        let limit = |name: &str| {
            refused
                .filter(|(account, _)| *account == name)
                .map(|(_, l)| l.clone())
                .or_else(|| self.data.fallback.limits.get(name).cloned())
        };
        let candidates = self
            .data
            .profiles
            .iter()
            .take(64)
            .map(|p| Candidate {
                limit: limit(&p.name),
                ..self.candidate(p, wanted)
            })
            .collect();
        rank(
            candidates,
            self.data.fallback.settings.manual(),
            self.strategy(),
            crate::limits::now(),
        )
    }

    fn candidate(&self, p: &Profile, wanted: &Wanted) -> Candidate {
        let base = self.standing(p);
        let (Some(preset), same_model) = self.best_model(p, wanted) else {
            return base;
        };
        let rung = self.fallback_rung(p, preset, self.account_rate(&p.name));
        let spend = rung
            .standing
            .as_ref()
            .and_then(|s| s.cost)
            .map(|_| rung.spend(crate::limits::now()));
        let preset = rung.preset;
        let standing = rung.standing;
        Candidate {
            spend,
            label: self.model_name(&p.name, &preset.model),
            same_model,
            score: standing.as_ref().map(|s| s.intelligence),
            time: standing.and_then(|s| s.time),
            local: rung.billing == Billing::Local,
            windows: rung.windows,
            effort: preset.effort,
            model: Some(preset.model),
            ..base
        }
    }

    fn wanted(&self, provider: &str, thread: Option<i64>) -> Wanted {
        let thread = thread
            .and_then(|id| self.thread(id))
            .filter(|t| t.provider == provider);
        let defaults = self.selector.defaults.get(provider);
        let model = thread
            .and_then(|t| t.model.clone())
            .or_else(|| defaults.map(|d| d.0.clone()).filter(|v| !v.is_empty()));
        let effort = thread
            .and_then(|t| t.effort.clone())
            .or_else(|| defaults.map(|d| d.1.clone()).filter(|v| !v.is_empty()))
            .or_else(|| {
                self.selector
                    .available
                    .get(provider)?
                    .iter()
                    .find(|m| Some(&m.id) == model.as_ref() && m.levels.contains(&m.default))
                    .map(|m| m.default.clone())
            });
        Wanted {
            command: self
                .data
                .profiles
                .iter()
                .find(|p| p.name == provider)
                .map_or_default(|p| p.command.clone()),
            model,
            effort,
        }
    }

    /// The order as it stands for the open thread.
    fn current_order(&self) -> Order {
        let wanted = self.wanted(&self.active.provider, self.active.target.thread);
        self.ranked(&wanted, None)
    }

    fn may_move(&self, thread: Option<i64>, input: &Submission) -> bool {
        self.data.fallback.settings.mode != Mode::Off
            && !input.local()
            && !input.organizer
            // A delegated task belongs to the thread that asked for it.
            && thread.is_none_or(|id| self.thread(id).is_some_and(|t| t.parent.is_none()))
    }

    /// Where a message goes when its account is out of usage or signed out.
    /// `None` when it is not, or when nothing else can take it.
    fn plan(
        &self,
        (target, provider): (omarchycode::Target, &str),
        input: &Submission,
        refused: Option<&Limit>,
    ) -> Option<Plan> {
        if target.parent.is_some() || !self.may_move(target.thread, input) {
            return None;
        }
        let wanted = self.wanted(provider, target.thread);
        let order = self.ranked(&wanted, refused.map(|l| (provider, l)));
        let current = order.get(provider)?;
        let block = current.block;
        let model_spent = wanted
            .model
            .as_ref()
            .is_some_and(|m| self.spent_for(provider, m) && !self.spent_for(provider, ""));
        let alternate = model_spent
            && block.is_none()
            && refused.is_none()
            && current.candidate.model.is_some()
            && current.candidate.model != wanted.model;
        let until = match (block, refused) {
            (Some(Block::Spent(until)), _) => until,
            (Some(Block::SignedOut), None) => None,
            (_, Some(limit)) => limit.until,
            (None, None) if model_spent => None,
            _ => return None,
        };
        let now = crate::limits::now();
        let home = self.pool_of(provider);
        let skipped = &self.data.fallback.settings.skipped;
        let taken = |pool: &str| home.as_deref() == Some(pool) || !skipped.contains(pool);
        let routes: Vec<Route> = alternate
            .then_some(current)
            .into_iter()
            .chain(order.usable(provider))
            .filter(|e| taken(&e.candidate.pool))
            .take(TRIES)
            .map(|entry| Route::new(entry, now))
            .collect();
        let linked = self.data.usage.iter().any(|u| u.name == provider);
        (!routes.is_empty()).then(|| Plan {
            target,
            from: provider.to_owned(),
            source_label: self.account_label(provider),
            spent_model: wanted.model.filter(|_| model_spent),
            until,
            signed_out: block == Some(Block::SignedOut) && refused.is_none(),
            confirm: linked && refused.is_none() && !model_spent,
            routes,
            input: input.clone(),
        })
    }

    /// The change for a send from the active pane: a plain start, or a move
    /// to another account first when this one is known to be out.
    pub fn send_change(&self, input: Submission) -> crate::Change {
        // Which account answers there is chosen there.
        if self.is_away(&self.active) {
            let pane = &self.active;
            return crate::Change::Start(pane.target, pane.provider.clone(), input);
        }
        if let Some(change) = self.auto_change(&input) {
            return change;
        }
        let pane: &Pane = &self.active;
        if pane.queue.is_empty()
            && let Some(plan) = self.plan((pane.target, &pane.provider), &input, None)
        {
            return crate::Change::Fallback(Box::new(plan));
        }
        crate::Change::Start(pane.target, pane.provider.clone(), input)
    }

    pub fn fallback_input(&mut self, input: Input, tx: &mut rune::Tx) {
        match input {
            Input::Refresh => self.refresh_order(tx),
            Input::Carry(from, to, by) => self.carry_link(from, to, by),
            Input::Drop(from, to) => self.drop_link(from, to),
            Input::Strategy(strategy) => {
                self.prefs.strategy = strategy;
                self.presets.renew();
                self.auto.invalidate();
                self.change_interface();
            }
            choice => self.fallback_choice(choice),
        }
        self.fallback.next.take();
    }

    fn fallback_choice(&mut self, input: Input) {
        let mut settings = self.data.fallback.settings.clone();
        let moving = match &input {
            Input::Earlier(name) | Input::Later(name) => Some(name.clone()),
            _ => None,
        };
        // An account whose sign-in cannot be checked joins only when the user
        // moves it, because being in the order is what allows it.
        let shown: Vec<String> = self
            .current_order()
            .entries
            .into_iter()
            .filter(|e| {
                e.block != Some(Block::Unchecked) || moving.as_ref() == Some(&e.candidate.account)
            })
            .map(|e| e.candidate.account)
            .collect();
        match input {
            Input::Mode(mode) => {
                // The user's own order starts as the automatic one.
                if mode == Mode::Manual && settings.accounts.is_empty() {
                    settings.accounts = shown;
                }
                settings.mode = mode;
            }
            Input::Earlier(name) => settings.accounts = self.moved(shown, &name, true),
            Input::Later(name) => settings.accounts = self.moved(shown, &name, false),
            Input::Skip(pool) => {
                if !settings.skipped.remove(&pool) {
                    settings.skipped.insert(pool);
                }
            }
            _ => return,
        }
        self.write(crate::Change::FallbackOrder(settings));
    }
}

impl Studio {
    /// The order with the provider of an account one place up or down. Its
    /// accounts go along.
    fn moved(&self, order: Vec<String>, name: &str, up: bool) -> Vec<String> {
        let mut pools: Vec<(Option<String>, Vec<String>)> = vec![];
        for account in order {
            let pool = self.pool_of(&account);
            match pools.iter_mut().find(|(p, _)| *p == pool) {
                Some((_, members)) => members.push(account),
                None => pools.push((pool, vec![account])),
            }
        }
        let holds = |members: &Vec<String>| members.iter().any(|n| n == name);
        if let Some(at) = pools.iter().position(|(_, members)| holds(members)) {
            let to = if up {
                at.saturating_sub(1)
            } else {
                at.saturating_add(1)
            };
            if to < pools.len() {
                pools.swap(at, to);
            }
        }
        pools.into_iter().flat_map(|(_, members)| members).collect()
    }
}
