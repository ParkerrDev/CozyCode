use crate::{
    check::{click, wait_until},
    goals::tests::{desk, say},
};
use anyhow::{Context, Result};

const PROMPT: &str = "Fix the login page. um so like make the the button bigger I guess. Thanks.";

#[test]
fn a_selected_part_is_refined_where_it_stands() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut rt, _) = desk(&dir)?;
    say(dir.path(), "Make the button bigger.")?;
    click(&mut rt, "pane-1/prompt")?;
    rt.paste(PROMPT);
    rt.frame(0.);
    assert!(rt.find("pane-1/refine").is_none());
    assert!(rt.find("pane-1/expand").is_some());
    assert!(rt.find("refine-part").is_none(), "nothing is selected");
    let start = PROMPT.find("um so").context("start")?;
    let end = PROMPT.find(" Thanks").context("end")?;
    rt.update(|s, tx| {
        s.active.draft.set_selection(start, end);
        tx.settle();
    });
    rt.frame(0.);
    assert!(rt.find("pane-1/refine").is_none());
    click(&mut rt, "refine-part-go")?;
    assert!(rt.state.panel.is_none(), "no dialog opens for a part");
    wait_until(&mut rt, |s| !s.refine.inline.busy())?;
    let done = "Fix the login page. Make the button bigger. Thanks.";
    assert_eq!(rt.state.active.draft.text, done);
    assert_eq!(rt.state.active.draft.selected(), "Make the button bigger.");
    rt.frame(0.);
    click(&mut rt, "refine-part-undo")?;
    assert_eq!(rt.state.active.draft.text, PROMPT);
    Ok(())
}

#[test]
fn a_part_that_was_changed_meanwhile_is_left_alone() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut rt, _) = desk(&dir)?;
    say(dir.path(), "Something else.")?;
    click(&mut rt, "pane-1/prompt")?;
    rt.paste("one two three");
    rt.frame(0.);
    rt.update(|s, tx| {
        s.active.draft.set_selection(0, 13);
        s.refine_input(super::Input::Open, tx);
        s.active.draft = rune::TextEdit::new("four five");
        tx.settle();
    });
    wait_until(&mut rt, |s| !s.refine.inline.busy())?;
    assert_eq!(rt.state.active.draft.text, "four five");
    assert!(rt.state.note.is_some());
    Ok(())
}

#[test]
fn the_selection_button_never_opens_the_whole_prompt() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut rt, _) = desk(&dir)?;
    click(&mut rt, "pane-1/prompt")?;
    rt.paste("one   two");
    rt.frame(0.);
    for (start, end, visible) in [(0, 3, true), (3, 6, false), (6, 6, false)] {
        rt.update(|s, tx| {
            s.active.draft.set_selection(start, end);
            tx.settle();
        });
        rt.frame(0.);
        // The overlay reads selection rectangles from the previous layout.
        rt.settle_all();
        rt.frame(0.);
        assert_eq!(
            rt.find("refine-part-go").is_some(),
            visible,
            "selection {start}..{end}"
        );
    }
    rt.update(|s, tx| s.refine_input(super::Input::Selection, tx));
    assert!(rt.state.panel.is_none() && !rt.state.refine.inline.busy());
    assert_eq!(rt.state.active.draft.text, "one   two");
    Ok(())
}
