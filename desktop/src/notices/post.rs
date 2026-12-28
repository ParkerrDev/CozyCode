//! What this window posts to the notification list, and which new models it
//! tells the desktop about.
use crate::{Event, Store, Studio, picker::Choice};
use omarchycode::{
    frontier::{Sighting, key},
    notices::{Kind, Place, desktop},
};
use std::collections::BTreeMap;

/// An event told once by its key: the key, its kind, title, text and place.
type Once = (String, Kind, String, String, Place);

fn listed(command: &str) -> Option<&'static str> {
    match command {
        "codex" => Some("Codex"),
        "claude" => Some("Claude"),
        "opencode" => Some("OpenCode"),
        _ => None,
    }
}

impl Studio {
    /// Runs one change to the list off the UI thread, then shows it.
    pub fn keep(&mut self, work: impl FnOnce(&Store) -> omarchycode::Result<()> + Send + 'static) {
        let Some(worker) = &self.worker else { return };
        let task = worker.task(move |store| match work(store) {
            Ok(()) => Event::Refresh,
            Err(e) => Event::Failed(format!("Could not update notifications. {e}")),
        });
        if let Err(e) = task {
            self.note = Some(e.to_string());
        }
    }

    /// A thread is being read: on screen, in the window in front.
    fn watching(&self, thread: i64) -> bool {
        !self.effects.away
            && self.panel.is_none()
            && self.panes().any(|p| p.target.thread == Some(thread))
            && (!self.expanded || self.active.target.thread == Some(thread))
    }

    pub fn thread_title(&self, id: i64) -> String {
        self.thread(id).map_or_else(
            || format!("Thread {id}"),
            |t| self.display_title(t).to_owned(),
        )
    }

    /// A turn ended with a reply, or with an error the user did not cause.
    pub fn post_turn(&mut self, id: i64, error: Option<&str>) {
        let title = self.thread_title(id);
        let (kind, body) = error.map_or((Kind::Finished, "Turn finished.".to_owned()), |e| {
            (Kind::Failed, e.to_owned())
        });
        self.announce(kind, id);
        self.post_thread(kind, id, title, body);
    }

    /// Posted unread, unless the user is looking at that thread.
    pub fn post_thread(&mut self, kind: Kind, id: i64, title: String, body: String) {
        let read = self.watching(id);
        self.keep(move |store| {
            let row = store.notify(kind, &title, &body, &Place::Thread(id))?;
            if read {
                store.read_notices(Some(row), 0)?;
            }
            Ok(())
        });
    }

    /// An agent asked for a decision, or got one.
    pub fn permission_changed(&mut self, id: i64, request: Option<omarchycode::Permission>) {
        if let Some(asked) = &request
            && self
                .jobs
                .get(&id)
                .and_then(|job| job.permission.as_ref())
                .is_some_and(|shown| shown.ticket == asked.ticket)
        {
            return;
        }
        match &request {
            Some(asked) => {
                let need = if asked.question().is_some() {
                    "an answer"
                } else {
                    "approval"
                };
                let title = format!("{} needs {need}", self.thread_title(id));
                let what = asked.summary();
                self.announce(Kind::Approval, id);
                self.post_thread(Kind::Approval, id, title, what);
            }
            None => self.keep(move |s| s.read_thread_notices(id)),
        }
        if let Some(job) = self.jobs.get_mut(&id) {
            job.permission = request;
        }
        self.clear_questions();
    }

    /// Marks the open thread's notices read when it comes on screen.
    pub fn sync_notices(&mut self) {
        let open = self
            .active
            .target
            .thread
            .filter(|_| !self.effects.away && self.panel.is_none());
        if self.worker.is_none() || self.notices.seen == open {
            return;
        }
        self.notices.seen = open;
        let Some(id) = open else { return };
        let unread = self
            .data
            .notices
            .iter()
            .any(|n| n.unread && n.target == Place::Thread(id));
        if unread {
            self.keep(move |s| s.read_thread_notices(id));
        }
    }

    /// Accounts that ran out or have a reset, and an update, each told once.
    pub fn post_changes(&mut self) {
        let mut events = self.account_events();
        if let Some(tag) = self.update.waiting() {
            events.push((
                format!("update:{tag}"),
                Kind::Update,
                format!("CozyCode {tag} is available"),
                "Download it from About in Settings.".into(),
                Place::Updates,
            ));
        }
        events.retain(|e| !self.notices.posted.contains(&e.0));
        if events.is_empty() || self.worker.is_none() {
            return;
        }
        if self.notices.posted.len() > 512 {
            self.notices.posted.clear();
        }
        self.notices
            .posted
            .extend(events.iter().map(|e| e.0.clone()));
        let shown = self.library_ui.interactive && self.options.now.notify_resets;
        self.keep(move |store| {
            for (key, kind, title, body, place) in &events {
                let new = store.notify_once(key, *kind, (title, body), place)?;
                if shown && new.is_some() && *kind == Kind::Reset {
                    // The list has it either way.
                    let _shown = desktop(title, body);
                }
            }
            Ok(())
        });
    }

