//! The other computer shows only the end of an answer while it is written.
//! This finds what is new in each look.

#[derive(Default)]
pub struct Words(String);

/// Words are missing between two looks.
struct Gap;

impl Words {
    /// What follows the words from last time, and whether that is another
    /// message. A gap is marked. `clipped` says the message began earlier, and
    /// `called` that a tool was called since, so words after a gap are not of
    /// the same message.
    pub fn next(&mut self, now: &str, clipped: bool, called: bool) -> (bool, String) {
        if !clipped && !now.is_empty() {
            let before = std::mem::replace(&mut self.0, now.to_owned());
            return match now.strip_prefix(before.as_str()) {
                Some(rest) => (false, rest.to_owned()),
                None => (true, now.to_owned()),
            };
        }
        match self.follow(now) {
            Ok(rest) => (false, rest),
            Err(Gap) if called => (true, format!("…{now}")),
            Err(Gap) => (false, format!("\n\n…\n\n{now}")),
        }
    }

    fn follow(&mut self, now: &str) -> Result<String, Gap> {
        let before = std::mem::replace(&mut self.0, now.to_owned());
        if before.is_empty() {
            return Ok(now.to_owned());
        }
        // The longest end of the old words that starts the new ones.
        let starts = std::iter::once(0).chain(before.char_indices().map(|(at, _)| at));
        for at in starts {
            if let Some(rest) = before.get(at..).and_then(|end| now.strip_prefix(end))
                && at < before.len()
            {
                return Ok(rest.to_owned());
            }
        }
        if now.is_empty() {
            self.0 = before;
            return Ok(String::new());
        }
        Err(Gap)
    }
}

#[cfg(test)]
mod tests {
    use super::Words;

    #[test]
    fn only_new_words_are_told() {
        let mut words = Words::default();
        let same = |new: &str| (false, new.to_owned());
        assert_eq!(words.next("Hello", false, false), same("Hello"));
        assert_eq!(words.next("Hello wörld", false, false), same(" wörld"));
        assert_eq!(
            words.next("wörld, how are you", true, false),
            same(", how are you")
        );
        assert_eq!(words.next("wörld, how are you", true, false), same(""));
        assert_eq!(words.next("", false, false), same(""));
        assert_eq!(words.next("wörld, how are you?", true, false), same("?"));
        assert_eq!(
            words.next("Much later", true, false),
            same("\n\n…\n\nMuch later")
        );
        let far = (true, "…and far on".to_owned());
        assert_eq!(words.next("and far on", true, true), far);
        let another = (true, "Later, another one".to_owned());
        assert_eq!(words.next("Later, another one", false, false), another);
    }
}
