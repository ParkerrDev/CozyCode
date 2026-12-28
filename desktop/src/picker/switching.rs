use crate::{
    Action, Pane, Panel, Studio,
    controls::{CAPTION, LABEL, button},
    worker::Submission,
};
use anyhow::{Context, Result, ensure};
use omarchycode::{QueuedSelection, SelectionChange};
use rune::{El, Tx, row, text};

impl Studio {
    pub(crate) fn selection_changed(&mut self, change: SelectionChange) {
        let id = change.id;
        self.active.provider = change.provider;
        self.configured(id);
        let Some(mut pick) = change.queued else {
            return;
        };
        self.active.queue.reselect(&pick);
        if let Some(prior) = self.selector.queued.remove(&id)
            && prior.turn == pick.turn
            && prior.after == pick.before
        {
            pick.before = prior.before;
            pick.original = prior.original;
        }
        if pick.before != pick.after {
            self.selector.queued.insert(id, pick);
        }
        if let Err(error) = self.save_workspace() {
            self.note = Some(format!("Could not save the queue. {error}"));
        }
    }

    pub(crate) fn selection_row(&self, pane: &Pane, menu: bool) -> Option<El> {
        let open = matches!(self.panel, Some(Panel::Presets | Panel::Picker))
            && pane.number == self.active.number;
        if open != menu {
            return None;
        }
        let id = pane.target.thread?;
        let pick = self.selector.queued.get(&id)?;
        let c = self.data.colors;
        let mut line = row()
            .w_full()
            .center_y()
            .gap(6.)
            .px(if menu { 12. } else { 4. })
            .h(32.);
        if self.selector.forcing.contains_key(&id) {
            return Some(line.child(text("Switching…").font(LABEL).color(c.muted)));
        }
        let label = self.queued_label(pane);
        line = line.child(
            text(label.clone())
                .help(label)
                .font(CAPTION)
                .color(c.muted)
                .grow(1.)
                .min_w(0.)
                .shrink()
                .truncate(),
        );
        let switch = button(
            format!("switch-now-{id}"),
            "Switch now",
            c,
            Action::SwitchNow(id, pick.turn.clone()),
        )
        .help("Stop this turn and continue the request with the queued settings and its files")
        .h(26.)
        .px(8.)
        .fill(c.tint)
        .radius(c.soft(7.))
        .disabled(self.pending.write || self.jobs.get(&id).is_some_and(crate::Job::stopping))
        .child(text("Switch now").font(LABEL).color(c.text));
        Some(line.child(switch))
    }

    fn queued_label(&self, pane: &Pane) -> String {
        let account = self.account_label(&pane.provider);
        let (model, effort) = self.model_label(pane);
        let level = effort.map_or_default(|v| format!(" · {v}"));
        let fast = if !self.fast_offered(pane) {
            ""
        } else if self.fast_on(pane) {
            " · Fast"
        } else {
            " · Standard"
        };
        let model = if self.effective_selection(pane).0.is_some() {
            format!(" · {model}")
        } else {
            String::new()
        };
        format!("Queued · {account}{model}{level}{fast}")
    }

    pub(crate) fn switching_now(&self) -> bool {
        !self.selector.forcing.is_empty()
    }

    pub(crate) fn switch_now(&mut self, id: i64, turn: &str, tx: &mut Tx) {
        let Some(pick) = self.selector.queued.get(&id).filter(|p| p.turn == turn) else {
            return;
        };
        if self.pending.write
            || self.pending.quit
            || self.selector.forcing.contains_key(&id)
            || self.worker.is_none()
        {
            return;
        }
        if let Some(job) = self.jobs.get(&id) {
            if job.stopping() || job.live.turn.as_deref() != Some(turn) || job.input.organizer {
                self.note = Some("This turn cannot switch now. Your choice is queued.".into());
                return;
            }
        } else if self.jobs.len() >= 16 {
            self.note = Some("All agents are busy. Your choice is queued.".into());
            return;
        }
        let Some(store) = &self.store else { return };
        match store.interrupt_for_selection(id, pick) {
            Ok(goal) => {
                self.selector.forcing.insert(id, goal);
                if self.panel.is_some() {
                    self.dismiss(tx);
                }
                self.refresh();
            }
            Err(error) => self.note = Some(error.to_string()),
        }
    }

    /// A turn owned by another local window has no Finished event here.
    pub(crate) fn follow_selections(&mut self) {
        let ended: Vec<_> = self
            .selector
            .queued
            .iter()
            .filter(|(id, pick)| {
                !self.jobs.contains_key(id)
                    && self.facts(**id).and_then(|f| f.turn.as_ref()) != Some(&pick.turn)
            })
            .map(|(&id, pick)| (id, pick.turn.clone()))
            .collect();
        for (id, turn) in ended {
            self.finish_selection(id, Some(&turn), false);
        }
    }

    pub(crate) fn cancel_switch(&mut self, id: i64, turn: &str) {
        if self
            .selector
            .queued
            .get(&id)
            .is_some_and(|p| p.turn == turn)
        {
            self.selector.forcing.remove(&id);
        }
    }

    pub(crate) fn finish_selection(&mut self, id: i64, turn: Option<&str>, stopped: bool) -> bool {
        if self
            .selector
            .queued
            .get(&id)
            .is_none_or(|p| Some(p.turn.as_str()) != turn)
        {
            return false;
        }
        let Some(pick) = self.selector.queued.remove(&id) else {
            return false;
        };
        let Some(goal) = self.selector.forcing.remove(&id) else {
            return false;
        };
        // The switch requests a store stop. A separate local cancellation
        // means the user pressed Stop or sent a different message instead.
        if stopped {
            return false;
        }
        self.finished_switches(id);
        if let Err(error) = self.continue_selection(id, pick, goal.as_ref()) {
            self.turn_ended(id, false);
            self.note = Some(error.to_string());
        }
        true
    }

    fn continue_selection(
        &mut self,
        id: i64,
        pick: QueuedSelection,
        goal: Option<&omarchycode::goal::Goal>,
    ) -> Result<()> {
        ensure!(
            !self.pending.quit && self.jobs.len() < 16,
            "Could not start the selected agent."
        );
        let store = self.store.as_ref().context("Workspace closed")?;
        let worker = self.worker.as_ref().context("Worker unavailable")?;
        let (files, resume) = store.continue_selection(id, &pick, goal)?;
        let prompt = if goal.is_some() {
            omarchycode::goal::GO_ON
        } else {
            omarchycode::CONTINUE_SELECTION
        };
        let mut input = Submission::plain(prompt.into(), pick.after.clone());
        input.delivery = Some(pick.after);
        input.files = files;
        input.resume = Some(Box::new(resume));
        let job = worker.run(id, input)?;
        self.jobs.insert(id, job);
        self.find.invalidate(id);
        self.dispatch(id);
        Ok(())
    }
}
