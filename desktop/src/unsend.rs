//! A message goes out the moment it is sent. The window is saved first, so
//! nothing typed is lost if the send stops halfway.

use crate::{Change, Job, Studio};
use rune::Tx;

pub enum Stage {
    Preparing,
    Cancelled,
}

impl Job {
    /// Lets the waiting worker reach the provider.
    pub fn dispatch(&mut self) -> bool {
        self.gate
            .take()
            .is_some_and(|gate| gate.try_send(()).is_ok())
    }
}

impl Studio {
    /// Saves the window, then lets the message go to the provider.
    pub fn dispatch(&mut self, id: i64) {
        if let Err(error) = self.save_workspace() {
            self.take_back(id);
            self.note = Some(format!("Not sent. Could not save the draft. {error}"));
            return;
        }
        if self.jobs.get_mut(&id).is_some_and(|job| !job.dispatch()) {
            let switching = self
                .jobs
                .get(&id)
                .is_some_and(|job| job.input.resume.is_some());
            self.take_back(id);
            self.note = Some(if switching {
                "Could not start the selected agent.".into()
            } else {
                "Not sent. Your message is back in the draft.".into()
            });
            if let Err(error) = self.save_workspace() {
                self.note = Some(format!(
                    "Not sent. The draft is only in this window. {error}"
                ));
            }
        }
    }

    /// Puts an unsent message back where the person wrote it.
    pub fn take_back(&mut self, id: i64) {
        let workspace = self.data.workspace;
        // Dropping the job ends its worker without opening the provider.
        let Some(job) = self.jobs.remove(&id) else {
            return;
        };
        if let Some(pane) = self.home_or_new(id) {
            if job.input.resume.is_some() {
                pane.queue.pause();
            } else if pane.composing() || job.input.delivery.is_some() {
                pane.queue.restore(job.input);
            } else {
                pane.queue.pause();
                pane.recover_input(job.input, workspace);
            }
        }
    }

    pub fn withdraw_send(&mut self, id: i64, turn: String) {
        if self.home(id).is_some_and(|pane| {
            (pane.composing() || !pane.incoming.is_empty()) && pane.queue.recovery_full()
        }) {
            self.note = Some("Clear space in the queue before undoing this send.".into());
            return;
        }
        if let Some(job) = self.jobs.get(&id) {
            if job.live.turn.as_ref() != Some(&turn) {
                return;
            }
            job.stop();
        }
        self.cancel_switch(id, &turn);
        if let Some(pane) = self.home_mut(id) {
            pane.queue.pause();
        }
        self.write(Change::Withdraw(id, turn));
    }

    pub fn confirm_removal(&mut self, thread: i64, id: i64, version: i64, branch: Option<i64>) {
        let confirmed = self.pending.delete_message.take() == Some(id);
        if branch.is_none() || confirmed {
            self.write(Change::DeleteMessage(thread, id, version, branch));
        }
    }

    pub fn reconcile_deletions(&mut self) {
        self.pending.deletions.retain(|id, deletion| {
            self.data.overview.threads.iter().any(|t| t.id == *id)
                && self
                    .data
                    .histories
                    .get(id)
                    .is_none_or(|h| deletion.matches(h.stamp))
        });
    }

    pub fn undo_delete(&mut self, thread: i64) {
        if self.active.target.thread == Some(thread)
            && let Some(deletion) = self.pending.deletions.get(&thread)
        {
            self.write(Change::RestoreMessage(thread, deletion.clone()));
        }
    }

    fn history_changed(&mut self, thread: i64) {
        self.find.invalidate(thread);
        self.reports.remove(&thread);
        self.pending.deletions.remove(&thread);
    }

    pub fn removed_message(&mut self, thread: i64, deletion: omarchycode::Deletion) {
        self.history_changed(thread);
        self.pending.deletions.insert(thread, deletion);
        self.note = Some("Deleted from conversation. File changes remain.".into());
    }

    pub fn restored_message(&mut self, thread: i64) {
        self.history_changed(thread);
        self.note = Some("Deletion undone.".into());
    }

    pub fn restore_send(&mut self, thread: i64, input: crate::worker::Submission) {
        self.history_changed(thread);
        self.position_page(thread, None);
        let workspace = self.data.workspace;
        let Some(pane) = self.home_or_new(thread) else {
            return;
        };
        let place = if pane.composing() || !pane.incoming.is_empty() {
            if pane.queue.recovery_full() {
                self.note = Some("Send undone. No room in the queue to restore the draft.".into());
                return;
            }
            pane.queue.restore(input);
            "paused queue"
        } else {
            pane.recover_input(input, workspace);
            "composer"
        };
        self.note = Some(format!(
            "Send undone. Message in the {place}. File changes remain."
        ));
        if let Err(error) = self.save_workspace() {
            self.note = Some(format!("Draft restored in this window only. {error}"));
        }
    }

    pub fn composer_escape(&mut self, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
        if event.key != rune::Key::Escape || self.panel.is_some() {
            return false;
        }
        if self.pending.delete_message.take().is_some() {
            return true;
        }
        // Escape while dictating throws the recording away and nothing else.
        if self.speech.dictation.recording() {
            self.dictate(crate::dictation::Input::Discard, tx);
            return true;
        }
        if self.pending.sending.is_some() {
            self.pending.sending = Some(Stage::Cancelled);
            self.note = Some("Not sent. Nothing reached the provider.".into());
            return true;
        }
        // A long prompt gets small first. Another Escape stops the agent.
        self.shrink_first(tx) || self.escape_send(tx)
    }

    pub fn escape_send(&mut self, tx: &mut Tx) -> bool {
        let Some(id) = self.active.target.thread else {
            return false;
        };
        if self.withdraw_last(id, tx) {
            return true;
        }
        if !self.thread_running(id) {
            return false;
        }
        if !self.active.composing() {
            self.stop_thread(id);
        }
        true
    }
}
