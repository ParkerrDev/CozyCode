use super::{Asked, asked};
use crate::{Studio, check::click, pictures::tests::desk, tests::pump_until};
use anyhow::{Context, Result};
use rune::Runtime;

#[test]
fn a_command_is_only_one_at_the_start_and_on_its_own() {
    let question = |words: &str| match asked(words) {
        Some(Asked::Side(range)) => words.get(range).map(str::to_owned),
        _ => None,
    };
    assert_eq!(
        question("/side what is this?").as_deref(),
        Some("what is this?")
    );
    assert_eq!(
        question("  /btw /btw\nand that").as_deref(),
        Some("and that")
    );
    assert_eq!(question("/side").as_deref(), Some(""));
    assert_eq!(question("/sidebar is broken"), None);
    assert_eq!(question("see /side x"), None);
    assert_eq!(asked(" /clear "), Some(Asked::Clear));
    assert_eq!(asked("/clear the cache"), None);
    assert_eq!(asked("/fork"), Some(Asked::Fork));
}

/// Sends words from the active pane and waits for the answer.
fn say(rt: &mut Runtime<Studio>, words: &str, held: usize) -> Result<()> {
    rt.paste(words);
    rt.frame(0.);
    let n = rt.state.active.number;
    click(rt, &format!("pane-{n}/send"))?;
    pump_until(rt, |s| {
        s.jobs.is_empty()
            && s.active
                .target
                .thread
                .and_then(|id| s.data.histories.get(&id))
                .is_some_and(|h| h.messages.len() == held)
    })
}

fn fresh(dir: &tempfile::TempDir, thread: i64) -> Result<Vec<Option<i64>>> {
    let db = rusqlite::Connection::open(dir.path().join("state.db"))?;
    let mut rows = db.prepare(
        "SELECT message FROM thread_events WHERE thread=?1 AND kind LIKE 'fresh%' ORDER BY id",
    )?;
    let rows = rows.query_map([thread], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[test]
fn a_side_question_opens_beside_and_leaves_the_thread_alone() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, mut rt) = desk(&dir, 1)?;
    let main = rt.state.active.target.thread.context("thread")?;
    rt.paste("/side too early");
    rt.frame(0.);
    click(&mut rt, "pane-1/send")?;
    assert_eq!(
        rt.state.note.as_deref(),
        Some("Side chats start after the first message.")
    );
    rt.update(|s, _| s.active.draft.clear());
    say(&mut rt, "Build it", 2)?;
    rt.paste("/side what is this?");
    rt.frame(0.);
    click(&mut rt, "pane-1/send")?;
    pump_until(&mut rt, |s| {
        s.jobs.is_empty() && s.active.target.thread.is_some_and(|id| id != main)
    })?;
    let side = rt.state.active.target.thread.context("side chat")?;
    pump_until(&mut rt, |s| {
        s.data
            .histories
            .get(&side)
            .is_some_and(|h| h.messages.len() == 2)
    })?;
    assert_eq!(store.messages(main)?.len(), 2, "the thread was written in");
    let asked = store.messages(side)?;
    assert_eq!(asked.first().context("question")?.body, "what is this?");
    assert_eq!(rt.state.thread(side).and_then(|t| t.parent), Some(main));
    assert_eq!(rt.state.pane(1).context("main pane")?.draft.text, "");
    assert_eq!(
        rt.state.no_side_chat(),
        Some("Side chats cannot start side chats.")
    );
    Ok(())
}

#[test]
fn clear_starts_a_fresh_session_with_the_next_message() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, mut rt) = desk(&dir, 1)?;
    let id = rt.state.active.target.thread.context("thread")?;
    say(&mut rt, "Remember seven", 2)?;
    rt.paste("/clear");
    rt.frame(0.);
    click(&mut rt, "pane-1/send")?;
    rt.frame(0.);
    assert!(rt.state.active.fresh && rt.state.active.draft.text.is_empty());
    assert_eq!(store.messages(id)?.len(), 2, "the command was sent");
    click(&mut rt, "pane-1/keep-session")?;
    assert!(!rt.state.active.fresh);
    assert_eq!(fresh(&dir, id)?, []);
    rt.paste("/clear");
    rt.frame(0.);
    click(&mut rt, "pane-1/send")?;
    say(&mut rt, "Which number?", 4)?;
    assert!(!rt.state.active.fresh, "the session starts over again");
    let answer = store.messages(id)?.pop().context("answer")?.body;
    assert!(answer.contains("Which number?"), "{answer}");
    assert!(!answer.contains("seven"), "the agent was told: {answer}");
    let question = store.messages(id)?.get(2).context("question")?.id;
    pump_until(&mut rt, |s| {
        s.data
            .histories
            .get(&id)
            .is_some_and(|h| !h.story.is_empty())
    })?;
    assert!(rt.find(&format!("fresh-{question}")).is_some(), "no line");
    Ok(())
}

#[test]
fn fork_copies_the_thread_and_wants_a_bare_prompt() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, mut rt) = desk(&dir, 1)?;
    say(&mut rt, "Hello", 2)?;
    rt.paste("/fork");
    rt.frame(0.);
    click(&mut rt, "pane-1/send")?;
    pump_until(&mut rt, |s| s.data.sidebar.threads.len() == 2)?;
    pump_until(&mut rt, |s| s.active.target.thread == Some(2))?;
    assert_eq!(store.messages(2)?.len(), 2);
    Ok(())
}
