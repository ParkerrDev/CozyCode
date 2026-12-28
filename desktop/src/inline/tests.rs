use super::{Kind, dress, styled, tokens};
use rune::TextEdit;

fn found(text: &str) -> Vec<(Kind, String, bool)> {
    tokens(text)
        .into_iter()
        .map(|t| {
            let word = text.get(t.range).unwrap_or_default().to_owned();
            (t.kind, word, t.done)
        })
        .collect()
}

#[test]
fn only_words_that_do_something_are_marked() {
    // Skills are chips of their own.
    assert_eq!(found("Use $omarchy and $keep, then stop"), []);
    assert_eq!(
        found("$organize-threads\nby topic"),
        [(Kind::Organize, "$organize-threads".to_owned(), true)]
    );
    assert_eq!(found("please $organize-threads now"), []);
    assert_eq!(found("/goal"), [(Kind::Goal, "/goal".to_owned(), false)]);
    assert_eq!(found("  /review the diff"), []);
    assert_eq!(
        found("/github pulls"),
        [(Kind::Command, "/github".to_owned(), true)]
    );
    assert_eq!(
        found("/goal pass"),
        [(Kind::Goal, "/goal".to_owned(), true)]
    );
    assert_eq!(found("see /review now"), []);
}

#[test]
fn chips_follow_the_words_and_leave_other_chips_alone() {
    let mut draft = TextEdit::new("");
    draft.insert("/goal ship ");
    draft.insert_pill("https://github.com/o/r/pull/1", "#1");
    let marks = tokens(&draft.text);
    assert!(dress(&mut draft, &marks));
    assert!(!dress(&mut draft, &marks));
    assert_eq!(draft.pills().count(), 2);
    assert_eq!(
        crate::references::markdown(&draft),
        "/goal ship [#1](https://github.com/o/r/pull/1)"
    );
    assert!(dress(&mut draft, &[]));
    assert_eq!(draft.pills().filter(|(_, id)| styled(id)).count(), 0);
    assert_eq!(draft.pills().count(), 1);
}
