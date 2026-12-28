//! Changing a waiting message where it stands.

use super::{Studio, Submission, Tag};
use crate::inplace::What;
use anyhow::{Context, Result, ensure};
use omarchycode::Citation;
use rune::{El, Tx};

const GONE: &str = "It was already sent. Copy your text to send it again.";

fn body(input: &Submission) -> Result<&str> {
    let prefix = Citation::prefix(&input.quotes)?;
    input
        .prompt
        .strip_prefix(&prefix)
        .context("The saved quotes changed.")
}

pub(super) fn preview(input: &Submission) -> String {
    let text = if input.quotes.is_empty() {
        input.prompt.as_str()
    } else {
        body(input)
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&input.prompt)
    };
    text.trim()
        .chars()
        .take(600)
        .map(|ch| {
            if ch.is_control() && ch != '\n' {
                ' '
            } else {
                ch
            }
        })
        .collect()
}

fn revised(input: &Submission, draft: &str) -> Result<String> {
    ensure!(
        !omarchycode::local_prompt(draft) && !omarchycode::organize::triggered(draft),
        "Run commands from the composer instead."
    );
    ensure!(
        draft.len() <= omarchycode::MAX_PROMPT_BYTES,
        "Shorten the queued message."
    );
    let mut prompt = Citation::prefix(&input.quotes)?;
    prompt.push_str(draft);
    omarchycode::validate_body(&prompt)?;
    Ok(prompt)
}

impl Studio {
    /// The waiting message being changed. Its line stops in front of it.
    pub(super) fn editing_queued(&self) -> Option<Tag> {
        match self.inplace.as_ref()?.what {
            What::Queued(_, tag) => Some(tag),
            What::Message(..) => None,
        }
    }

    pub(super) fn edit_queued(&mut self, thread: i64, tag: Tag, tx: &mut Tx) {
        let found = self
            .home(thread)
            .and_then(|p| p.queue.items.iter().find(|item| item.tag == tag))
            .context(GONE)
            .and_then(|item| body(item).map(|text| (text.to_owned(), item.files.clone())));
        match found {
            Ok((text, files)) => self.edit_in_place(What::Queued(thread, tag), text, files, tx),
            Err(error) => self.note = Some(error.to_string()),
        }
    }

    pub(crate) fn save_queued(&mut self, thread: i64, tag: Tag, draft: &str) -> Result<()> {
        self.store_queued_edit(thread, tag, draft, None)
    }

    fn store_queued_edit(
        &mut self,
        thread: i64,
        tag: Tag,
        draft: &str,
        target: Option<omarchycode::DeliveryTarget>,
    ) -> Result<()> {
        let files = self
            .inplace
            .as_ref()
            .filter(|e| e.what == What::Queued(thread, tag))
            .context(GONE)?
            .files
            .selected
            .clone();
        let item = self
            .home_mut(thread)
            .and_then(|p| p.queue.item_mut(tag))
            .context(GONE)?;
        // Save alone never changes the authorized destination.
        let new = revised(item, draft)?;
        let previous = item.clone();
        item.files = files;
        item.empty_draft = None;
        if let Some(target) = target {
            item.delivery = Some(target);
        }
        item.prompt = new;
        if let Err(error) = self.save_workspace() {
            if let Some(item) = self.home_mut(thread).and_then(|p| p.queue.item_mut(tag)) {
                *item = previous;
            }
            return Err(error.context("Could not save. Your edit is still here."));
        }
        Ok(())
    }

    pub(super) fn queued_editor(&self, thread: i64, input: &Submission) -> Option<El> {
        let editor = self
            .inplace
            .as_ref()
            .filter(|e| e.what == What::Queued(thread, input.tag))?;
        Some(self.bubble_editor(editor))
    }
}

impl Studio {
    pub(crate) fn queue_destination(&self, thread: i64) -> Result<omarchycode::DeliveryTarget> {
        if self.origin(thread).is_some() {
            return Ok(crate::guests::nowhere());
        }
        let pane = self.home(thread).context(GONE)?;
        let store = self.store.as_ref().context("Reopen this workspace.")?;
        Ok(store.delivery_target(thread, &pane.provider)?)
    }

    // Check before interrupting a worker. A stale item needs a new, explicit
    // Send from the editor. A background retry must never grant that consent.
    pub(super) fn review_before_send(&mut self, id: i64, tag: Tag, tx: &mut Tx) -> bool {
        let Some(pane) = self.home(id) else {
            return true;
        };
        let Some(item) = pane.queue.items.iter().find(|i| i.tag == tag) else {
            return true;
        };
        if item.awaiting.is_some() {
            return false;
        }
        let provider = pane.provider.clone();
        match self.queue_destination(id) {
            Ok(target) if item.delivery.as_ref() == Some(&target) => return false,
            Err(error) => self.note = Some(error.to_string()),
            Ok(_) => {
                if let Some(pane) = self.home_mut(id) {
                    pane.queue.pause();
                }
                self.edit_queued(id, tag, tx);
                if self.editing_queued() == Some(tag) {
                    self.note = Some(format!(
                        "Conversation or settings changed. Review before sending to {provider}."
                    ));
                }
                self.save_queue();
            }
        }
        true
    }

    pub(crate) fn send_queued_edit(
        &mut self,
        id: i64,
        tag: Tag,
        draft: &str,
        reviewed: Option<&omarchycode::DeliveryTarget>,
    ) -> Result<()> {
        let target = self.queue_destination(id)?;
        let pane = self.home(id).context(GONE)?;
        let at = pane.queue.at(tag).context(GONE)?;
        let item = pane.queue.items.get(at).context(GONE)?;
        let running = pane.queue.running;
        ensure!(
            item.doubt.is_none(),
            "Check whether the message arrived first."
        );
        ensure!(
            reviewed == Some(&target) || item.delivery.as_ref() == Some(&target),
            "Conversation or settings changed. Review before sending to {}.",
            pane.provider
        );
        ensure!(
            running
                || (!self.thread_running(id)
                    && !self.switching_account(id)
                    && !self.pending.write
                    && !self.pending.quit
                    && self.worker.is_some()
                    && self.jobs.len() < 16),
            "Wait for the current turn or save this edit in the queue."
        );
        self.store_queued_edit(id, tag, draft, Some(target))?;
        self.note = None;
        // An active line keeps its order. Sending one paused message does
        // not authorize any of the other paused messages.
        if !running {
            self.send_at(id, at);
        }
        Ok(())
    }
}
