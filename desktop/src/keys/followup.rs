//! One mapping for the prompt editor, the buttons and shortcut search.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intent {
    Line,
    Submit,
    Now,
}

#[derive(Clone, Copy)]
pub struct Shortcuts {
    pub multiline: bool,
    pub now_first: bool,
}

impl Shortcuts {
    pub fn submit(self) -> &'static str {
        if self.multiline { "mod+enter" } else { "enter" }
    }

    pub fn alternate(self) -> &'static str {
        if self.multiline {
            "mod+shift+enter"
        } else {
            "mod+enter"
        }
    }

    pub fn now(self) -> &'static str {
        if self.now_first {
            self.submit()
        } else {
            self.alternate()
        }
    }

    pub fn queue(self) -> &'static str {
        if self.now_first {
            self.alternate()
        } else {
            self.submit()
        }
    }

    pub fn bindings(self) -> [(&'static str, &'static str); 4] {
        let line = if self.multiline {
            "enter"
        } else {
            "shift+enter"
        };
        [
            ("Send", self.submit()),
            ("New line", line),
            ("Queue follow-up", self.queue()),
            ("Send now", self.now()),
        ]
    }

    /// An empty editor never promotes a waiting message on plain Enter.
    /// Keep the original shifted shortcut when Enter alone submits.
    pub fn enter(self, command: bool, shift: bool, follow_up: bool) -> Intent {
        if !command && (shift || self.multiline) {
            return Intent::Line;
        }
        if !follow_up {
            return if command && (shift || !self.multiline) {
                Intent::Now
            } else {
                Intent::Submit
            };
        }
        let alternate = if self.multiline { shift } else { command };
        if (shift && !self.multiline) || alternate != self.now_first {
            Intent::Now
        } else {
            Intent::Submit
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Intent::*, Shortcuts};

    #[test]
    fn queue_is_the_default_and_both_shortcuts_can_interrupt() {
        let keys = Shortcuts {
            multiline: false,
            now_first: false,
        };
        assert_eq!(keys.enter(false, false, true), Submit);
        assert_eq!(keys.enter(true, false, true), Now);
        assert_eq!(keys.enter(true, true, true), Now);
        assert_eq!(keys.enter(false, true, true), Line);
    }

    #[test]
    fn shortcuts_match_the_keys_shown_for_both_preferences() {
        for multiline in [true, false] {
            for now_first in [true, false] {
                let keys = Shortcuts {
                    multiline,
                    now_first,
                };
                for (name, chord) in keys.bindings() {
                    let expected = match name {
                        "New line" => Line,
                        "Send now" => Now,
                        "Send" if now_first => Now,
                        _ => Submit,
                    };
                    assert_eq!(
                        keys.enter(chord.contains("mod"), chord.contains("shift"), true),
                        expected,
                        "{name} {chord}"
                    );
                }
            }
        }
    }

    #[test]
    fn promoting_the_first_message_always_requires_a_modifier() {
        for multiline in [true, false] {
            for now_first in [true, false] {
                let keys = Shortcuts {
                    multiline,
                    now_first,
                };
                assert_ne!(keys.enter(false, false, false), Now);
                assert_eq!(keys.enter(true, multiline, false), Now);
                assert_eq!(keys.enter(false, true, false), Line);
            }
        }
    }
}
