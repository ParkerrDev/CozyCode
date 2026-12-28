//! The switch itself. Everything that can fail is checked before the thread
//! moves, and the thread says what happened and why.
use super::HOPS;
use crate::{
    Event, Studio,
    worker::{Done, Submission, start},
};
use omarchycode::{
    AccountRequest, AccountStatus, DeliveryTarget, Store, Target,
    fallback::{Entry, limit, signed_out},
    notices::Kind,
};
use rune::Tx;
use std::sync::atomic::AtomicBool;

use omarchycode::fallback::RESUME;

/// An account to try, best first.
#[derive(Clone, Debug)]
pub struct Route {
    account: String,
    model: Option<String>,
    effort: Option<String>,
    label: String,
    /// Why it was next: "same model, index 62.0, 72% of Weekly left".
    standing: String,
    /// Its sign-in can be checked before the switch.
    checkable: bool,
}

impl Route {
    pub fn new(entry: &Entry, now: i64) -> Self {
        let c = &entry.candidate;
        Self {
            account: c.account.clone(),
            model: c.model.clone(),
            effort: c.effort.clone(),
            label: c.label.clone(),
            standing: c.standing(now),
            checkable: c.access != omarchycode::fallback::Access::Unchecked,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Plan {
    pub target: Target,
    pub from: String,
    pub source_label: String,
    pub spent_model: Option<String>,
    pub until: Option<i64>,
    /// Nobody is signed in to it. Otherwise it is out of usage.
    pub signed_out: bool,
    /// Read the account's usage again before believing it is out.
    pub confirm: bool,
    pub routes: Vec<Route>,
    pub input: Submission,
}

/// What came of moving a message after its turn ran out.
pub struct Reply {
    origin: i64,
    input: Submission,
    result: Result<Moved, String>,
}

struct Moved {
    thread: i64,
    account: String,
    input: Submission,
}

/// What a switch asks the accounts. Tests answer for them.
pub trait Probe {
    /// Whether a profile is signed in, or why that is not known.
    fn signed_in(&self, store: &Store, account: &str) -> Result<bool, String>;
    /// Whether the account is still out of usage.
    fn still_out(&self, store: &Store, account: &str) -> bool;
}

pub struct Live;

impl Probe for Live {
    fn signed_in(&self, store: &Store, account: &str) -> Result<bool, String> {
        let profiles = store.configured().map_err(|e| e.to_string())?;
        let profile = profiles
            .iter()
            .find(|p| p.name == account)
            .ok_or("Account removed")?;
        profile
            .account(AccountRequest::Status, &AtomicBool::new(false), |_| {})
            .map(|status| matches!(status, AccountStatus::Connected(_)))
            .map_err(|e| e.to_string())
    }

    fn still_out(&self, store: &Store, account: &str) -> bool {
        if store.refresh_codex_usage(account).is_err() {
            return true;
        }
        let read = store.codex_usage().unwrap_or_default();
        let Some(now) = read.iter().find(|u| u.name == account) else {
            return true;
        };
        let back = !now.windows.is_empty() && now.windows.iter().all(|w| w.used < 100.);
        if back {
            let _open = store.clear_account_limit(account);
        }
        !back
    }
}

impl Plan {
    /// Move the thread to the first account that is signed in. `Err` keeps
    /// the thread where it is and says why.
    fn moved(
        &self,
        store: &Store,
        probe: &impl Probe,
        refused: Option<(&str, Option<&DeliveryTarget>)>,
    ) -> Result<(i64, String), String> {
        let mut skipped = Vec::new();
        for route in self.routes.iter().take(super::TRIES) {
            let ready = if route.checkable {
                probe.signed_in(store, &route.account)
            } else {
                Ok(true)
            };
            match ready {
                Ok(true) => (),
                Ok(false) => {
                    skipped.push(format!("{} is signed out.", route.account));
                    continue;
                }
                Err(e) => {
                    skipped.push(format!("{} could not be checked: {e}.", route.account));
                    continue;
                }
            }
            let to = (
                route.account.as_str(),
                route.model.as_deref(),
                route.effort.as_deref(),
            );
            let from = (self.target, self.from.as_str());
            let why = self.why(route, &skipped);
            let moved = match refused {
                Some((turn, Some(sent))) => {
                    store.fall_back_from(from, to, &why, Some((turn, sent)))
                }
                _ => store.fall_back_after(from, to, &why, refused.map(|(turn, _)| turn)),
            };
            match moved {
                Ok(id) => return Ok((id, route.account.clone())),
                Err(e) => skipped.push(format!("{}: {e}.", route.account)),
            }
        }
        Err(format!(
            "{} {} and no other account can take over. {}",
            self.source_label,
            self.cause(),
            skipped.join(" ")
        ))
    }

    fn cause(&self) -> &'static str {
        if self.signed_out {
            "is signed out"
        } else {
            "is out of usage"
        }
    }

    fn why(&self, route: &Route, skipped: &[String]) -> String {
        let until = self
            .until
            .map(crate::clock::moment)
            .map_or_else(String::new, |at| format!(" until {at}"));
        let model = if route.label.is_empty() {
            String::new()
        } else {
            format!(", {}", route.label)
        };
        let mut text = format!(
            "Switched to {}{model}. {} {}{until}. {} was next: {}.",
            route.account,
            self.spent_model.as_ref().map_or_else(
                || self.source_label.clone(),
                |m| format!("{} ({m})", self.source_label)
            ),
            self.cause(),
            route.account,
            route.standing
        );
        for reason in skipped.iter().take(3) {
            text.push(' ');
            text.push_str(reason);
        }
        text
    }

    /// A send whose account was already known to be out.
    pub fn apply(self, store: &Store) -> omarchycode::Result<Done> {
        self.apply_with(store, &Live)
    }

    pub(super) fn apply_with(self, store: &Store, probe: &impl Probe) -> omarchycode::Result<Done> {
        if self.confirm && !probe.still_out(store, &self.from) {
            return start(store, self.target, &self.from, self.input);
        }
        match self.moved(store, probe, None) {
            Ok((id, account)) => {
                let target = Target {
                    thread: Some(id),
                    ..self.target
                };
                match start(store, target, &account, self.input)? {
                    Done::Start(id, input) => Ok(Done::Switched(id, account, input)),
                    other => Ok(other),
                }
            }
            // Its own provider has the last word on whether it can run.
            Err(_) => start(store, self.target, &self.from, self.input),
        }
    }

    pub(super) fn retry_with(
        self,
        store: &Store,
        origin: i64,
        refused: (&str, Option<&DeliveryTarget>),
        probe: &impl Probe,
    ) -> Reply {
        let input = self.input.clone();
        let result = self
            .moved(store, probe, Some(refused))
            .and_then(|(id, account)| {
                let target = Target {
                    thread: Some(id),
                    ..self.target
                };
                match start(store, target, &account, self.input.clone()) {
                    Ok(Done::Start(thread, input)) => Ok(Moved {
                        thread,
                        account,
                        input,
                    }),
                    Ok(_) => Err("The message could not be sent again.".into()),
                    Err(e) => Err(e.to_string()),
                }
            });
        Reply {
            origin,
            input,
            result,
        }
    }
}

fn retry_input(job: &crate::Job) -> Submission {
    let mut input = job.input.clone();
    // The original send has already selected this conversation path.
    if job.live.began() {
        input.edit = None;
        input.resume = None;
    }
    input.delivery = None;
    // The first attempt already installed the goal. Replaying /goal would
    // reset its progress and could append the recovery hint to its text.
    if omarchycode::goal::asked(&input.prompt).is_some() {
        input.prompt = omarchycode::goal::GO_ON.into();
    } else if job.live.began() && !input.prompt.ends_with(RESUME) {
        input.prompt.push_str(RESUME);
    }
    input
}

impl Studio {
    fn sending_account(&self, thread: &crate::Thread) -> String {
        // The last sidebar refresh can precede a handoff or omit a closed pane.
        if let Some(sent) = self
            .store
            .as_ref()
            .and_then(|store| store.prompt_models(thread.id, None).ok())
            .and_then(|mut prompts| prompts.pop_last())
        {
            return sent.1.provider;
        }
        let recent = self
            .data
            .histories
            .get(&thread.id)
            .filter(|h| h.before.is_none());
        recent
            .and_then(|h| {
                let last = h.messages.last()?;
                if !matches!(last.role.as_str(), "user" | "error") {
                    return None;
                }
                h.prompts
                    .range(..=last.id)
                    .next_back()
                    .map(|(_, p)| p.provider.clone())
            })
            .unwrap_or_else(|| thread.provider.clone())
    }

    /// A turn just ended. When its account ran out, the same message goes to
    /// the next account. True when this took over from the usual recovery.
    pub fn continue_elsewhere(&mut self, id: i64, job: &crate::Job, error: &str) -> bool {
        let refused = limit(error, crate::limits::now());
        if refused.is_none() && !signed_out(error) {
            return false;
        }
        let hops = self.fallback.hops.remove(&id).unwrap_or_default();
        let Some(thread) = self.thread(id).cloned() else {
            return false;
        };
        let sender = self.sending_account(&thread);
        if let Some(refused) = &refused {
            self.post_limit(&sender, refused);
        } else {
            let known = &mut self.accounts.known;
            known.insert(sender.clone(), Ok(AccountStatus::SignedOut));
        }
        // A new selection made during this turn belongs to the next send.
        if sender != thread.provider {
            return false;
        }
        self.retry_refused(&thread, job, hops, refused.as_ref())
    }

    fn retry_refused(
        &mut self,
        thread: &crate::Thread,
        job: &crate::Job,
        hops: u8,
        refused: Option<&omarchycode::fallback::Limit>,
    ) -> bool {
        let id = thread.id;
        let queued = self
            .panes()
            .any(|p| p.target.thread == Some(id) && !p.queue.is_empty());
        let Some(turn) = job.live.turn.clone() else {
            return false;
        };
        if hops >= HOPS || queued || self.pending.quit {
            return false;
        }
        let input = retry_input(job);
        let target = Target {
            project: thread.project,
            thread: Some(id),
            parent: None,
        };
        let Some(plan) = self.plan((target, &thread.provider), &input, refused) else {
            return false;
        };
        let Some(worker) = &self.worker else {
            return false;
        };
        let original = job.input.clone();
        let task = worker.task(move |store| {
            let mut reply = plan.retry_with(store, id, (&turn, original.sent_target()), &Live);
            reply.input = original;
            Event::Fallback(Box::new(reply))
        });
        if task.is_err() {
            return false;
        }
        self.fallback.switching.insert(id, hops);
        let cause = if refused.is_some() {
            "is out of usage"
        } else {
            "is signed out"
        };
        self.note = Some(format!(
            "{} {cause}. Looking for another account…",
            self.account_label(&thread.provider)
        ));
        true
    }

    fn post_limit(&mut self, account: &str, refused: &omarchycode::fallback::Limit) {
        let key = format!("refused:{account}:{}", refused.until.unwrap_or(refused.at));
        let title = format!("{} is out of usage", self.account_label(account));
        let body = refused
            .until
            .map(crate::clock::moment)
            .map_or_else(String::new, |at| format!("Back at {at}."));
        self.keep(move |store| {
            store
                .notify_once(
                    &key,
                    Kind::Limit,
                    (&title, &body),
                    &omarchycode::notices::Place::Usage,
                )
                .map(|_| ())
        });
    }

    pub fn fallback_reply(&mut self, reply: Reply, tx: &mut Tx) {
        let origin = reply.origin;
        let hops = self.fallback.switching.remove(&origin).unwrap_or_default();
        let slot = self
            .panes()
            .find(|p| p.target.thread == Some(origin))
            .map(|p| p.number);
        let (thread, account, input) = match reply.result {
            Ok(moved) => (moved.thread, moved.account, moved.input),
            Err(reason) => return self.stay(origin, slot, reply.input, reason),
        };
        if self.jobs.contains_key(&thread) {
            self.refresh();
            return;
        }
        let job = match &self.worker {
            Some(worker) if !self.pending.quit && self.jobs.len() < 16 => {
                worker.run(thread, input).map_err(|e| e.to_string())
            }
            _ => Err("Too many agents are running.".into()),
        };
        let mut unsent = None;
        match job {
            Ok(job) => {
                self.jobs.insert(thread, job);
                self.fallback.hops.insert(thread, hops.saturating_add(1));
                self.note = Some(format!("Continuing with {account}."));
            }
            Err(e) => {
                unsent = Some(reply.input);
                self.note = Some(format!("Moved to {account}, but not sent. {e}"));
            }
        }
        let started = unsent.is_none();
        self.pane_follows(slot, (thread, &account), unsent, tx);
        if started {
            self.dispatch(thread);
        }
        let title = self.thread(origin).map_or_else(
            || format!("Thread {thread}"),
            |t| self.display_title(t).to_owned(),
        );
        let body = format!("Continued with {account}.");
        self.post_thread(Kind::Switch, thread, title, body);
        self.refresh();
    }

    /// Nothing could take over: the draft goes back and the thread says why.
    fn stay(&mut self, origin: i64, slot: Option<u8>, input: Submission, reason: String) {
        let workspace = self.data.workspace;
        if let Some(pane) = slot.and_then(|n| self.pane_mut(n))
            && !pane.composing()
        {
            pane.recover_input(input, workspace);
        }
        let told = reason.clone();
        self.keep(move |store| store.note_fallback(origin, &told));
        self.note = Some(reason);
        self.refresh();
    }

    /// Keep the composer and its draft on the original thread.
    fn pane_follows(
        &mut self,
        slot: Option<u8>,
        (thread, account): (i64, &str),
        unsent: Option<Submission>,
        tx: &mut Tx,
    ) {
        let workspace = self.data.workspace;
        let Some(pane) = slot
            .and_then(|n| self.pane_mut(n))
            .filter(|p| p.target.thread == Some(thread))
        else {
            return;
        };
        account.clone_into(&mut pane.provider);
        if let Some(input) = unsent.filter(|_| pane.queue.is_empty() && !pane.composing()) {
            pane.recover_input(input, workspace);
        }
        if self.active.target.thread == Some(thread) {
            self.follow(thread, tx);
        }
        self.persist();
    }
}
