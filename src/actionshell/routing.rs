//! A previous success can turn a partial phrase into a "sure" match.
//! Never let a free-form argument stand in for the missing intent.
use actionshellengine::actions::Store;

pub(super) fn supported(name: &str, candidate: &str, words: &str) -> bool {
    // ActionShell prints bindings after the name. There is no free text to
    // swallow a prompt in a fixed command or a checked sequence.
    if name != "tv-play" && !candidate.contains('=') {
        return true;
    }
    let (actions, _) = actionshellengine::act::load();
    complete(&actions, name, words)
}

fn complete(actions: &Store, name: &str, words: &str) -> bool {
    let Some((_, action)) = actions.find(name) else {
        return false;
    };
    let selected = Store::of(vec![action.clone()]);
    if !selected.lineups(words, None).is_empty()
        || selected.loose(words, None).iter().any(|m| !m.missing)
    {
        return true;
    }
    // "Watch the build" and "play around with the layout" also look like
    // playback. Short forms need evidence for the title itself.
    name == "tv-play"
        && familiar_title(words, |title| {
            actionshellengine::learn::vouched(name, "title", title).is_some()
        })
}

fn familiar_title(words: &str, known: impl FnOnce(&str) -> bool) -> bool {
    let lower = words.to_ascii_lowercase();
    let request = lower.strip_prefix("please ").unwrap_or(&lower).trim_start();
    ["play ", "watch ", "stream ", "put on "]
        .iter()
        .find_map(|verb| request.strip_prefix(verb))
        .map(str::trim)
        .is_some_and(|title| !title.is_empty() && known(title))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_shorthand_needs_a_recognized_title() {
        let known = |title: &str| title == "silicon valley";
        for words in [
            "play Silicon Valley",
            "Please WATCH Silicon Valley",
            "put on silicon valley",
        ] {
            assert!(familiar_title(words, known));
        }
        for words in [
            "play around with the icons",
            "watch the build",
            "put silicon valley",
            "play ",
        ] {
            assert!(!familiar_title(words, known));
        }
    }

    #[test]
    fn previous_success_cannot_supply_the_missing_destination() {
        let (actions, _) =
            Store::parse("send\n  say (put|send) {text} into chat\n  run echo \"$text\"\n");
        assert!(!complete(&actions, "send", "put the icon in settings"));
        assert!(complete(&actions, "send", "put the icon into chat"));
        assert!(!complete(&actions, "unknown", "send this"));
    }
}
