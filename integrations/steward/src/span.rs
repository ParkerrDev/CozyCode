//! What is recorded: a span of attention.

use crate::time::{Millis, SECOND};

/// The window that has the person's attention.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Window {
    /// The window's class: what Hyprland calls the application.
    pub app: String,
    /// The window's title. Present only where titles are being kept, which
    /// they are not unless the person turned it on: titles hold private things.
    pub title: Option<String>,
}

impl Window {
    /// A window of `app` with no title.
    #[must_use]
    pub fn new(app: impl Into<String>) -> Self {
        Self {
            app: app.into(),
            title: None,
        }
    }

    /// The same window with a title.
    #[must_use]
    pub fn titled(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }
}

/// A stretch of time during which one window had the person's attention: it
/// was focused, and the person was at the machine.
///
/// A span never crosses local midnight, so a day's total is the sum of that
/// day's spans.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub app: String,
    pub title: Option<String>,
    /// When it began, in milliseconds since the Unix epoch.
    pub start: Millis,
    /// When it ended, in milliseconds since the Unix epoch.
    pub end: Millis,
}

impl Span {
    /// How long the span lasted, in milliseconds. Never negative.
    #[must_use]
    pub fn millis(&self) -> Millis {
        self.end.saturating_sub(self.start).max(0)
    }

    /// How long the span lasted, in whole seconds.
    #[must_use]
    pub fn seconds(&self) -> u64 {
        u64::try_from(self.millis() / SECOND).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_span_lasts_from_its_start_to_its_end_and_never_less_than_nothing() {
        let span = Span {
            app: "kitty".into(),
            title: None,
            start: 1_000,
            end: 4_999,
        };
        assert_eq!(span.millis(), 3_999);
        assert_eq!(span.seconds(), 3);
        let backwards = Span { end: 500, ..span };
        assert_eq!(backwards.millis(), 0);
    }

    #[test]
    fn a_window_has_a_title_only_when_it_is_given_one() {
        assert_eq!(Window::new("kitty").title, None);
        assert_eq!(Window::new("kitty").titled("~").title.as_deref(), Some("~"));
    }
}