    fn account_events(&self) -> Vec<Once> {
        let mut events = Vec::new();
        let now = crate::limits::now();
        for account in self
            .usage_groups()
            .iter()
            .flat_map(|g| &g.accounts)
            .take(64)
        {
            let name = &account.name;
            let credits = account.credits.unwrap_or_default();
            if account.enabled && self.reset_available(account, now) {
                let label = self.account_label(name);
                events.push((
                    format!(
                        "reset:{name}:{credits}:{}",
                        account.credit_expires.as_deref().unwrap_or("")
                    ),
                    Kind::Reset,
                    format!("Usage reset available on {label}"),
                    if credits == 1 {
                        "1 reset credit is ready to use.".into()
                    } else {
                        format!("{credits} reset credits are ready to use.")
                    },
                    Place::Usage,
                ));
                events.extend(expiring(account, &label, now));
            }
            let told = self.data.fallback.limits.get(name);
            if told.is_some_and(|l| l.holds(crate::limits::now())) {
                // The turn it stopped already said so.
                continue;
            }
            for window in account.windows.iter().filter(|w| w.used >= 100.).take(8) {
                events.push((
                    format!(
                        "limit:{name}:{}:{}",
                        window.label,
                        window.resets_at.as_deref().unwrap_or("")
                    ),
                    Kind::Limit,
                    format!("{} is out of usage", self.account_label(name)),
                    format!("{} limit reached.", window.label),
                    Place::Usage,
                ));
            }
        }
        events
    }

    /// Keeps model lists that were just read, and looks for new models. A list
    /// on this computer and one from the provider are told apart, because the
    /// provider's can be longer.
    pub fn saw_lists(&mut self, from: &'static str, lists: &crate::picker::Catalog) {
        for (name, models) in lists.iter().take(64) {
            if !models.is_empty() {
                self.notices
                    .lists
                    .insert((from, name.clone()), models.clone());
            }
        }
        self.sight_lists();
    }

    /// Compares the model lists on hand with the models seen before.
    pub fn sight_lists(&mut self) {
        // A list read before the scores would miss how good a model is.
        if self.selector.scores.loading() {
            return;
        }
        let scores = self.selector.scores.models();
        let best = scores.values().map(|(_, s)| *s).reduce(f64::max);
        let mut lists = Vec::new();
        for ((from, name), models) in self.notices.lists.iter().take(128) {
            let profile = self.data.profiles.iter().find(|p| p.name == *name);
            let Some(title) = profile.and_then(|p| listed(&p.command)) else {
                continue;
            };
            lists.push((format!("{from}:{name}"), sightings(title, models, &scores)));
        }
        let board = scores
            .iter()
            .map(|(id, (name, score))| Sighting {
                id: id.clone(),
                name: name.clone(),
                score: Some(*score),
                provider: None,
                leads: false,
            })
            .collect();
        // The providers' own lists go first: they say whose model it is.
        lists.push(("scores".into(), board));
        let shown = self.library_ui.interactive && self.options.now.notify_models;
        self.keep(move |store| {
            for (source, models) in &lists {
                for (title, body) in store.sight_models(source, models, best)? {
                    if shown {
                        // The list has it either way.
                        let _shown = desktop(&title, &body);
                    }
                }
            }
            Ok(())
        });
    }
}

/// The last day of a reset, told on its own.
fn expiring(account: &omarchycode::UsageAccount, label: &str, now: i64) -> Option<Once> {
    let raw = account.credit_expires.as_deref()?;
    crate::limits::time_until(raw, now).filter(|s| *s < 86_400)?;
    let left = omarchycode::quota::expires_in(account, now)?;
    Some((
        format!("reset-soon:{}:{raw}", account.name),
        Kind::Reset,
        format!("Usage reset on {label} expires soon"),
        format!("Expires in {left}."),
        Place::Usage,
    ))
}

pub(super) fn sightings(
    title: &str,
    models: &[Choice],
    scores: &BTreeMap<String, (String, f64)>,
) -> Vec<Sighting> {
    models
        .iter()
        .take(512)
        .enumerate()
        .map(|(at, m)| Sighting {
            id: m.id.clone(),
            name: m.display().0.to_owned(),
            score: scores.get(&key(&m.id)).map(|(_, s)| *s),
            provider: Some(title.into()),
            // OpenCode lists models of many makers, in no order of its own.
            leads: at == 0 && title != "OpenCode",
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Kind, Place, expiring};
    use omarchycode::UsageAccount;

    #[test]
    fn expiry_notice_names_the_provider_and_account_and_respects_the_deadline() {
        let account = UsageAccount {
            name: "Work".into(),
            credit_expires: Some("1970-01-02T00:30:00Z".into()),
            ..Default::default()
        };
        let notice = |at| expiring(&account, "Claude (Work)", at);
        assert!(notice(0).is_none());
        assert!(
            notice(86_400).is_some_and(|(_, kind, title, body, target)| {
                kind == Kind::Reset
                    && title.contains("Claude (Work)")
                    && body.contains("30m")
                    && target == Place::Usage
            })
        );
        assert!(notice(88_200).is_none());
    }
}
