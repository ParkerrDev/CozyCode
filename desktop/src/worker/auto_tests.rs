use super::{Done, Submission};
use anyhow::{Context, Result};
use omarchycode::Store;

#[test]
fn auto_switches_a_started_thread_with_the_picker_closed() -> Result<()> {
    let dir = tempfile::tempdir()?;
    drop(crate::tests::fixture(&dir, 1, 1)?);
    std::fs::write(
        dir.path().join("providers.json"),
        r#"[{"name":"Echo","command":"cat"},{"name":"Work","command":"codex","args":["exec","-"]}]"#,
    )?;
    let store = Store::at(dir.path())?;
    let mut rt = crate::check::open(&dir, (1120., 760.))?;
    let state = &mut rt.state;
    let id = state.active.target.thread.context("started thread")?;
    assert_eq!(state.active.provider, "Echo");
    assert!(state.panel.is_none());
    state.selector.available.insert(
        "Work".into(),
        vec![crate::picker::Choice {
            provider: "Work".into(),
            id: "gpt-6.3-astra".into(),
            levels: vec!["low".into(), "high".into()],
            default: "low".into(),
            ..crate::picker::Choice::default()
        }],
    );
    state.prefs.auto = true;
    let prompt = "Investigate the crash and redesign every component of the architecture";
    state.active.draft.insert(prompt);
    state.auto.set_stops(state.suggested_presets());
    let input = Submission::new(&state.active, prompt.into());
    let change = state
        .auto_change(&input)
        .context("auto selected another provider")?;
    let done = change.apply(&store)?;
    assert!(
        matches!(done, Done::Switched(thread, ref account, _) if thread == id && account == "Work")
    );
    let thread = store.thread_by_id(id)?;
    assert_eq!(thread.provider, "Work");
    assert_eq!(thread.effort.as_deref(), Some("high"));
    assert_eq!(store.messages(id)?.len(), 2);
    assert_eq!(store.snapshot()?.threads.len(), 1);
    Ok(())
}
