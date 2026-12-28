//! Where observations come from.
//!
//! The core knows nothing of Hyprland or Wayland. A [`Source`] watches one
//! thing about the person's session and reports it as [`Signal`]s; the core
//! decides what the signals add up to. Another compositor is another
//! implementation of this trait and nothing else.

use crate::note::Note;
use crate::span::Window;
use std::time::Duration;

/// One thing a source has to say about the session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Signal {
    /// The focused window changed. `None` means no window has focus.
    Focus(Option<Window>),
    /// The person is at the machine (`true`) or has been away from it for
    /// the idle timeout (`false`).
    Present(bool),
    /// The session is locked (`true`) or unlocked (`false`).
    Locked(bool),
}

/// What a source hands back when it is asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    /// Something happened.
    Signal(Signal),
    /// Something worth telling the person about the source itself, such as a
    /// lost connection. Never about what the person is doing.
    Note(Note),
}

/// A source of signals.
///
/// It is asked in a loop, on a thread of its own, and never blocks for longer
/// than the wait it is given: that is how the daemon stops it.
pub trait Source: Send {
    /// A short name for messages: `"hyprland"`.
    fn name(&self) -> &'static str;

    /// The next thing to report, waiting at most `wait` for it. `Ok(None)`
    /// means nothing happened in that time.
    ///
    /// # Errors
    ///
    /// An error means the source can never work again, and it is not asked
    /// any more. Trouble that may pass (a compositor restarting) is not an
    /// error: the source retries itself and tells of it with [`Item::Note`].
    fn poll(&mut self, wait: Duration) -> Result<Option<Item>, SourceError>;
}

/// Why a source stopped for good.
#[derive(Debug, thiserror::Error)]
pub enum SourceError {
    /// The source cannot work here, and will not start to. `instead` says
    /// what the daemon does without it.
    #[error("{why}; {instead}")]
    Unavailable { why: String, instead: &'static str },
}

/// A source that plays a fixed script, for tests: each entry is handed back
/// once, in order, and then the source goes quiet.
#[derive(Debug)]
pub struct Scripted {
    name: &'static str,
    items: std::collections::VecDeque<Item>,
}

impl Scripted {
    /// A source that reports `items` in order.
    #[must_use]
    pub fn new(name: &'static str, items: impl IntoIterator<Item = Item>) -> Self {
        Self {
            name,
            items: items.into_iter().collect(),
        }
    }
}

impl Source for Scripted {
    fn name(&self) -> &'static str {
        self.name
    }

    fn poll(&mut self, wait: Duration) -> Result<Option<Item>, SourceError> {
        if let Some(item) = self.items.pop_front() {
            return Ok(Some(item));
        }
        // Quiet, but polite about the time it was given.
        std::thread::sleep(wait.min(Duration::from_millis(20)));
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scripted_source_reports_its_items_once_in_order_then_goes_quiet() {
        let mut source = Scripted::new(
            "test",
            [
                Item::Signal(Signal::Present(false)),
                Item::Signal(Signal::Locked(true)),
            ],
        );
        let wait = Duration::from_millis(1);
        assert_eq!(
            source.poll(wait).unwrap(),
            Some(Item::Signal(Signal::Present(false)))
        );
        assert_eq!(
            source.poll(wait).unwrap(),
            Some(Item::Signal(Signal::Locked(true)))
        );
        assert_eq!(source.poll(wait).unwrap(), None);
        assert_eq!(source.name(), "test");
    }
}
