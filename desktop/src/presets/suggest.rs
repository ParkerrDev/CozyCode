//! The stops nobody had to choose. Every signed-in account offers what it can
//! run now, and `omarchycode::ladder` picks the stops by measured
//! intelligence, what a task costs there and how much of each limit is left.
use super::{Preset, stop_for};
use crate::{Studio, picker::Choice};
use omarchycode::{
    Provider, Standing,
    fallback::{Block, Window},
    ladder::{Pick, Rung, Strategy, billing, ladder},
};
use rune::Tx;

/// Efforts of a model that are worth a stop: the measured ones, or else the
/// one it starts on.
fn efforts(model: &Choice) -> impl Iterator<Item = Option<&str>> {
    let none = model.options().is_empty().then_some(None);
    let levels = model.options().iter().take(12);
    levels.map(|v| Some(v.as_str())).chain(none)
}

impl Studio {
    pub(crate) fn strategy(&self) -> Strategy {
        self.prefs.strategy
    }

    /// An account that can take a turn now. A limit on one model does not
    /// count against the others it runs.
    pub(crate) fn suggested_account(&self, name: &str) -> Option<&Provider> {
        let providers = &self.data.overview.providers;
        let account = providers.iter().take(64).find(|a| a.name == name)?;
        let profile = self.data.profiles.iter().find(|p| p.name == name)?;
        let blocked = self.standing(profile).block(crate::limits::now());
        let reachable = self.can_pick(name) || self.can_transfer_to(name);
        (reachable && matches!(blocked, None | Some(Block::Unchecked))).then_some(account)
    }

    /// The limits of an account that count for a model, still running.
    pub(crate) fn windows_for(&self, account: &str, model: &str) -> Vec<Window> {
        let mut all = self.windows_of(account);
        all.retain(|w| w.covers(model));
        all
    }

    /// Whether a limit on this model is used up. An empty name asks for the
    /// limits on everything the account runs.
    pub(crate) fn spent_for(&self, account: &str, model: &str) -> bool {
        let now = crate::limits::now();
        let mut windows = self.windows_for(account, model).into_iter();
        windows.any(|w| w.left <= 0. && w.resets_at.is_none_or(|at| at > now))
    }

    /// What a stop runs on and where it stands.
    pub(crate) fn stop_standing(&self, p: &Preset) -> Option<Standing> {
        let (model, level) = self.parts(p);
        self.selector.scores.standing(model, level)
    }

    fn rungs_of(&self, account: &str, command: &str, pool: &str) -> Vec<Rung> {
        let scores = &self.selector.scores;
        let rate = self.account_rate(account);
        let mut rungs = Vec::new();
        for model in self.lineup(account).iter().take(256) {
            if self.folded(model) {
                continue;
            }
            let windows = self.windows_for(account, &model.id);
            let rung = |effort: Option<&str>, standing: Option<Standing>| Rung {
                preset: stop_for(model, effort),
                pool: pool.to_owned(),
                standing,
                billing: billing(command, &model.id),
                rate,
                windows: windows.clone(),
            };
            let before = rungs.len();
            for effort in efforts(model) {
                let standing = scores.standing(&model.id, effort);
                if standing.as_ref().is_some_and(|s| s.from.is_none()) {
                    rungs.push(rung(effort, standing));
                }
            }
            if rungs.len() == before {
                let start = Some(model.default.as_str()).filter(|v| !v.is_empty());
                rungs.push(rung(start, scores.standing(&model.id, start)));
            }
        }
        rungs
    }

    fn picks(&self) -> Vec<Pick> {
        let mut rungs = Vec::new();
        for p in self.data.profiles.iter().take(64) {
            if self.suggested_account(&p.name).is_some() {
                rungs.extend(self.rungs_of(&p.name, &p.command, &p.pool()));
            }
        }
        ladder(rungs, self.strategy(), crate::limits::now())
    }

    /// The recommended stops, or a plain ladder of the accounts' own models
    /// while there are no scores to go by.
    pub(crate) fn suggested_presets(&self) -> Vec<Preset> {
        let measured: Vec<Preset> = if self.selector.scores.ready() {
            self.picks().into_iter().map(|p| p.preset).collect()
        } else {
            vec![]
        };
        // A single dominant choice still wins. Replacing it with defaults
        // would lose its effort, account and subsidy precisely when they matter.
        if !measured.is_empty() {
            return measured;
        }
        self.plain_presets()
    }

    /// Chooses what the automatic order favors, or the user's own stops.
    pub(super) fn preset_mode(&mut self, mode: Option<Strategy>) {
        let before = (self.prefs.automatic, self.prefs.strategy);
        self.prefs.automatic = mode.is_some() && !self.prefs.presets.is_empty();
        if let Some(strategy) = mode {
            self.prefs.strategy = strategy;
        }
        if before != (self.prefs.automatic, self.prefs.strategy) {
            self.auto.invalidate();
            self.presets.suggested = self.suggested_presets();
            self.change_interface();
        }
    }

    /// Reads the scores and every account's usage again. The order follows as
    /// soon as they are here.
    pub(crate) fn refresh_order(&mut self, tx: &mut Tx) {
        self.read_scores(true);
        self.request_plans(None);
        self.selector.failed.clear();
        self.read_catalog();
        self.accounts.next_usage = None;
        self.refresh_limits(tx);
        self.refresh_presets();
    }

    /// Whether what the order is worked out from is being read.
    pub(crate) fn ordering(&self) -> bool {
        self.selector.scores.loading()
            || self.accounts.usage_pending
            || self.selector.plans.busy()
            || self.selector.loading()
    }

    pub(crate) fn task_price(
        &self,
        provider: &str,
        model: &str,
        cost: Option<f64>,
    ) -> Option<String> {
        use omarchycode::ladder::Billing;
        let profile = self.data.profiles.iter().find(|v| v.name == provider)?;
        let rate = self.account_rate(provider);
        let base = rate.billing(billing(&profile.command, model));
        let money = |usd: f64| {
            if usd > 0. && usd < 0.01 {
                "<$0.01".to_owned()
            } else {
                format!("${usd:.2}")
            }
        };
        match base {
            Billing::Free => Some("Free model".into()),
            Billing::Local => Some("Local".into()),
            Billing::Metered => Some(format!("{} API estimate", money(cost?))),
            Billing::Included => {
                if let Some(net) = rate.allocated(base, cost) {
                    Some(format!("{} est. per task", money(net)))
                } else if let Some(cents) =
                    self.current_plan(provider).and_then(|v| v.monthly_cents)
                {
                    Some(format!("{} net per month", money(f64::from(cents) / 100.)))
                } else {
                    Some(format!("{} API equivalent", money(cost?)))
                }
            }
        }
    }

    /// Why a stop is where it is: index, cost and the limit that is nearest.
    pub(crate) fn stop_facts(&self, p: &Preset) -> Vec<String> {
        let mut facts = vec![self.account_label(&p.provider)];
        if let Some(tier) = self.plan_tier(&p.provider) {
            facts.push(tier.to_owned());
        }
        let standing = self.stop_standing(p);
        if let Some(s) = &standing {
            let about = if s.from.is_some() { "about " } else { "" };
            facts.push(format!("Index {about}{:.1}", s.intelligence));
        }
        let price = standing.and_then(|s| s.cost);
        if let Some(price) = self.task_price(&p.provider, self.parts(p).0, price) {
            facts.push(price);
        }
        let now = crate::limits::now();
        let windows = self.windows_for(&p.provider, self.parts(p).0);
        let tight = windows
            .iter()
            .filter(|w| w.resets_at.is_none_or(|at| at > now))
            .min_by(|a, b| a.left.total_cmp(&b.left));
        if let Some(w) = tight {
            facts.push(format!("{:.0}% of {} left", w.left, w.label));
        }
        facts
    }
}
