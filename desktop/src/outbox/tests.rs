use super::Input;
use crate::{
    Action, PaneAction, Studio,
    check::{click, open},
    inplace,
    tests::{pump_until, workspace},
};
use anyhow::{Context, Result};
use omarchycode::Store;
use rune::{Key, KeyEvent, Mods, Runtime};
use tempfile::TempDir;

const SLOW: &str = r#"[{"name":"Echo","command":"sh","args":["-c","cat >/dev/null; sleep 20"]}]"#;

/// Two panes, with a first message on its way in the first.
fn working(dir: &TempDir, provider: Option<&str>) -> Result<Runtime<Studio>> {
    working_on(dir, provider, "original", Vec::new())
}

fn working_on(
    dir: &TempDir,
    provider: Option<&str>,
    prompt: &str,
    files: Vec<omarchycode::DraftFile>,
) -> Result<Runtime<Studio>> {
    let mut rt = workspace(dir, 2)?;
    if let Some(profile) = provider {
        std::fs::write(dir.path().join("providers.json"), profile)?;
        drop(rt);
        rt = open(dir, (1420., 900.))?;
    }
    rt.update(|s, _| s.setup(std::sync::Arc::new(|| {})));
    click(&mut rt, "pane-1/prompt")?;
    rt.paste(prompt);
    rt.state.active.files = files;
    rt.frame(0.);
    click(&mut rt, "pane-1/send")?;
    pump_until(&mut rt, |s| s.jobs.contains_key(&1))?;
    if provider.is_some() {
        started(&mut rt)?;
    }
    rt.update(|_, tx| tx.settle());
    rt.frame(0.);
    assert!(rt.state.can_queue(&rt.state.active));
    Ok(rt)
}

fn started(rt: &mut Runtime<Studio>) -> Result<()> {
    pump_until(rt, |s| {
        s.jobs.get(&1).is_some_and(|j| j.live.turn.is_some())
    })
}

fn enqueue(rt: &mut Runtime<Studio>, content: &str) -> Result<()> {
    click(rt, "pane-1/prompt")?;
    rt.paste(content);
    rt.frame(0.);
    assert_eq!(rt.state.active.draft.text, content);
    click(rt, "pane-1/queue")?;
    assert_eq!(rt.state.active.draft.text, "");
    Ok(())
}

fn press(rt: &mut Runtime<Studio>, at: usize, name: &str) -> Result<()> {
    let home = rt.state.home(1).context("thread")?;
    let tag = home.queue.items.get(at).context("queued")?.tag;
    click(rt, &format!("queued-{tag}-{name}"))
}

fn waiting(rt: &Runtime<Studio>) -> Vec<String> {
    let home = rt.state.home(1);
    home.map_or_else(Vec::new, |p| {
        p.queue.items.iter().map(|i| i.prompt.clone()).collect()
    })
}

fn sent(dir: &TempDir) -> Result<Vec<String>> {
    Ok(Store::at(dir.path())?
        .messages(1)?
        .into_iter()
        .filter(|m| m.role == "user")
        .map(|m| m.body)
        .collect())
}

fn done(rt: &mut Runtime<Studio>, dir: &TempDir, prompts: &[&str]) -> Result<()> {
    pump_until(rt, |s| {
        s.jobs.is_empty() && !s.home(1).is_some_and(|p| p.queue.running)
    })?;
    assert_eq!(sent(dir)?, prompts, "{:?}", rt.state.note);
    Ok(())
}

#[test]
fn a_message_leaves_at_once_and_waiting_ones_follow_in_order() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let begun = std::time::Instant::now();
    let mut rt = working(&dir, None)?;
    enqueue(&mut rt, "third")?;
    enqueue(&mut rt, "second")?;
    enqueue(&mut rt, "never")?;
    press(&mut rt, 1, "up")?;
    press(&mut rt, 2, "remove")?;
    assert_eq!(waiting(&rt), ["second", "third"]);
    click(&mut rt, "pane-1/prompt")?;
    rt.paste("unfinished");
    click(&mut rt, "pane-2/prompt")?;
    rt.paste("other draft");
    done(&mut rt, &dir, &["original", "second", "third"])?;
    assert!(begun.elapsed() < std::time::Duration::from_secs(9));
    assert!(Store::at(dir.path())?.messages(2)?.is_empty());
    let text = |n| rt.state.pane(n).map(|p| p.draft.text.as_str());
    assert_eq!(text(1), Some("unfinished"));
    assert_eq!(text(2), Some("other draft"));
    Ok(())
}

#[test]
fn send_now_stops_the_agent_and_goes_first() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = working(&dir, Some(SLOW))?;
    enqueue(&mut rt, "later")?;
    enqueue(&mut rt, "now")?;
    press(&mut rt, 1, "now")?;
    assert!(rt.state.jobs.get(&1).context("running")?.stopping());
    pump_until(&mut rt, |s| {
        s.jobs.get(&1).is_some_and(|j| j.input.prompt == "now")
    })?;
    assert_eq!(waiting(&rt), ["later"]);
    started(&mut rt)?;
    assert_eq!(sent(&dir)?, ["original", "now"]);
    // A plain stop leaves the rest for the person.
    click(&mut rt, "pane-1/stop")?;
    pump_until(&mut rt, |s| s.jobs.is_empty())?;
    rt.frame(0.);
    assert_eq!(waiting(&rt), ["later"]);
    assert!(!rt.state.active.queue.running);
    press(&mut rt, 0, "now")?;
    started(&mut rt)?;
    assert_eq!(sent(&dir)?, ["original", "now", "later"]);
    Ok(())
}

fn enter(mods: Mods) -> KeyEvent {
    KeyEvent {
        key: Key::Enter,
        mods,
    }
}

#[test]
fn ctrl_enter_sends_normally_in_an_idle_pane() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = workspace(&dir, 2)?;
    rt.update(|s, _| s.setup(std::sync::Arc::new(|| {})));
    click(&mut rt, "pane-2/prompt")?;
    rt.paste("keep");
    click(&mut rt, "pane-1/prompt")?;
    rt.paste("send");
    rt.frame(0.);
    rt.key(enter(Mods::CMD));
    pump_until(&mut rt, |s| s.active.draft.text.is_empty())?;
    done(&mut rt, &dir, &["send"])?;
    assert_eq!(rt.state.pane(2).context("other")?.draft.text, "keep");
    Ok(())
}

#[test]
fn enter_queues_and_ctrl_enter_prioritizes_the_draft() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = working(&dir, Some(SLOW))?;
    click(&mut rt, "pane-1/prompt")?;
    rt.paste("later");
    rt.key(enter(Mods::NONE));
    rt.frame(0.);
    assert_eq!(waiting(&rt), ["later"]);
    assert!(!rt.state.jobs.get(&1).context("original")?.stopping());
    rt.paste("urgent");
    rt.frame(0.);
    rt.key(enter(Mods::CMD));
    pump_until(&mut rt, |s| {
        s.jobs.get(&1).is_some_and(|j| j.input.prompt == "urgent")
    })?;
    assert_eq!(waiting(&rt), ["later"]);
    Ok(())
}

#[test]
fn ctrl_enter_with_an_empty_editor_promotes_only_the_first() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = working(&dir, Some(SLOW))?;
    enqueue(&mut rt, "first")?;
    enqueue(&mut rt, "second")?;
    click(&mut rt, "pane-1/prompt")?;
    rt.repeat_key(enter(Mods::CMD));
    rt.key(enter(Mods::NONE));
    rt.frame(0.);
    assert!(!rt.state.jobs.get(&1).context("original")?.stopping());
    rt.key(enter(Mods::CMD));
    pump_until(&mut rt, |s| {
        s.jobs.get(&1).is_some_and(|j| j.input.prompt == "first")
    })?;
    assert_eq!(waiting(&rt), ["second"]);
    Ok(())
}

#[test]
fn command_send_keeps_its_normal_shortcut_and_newlines() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = working(&dir, Some(SLOW))?;
    rt.state.display.chat.command_send = true;
    click(&mut rt, "pane-1/prompt")?;
    rt.paste("line");
    rt.key(enter(Mods::NONE));
    rt.frame(0.);
    assert_eq!(rt.state.active.draft.text, "line\n");
    rt.key(enter(Mods::CMD));
    rt.frame(0.);
    assert_eq!(waiting(&rt), ["line\n"]);
    rt.paste("urgent");
    rt.key(enter(Mods::CMD | Mods::SHIFT));
    pump_until(&mut rt, |s| {
        s.jobs.get(&1).is_some_and(|j| j.input.prompt == "urgent")
    })?;
    assert_eq!(waiting(&rt), ["line\n"]);
    Ok(())
}

#[test]
fn send_now_default_can_queue_with_a_modified_click() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = working(&dir, Some(SLOW))?;
    rt.state.options.now.send_now_first = true;
    click(&mut rt, "pane-1/prompt")?;
    rt.paste("later");
    rt.frame(0.);
    let (x, y) = rt.find("pane-1/now").context("Send now")?;
    rt.physical_input(rune::PhysicalInput::Modifiers(Mods::CMD));
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.physical_input(rune::PhysicalInput::Modifiers(Mods::NONE));
    rt.frame(0.);
    assert_eq!(waiting(&rt), ["later"]);
    click(&mut rt, "pane-1/prompt")?;
    rt.paste("first");
    rt.key(enter(Mods::NONE));
    pump_until(&mut rt, |s| {
        s.jobs.get(&1).is_some_and(|j| j.input.prompt == "first")
    })?;
    assert_eq!(waiting(&rt), ["later"]);
    Ok(())
}

#[test]
fn a_full_queue_does_not_interrupt_or_promote_the_wrong_message() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = working(&dir, Some(SLOW))?;
    click(&mut rt, "pane-1/prompt")?;
    for _ in 0..super::LIMIT {
        rt.paste("later");
        rt.key(enter(Mods::NONE));
        rt.frame(0.);
    }
    rt.paste("urgent");
    rt.key(enter(Mods::CMD));
    rt.frame(0.);
    assert_eq!(rt.state.active.draft.text, "urgent");
    assert_eq!(waiting(&rt).len(), super::LIMIT);
    assert!(!rt.state.jobs.get(&1).context("original")?.stopping());
    Ok(())
}

#[test]
fn ctrl_shift_enter_sends_what_is_written_over_the_running_turn() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = working(&dir, Some(SLOW))?;
    enqueue(&mut rt, "waits")?;
    click(&mut rt, "pane-1/prompt")?;
    rt.paste("urgent");
    rt.frame(0.);
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods {
            shift: true,
            ..Mods::CMD
        },
    });
    rt.frame(0.);
    pump_until(&mut rt, |s| {
        s.jobs.get(&1).is_some_and(|j| j.input.prompt == "urgent")
    })?;
    assert_eq!(waiting(&rt), ["waits"]);
    Ok(())
}

#[test]
fn escape_takes_the_last_waiting_message_back_and_the_agent_goes_on() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = working(&dir, None)?;
    let path = dir.path().join("notes.txt");
    std::fs::write(&path, "private")?;
    let file = Store::at(dir.path())?.stage_file(&path)?;
    rt.state.active.files.push(file.clone());
    enqueue(&mut rt, "wrong thread")?;
    click(&mut rt, "pane-1/prompt")?;
    rt.key(Key::Escape.into());
    rt.frame(0.);
    assert!(!rt.state.jobs.get(&1).context("predecessor")?.stopping());
    assert_eq!(rt.state.active.draft.text, "wrong thread");
    assert_eq!(rt.state.active.files, [file]);
    done(&mut rt, &dir, &["original"])
}

#[test]
fn a_restart_keeps_the_line_and_never_sends_by_itself() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = working(&dir, Some(SLOW))?;
    enqueue(&mut rt, "waiting")?;
    drop(rt);
    let mut rt = open(&dir, (1420., 900.))?;
    rt.update(|s, _| s.setup(std::sync::Arc::new(|| {})));
    assert_eq!(waiting(&rt), ["waiting"]);
    assert!(!rt.state.active.queue.running && rt.state.jobs.is_empty());
    let begun = std::time::Instant::now();
    pump_until(&mut rt, |_| begun.elapsed().as_millis() > 300)?;
    assert!(rt.state.jobs.is_empty());
    assert_eq!(sent(&dir)?, ["original"]);
    Ok(())
}

#[test]
fn the_line_goes_on_after_its_thread_is_left() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = working(&dir, None)?;
    enqueue(&mut rt, "while away")?;
    rt.update(|s, tx| s.act(crate::Action::New, tx));
    crate::check::click(&mut rt, "project-pick-1")?;
    rt.frame(0.);
    assert_ne!(rt.state.active.target.thread, Some(1));
    done(&mut rt, &dir, &["original", "while away"])
}

#[test]
fn a_waiting_message_is_changed_where_it_stands() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = working(&dir, None)?;
    enqueue(&mut rt, "next")?;
    enqueue(&mut rt, "last")?;
    click(&mut rt, "pane-1/prompt")?;
    rt.paste("unsent");
    rt.frame(0.);
    press(&mut rt, 0, "edit")?;
    assert_eq!(rt.state.panel, None);
    assert_eq!(rt.presented_focus_key(), Some(inplace::FIELD));
    rt.paste(" amended");
    rt.frame(0.);
    // The line stops in front of what is being changed.
    pump_until(&mut rt, |s| s.jobs.is_empty())?;
    rt.frame(0.);
    assert!(rt.state.jobs.is_empty());
    assert_eq!(sent(&dir)?, ["original"]);
    rt.key(Key::Enter.into());
    rt.frame(0.);
    assert!(rt.state.inplace.is_none(), "{:?}", rt.state.note);
    assert_eq!(rt.state.active.draft.text, "unsent");
    done(&mut rt, &dir, &["original", "next amended", "last"])
}

#[test]
fn a_bad_or_unsaved_change_leaves_the_message_as_it_was() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = working(&dir, Some(SLOW))?;
    enqueue(&mut rt, "follow-up")?;
    press(&mut rt, 0, "edit")?;
    let write = |rt: &mut Runtime<Studio>, words: &str| {
        if let Some(edit) = &mut rt.state.inplace {
            edit.text = rune::TextEdit::new(words);
        }
        click(rt, "in-place-save")
    };
    for bad in ["  ", "/github issues", "$organize-threads", "bad\0text"] {
        write(&mut rt, bad)?;
        assert!(rt.state.inplace.is_some() && rt.state.note.is_some());
    }
    let session = rt.state.session.take();
    write(&mut rt, "keep this")?;
    assert!(rt.state.inplace.is_some());
    assert_eq!(waiting(&rt), ["follow-up"]);
    rt.state.session = session;
    click(&mut rt, "in-place-cancel")?;
    assert!(rt.state.inplace.is_none());
    assert_eq!(waiting(&rt), ["follow-up"]);
    Ok(())
}

#[test]
fn a_late_press_only_reaches_the_message_it_was_meant_for() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = working(&dir, Some(SLOW))?;
    enqueue(&mut rt, "alpha")?;
    enqueue(&mut rt, "beta")?;
    let first = rt.state.active.queue.items.front().context("alpha")?.tag;
    rt.update(|s, tx| {
        s.queue_input(1, first, Input::Later, tx);
        s.queue_input(1, first, Input::Remove, tx);
        // Gone already, so nothing else is touched.
        s.queue_input(1, first, Input::Remove, tx);
    });
    assert_eq!(waiting(&rt), ["beta"]);
    Ok(())
}

#[test]
fn a_send_that_cannot_be_saved_stays_a_draft() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = workspace(&dir, 1)?;
    rt.update(|s, _| s.setup(std::sync::Arc::new(|| {})));
    rt.paste("original");
    rt.frame(0.);
    let session = rt.state.session.take();
    click(&mut rt, "pane-1/send")?;
    pump_until(&mut rt, |s| s.note.is_some())?;
    assert!(rt.state.jobs.is_empty());
    assert_eq!(rt.state.active.draft.text, "original");
    assert_eq!(sent(&dir)?, Vec::<String>::new());
    rt.state.session = session;
    Ok(())
}

#[test]
fn only_a_new_send_can_confirm_a_changed_connection() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = working(&dir, Some(SLOW))?;
    enqueue(&mut rt, "follow-up")?;
    std::fs::write(
        dir.path().join("providers.json"),
        r#"[{"name":"Echo","command":"wc","args":["-c"]}]"#,
    )?;
    press(&mut rt, 0, "now")?;
    assert!(!rt.state.jobs.get(&1).context("original")?.stopping());
    assert!(rt.state.note.as_deref().is_some_and(|n| n.contains("Echo")));
    assert_eq!(waiting(&rt), ["follow-up"]);
    assert!(!rt.state.active.queue.running);
    assert_eq!(sent(&dir)?, ["original"]);
    click(&mut rt, "in-place-cancel")?;
    click(&mut rt, "pane-1/stop")?;
    pump_until(&mut rt, |s| !s.thread_running(1))?;
    press(&mut rt, 0, "now")?;
    let save = rt.find("in-place-save").context("save")?;
    let send = rt.find("in-place-again").context("send")?;
    assert!(send.0 > save.0);
    rt.paste(" reviewed");
    rt.frame(0.);
    click(&mut rt, "in-place-again")?;
    done(&mut rt, &dir, &["original", "follow-up reviewed"])?;
    assert_eq!(waiting(&rt), Vec::<String>::new());
    Ok(())
}

const TWO: &str = r#"[{"name":"Echo","command":"sh","args":["-c","cat >/dev/null; sleep 20"]},
                     {"name":"Count","command":"wc","args":["-w"]}]"#;

fn choose_count(rt: &mut Runtime<Studio>) -> Result<()> {
    pump_until(rt, |s| {
        s.data
            .histories
            .get(&1)
            .is_some_and(|h| !h.messages.is_empty())
    })?;
    crate::check::open_models(rt, 1)?;
    click(rt, "tab-Count")?;
    pump_until(rt, |s| !s.pending.write && s.active.provider == "Count")?;
    rt.update(|_, tx| tx.settle());
    rt.frame(0.);
    Ok(())
}

#[test]
fn switch_now_continues_once_before_the_outbox_and_keeps_the_draft() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::at(dir.path())?;
    let original = store.stage_bytes("original.txt", b"original file")?;
    let mut rt = working_on(&dir, Some(TWO), "original", vec![original])?;
    let turn = store.inspect(1)?.turn.context("original turn")?;
    rt.state
        .active
        .files
        .push(store.stage_bytes("next.txt", b"queued file")?);
    enqueue(&mut rt, "afterwards")?;
    click(&mut rt, "pane-1/prompt")?;
    let draft = store.stage_bytes("unsent.txt", b"draft only")?;
    rt.state.active.files.push(draft.clone());
    rt.paste("unfinished");
    rt.frame(0.);
    choose_count(&mut rt)?;
    let saved = store.inspect(1)?;
    assert_eq!(saved.turn.as_ref(), Some(&turn));
    assert!(!saved.stopping);
    assert_eq!(sent(&dir)?, ["original"]);
    click(&mut rt, "switch-now-1")?;
    pump_until(&mut rt, |s| s.jobs.is_empty() && s.active.queue.is_empty())?;
    let prompts = sent(&dir)?;
    assert_eq!(prompts.len(), 3);
    assert!(
        prompts
            .get(1)
            .context("continuation")?
            .starts_with("Continue the interrupted")
    );
    assert_eq!(prompts.last().context("queued")?, "afterwards");
    assert_eq!(rt.state.active.draft.text, "unfinished");
    assert_eq!(rt.state.active.files, [draft]);
    assert_eq!(store.thread_by_id(1)?.provider, "Count");
    let picks = store.prompt_models(1, None)?;
    let accounts: Vec<_> = picks.values().map(|p| p.provider.as_str()).collect();
    assert_eq!(accounts, ["Echo", "Count", "Count"]);
    let contents = [
        b"original file".as_slice(),
        b"original file",
        b"queued file",
    ];
    for (&message, expected) in picks.keys().zip(contents) {
        let attachments = store.attachments(message)?;
        assert_eq!(attachments.len(), 1);
        let file = attachments.first().context("attached file")?;
        assert_eq!(store.attachment_content(file.id)?, expected);
    }
    assert_eq!(store.branches(1, 0)?.len(), 1);
    assert_eq!(store.snapshot()?.threads.len(), 2);
    assert!(rt.state.selector.queued.is_empty());
    Ok(())
}

#[test]
fn stop_holds_a_restricted_goal_until_the_person_clicks_resume() -> Result<()> {
    use omarchycode::goal::{GO_ON, Rules, State};

    let dir = tempfile::tempdir()?;
    let prompt = "/goal Finish the report";
    let slow = SLOW.replace("sleep 20", "exec sleep 20");
    let mut rt = working_on(&dir, Some(&slow), prompt, Vec::new())?;
    click(&mut rt, "pane-1/stop")?;
    done(&mut rt, &dir, &[prompt])?;
    pump_until(&mut rt, |s| {
        s.data
            .goals
            .get(&1)
            .is_some_and(|g| g.state == State::Paused)
    })?;
    let store = Store::at(dir.path())?;
    let paused = store.goal(1)?.context("paused goal")?;
    assert_eq!(paused.rules, Rules::default());
    assert!(!paused.can_edit);
    assert_eq!(paused.turns, 1);
    assert!(!store.claim_goal(1)?);
    std::fs::write(
        dir.path().join("providers.json"),
        r#"[{"name":"Echo","command":"sh","args":["-c","cat >/dev/null; echo GOAL REACHED"]}]"#,
    )?;
    click(&mut rt, "goal-resume-1")?;
    pump_until(&mut rt, |s| {
        s.jobs.is_empty()
            && s.data
                .goals
                .get(&1)
                .is_some_and(|g| g.state == State::Reached)
    })?;
    assert_eq!(sent(&dir)?, [prompt, GO_ON]);
    let after = store.goal(1)?.context("completed goal")?;
    assert_eq!((after.begun, after.turns), (paused.begun, 2));
    Ok(())
}

#[test]
fn switch_now_resumes_an_active_goal_that_a_normal_stop_would_pause() -> Result<()> {
    use omarchycode::goal::{GO_ON, Rules, State};

    let dir = tempfile::tempdir()?;
    let store = Store::at(dir.path())?;
    store.set_goal_rules(
        None,
        Rules {
            can_pause: true,
            ..Rules::default()
        },
    )?;
    let prompt = "/goal Finish the report";
    let mut rt = working_on(&dir, Some(TWO), prompt, Vec::new())?;
    let before = store.goal(1)?.context("running goal")?;
    assert_eq!(before.state, State::Active);
    assert!(before.rules.can_pause);
    choose_count(&mut rt)?;
    click(&mut rt, "switch-now-1")?;
    done(&mut rt, &dir, &[prompt, GO_ON])?;
    let after = store.goal(1)?.context("continued goal")?;
    assert_eq!(after.begun, before.begun);
    assert_eq!(after.wanted, before.wanted);
    assert_eq!(after.state, State::Active);
    assert_eq!(after.turns, 2);
    assert!(after.ended.is_none() && after.note.is_empty());
    let picks = store.prompt_models(1, None)?;
    let accounts: Vec<_> = picks.values().map(|p| p.provider.as_str()).collect();
    assert_eq!(accounts, ["Echo", "Count"]);
    Ok(())
}

#[test]
fn a_queued_provider_waits_for_the_original_reply_and_follows_it() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let release = dir.path().join("release");
    let profiles = TWO.replace(
        "sleep 20",
        &format!(
            "for i in $(seq 1 200); do test -f '{}' && break; sleep 0.05; done; echo finished",
            release.display()
        ),
    );
    let mut rt = working(&dir, Some(&profiles))?;
    enqueue(&mut rt, "then this")?;
    choose_count(&mut rt)?;
    assert!(rt.state.selector.queued.contains_key(&1));
    std::fs::write(release, "")?;
    done(&mut rt, &dir, &["original", "then this"])?;
    let store = Store::at(dir.path())?;
    assert_eq!(
        store
            .messages(1)?
            .get(1)
            .context("first reply")?
            .body
            .trim(),
        "finished"
    );
    let picks = store.prompt_models(1, None)?;
    let accounts: Vec<_> = picks.values().map(|p| p.provider.as_str()).collect();
    assert_eq!(accounts, ["Echo", "Count"]);
    assert!(rt.state.selector.queued.is_empty());
    Ok(())
}

#[test]
fn choosing_the_running_provider_again_cancels_the_switch_and_restores_the_queue() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = working(&dir, Some(TWO))?;
    let store = Store::at(dir.path())?;
    let turn = store.inspect(1)?.turn.context("original turn")?;
    enqueue(&mut rt, "waiting")?;
    choose_count(&mut rt)?;
    assert!(rt.find("switch-now-1").is_some());
    click(&mut rt, "tab-Echo")?;
    pump_until(&mut rt, |s| !s.pending.write && s.active.provider == "Echo")?;
    rt.settle_all();
    rt.frame(0.);
    assert!(rt.state.selector.queued.is_empty());
    assert!(rt.find("switch-now-1").is_none());
    rt.update(|s, tx| s.act(Action::SwitchNow(1, turn.clone()), tx));
    let saved = store.inspect(1)?;
    assert_eq!(saved.turn, Some(turn));
    assert!(!saved.stopping);
    let queue = &rt.state.active.queue;
    let input = queue.items.front().context("waiting")?;
    assert!(queue.running);
    assert_eq!(input.delivery, Some(store.delivery_target(1, "Echo")?));
    assert_eq!(sent(&dir)?, ["original"]);
    Ok(())
}

#[test]
fn stop_wins_on_either_side_of_switch_now_and_leaves_the_queue_paused() -> Result<()> {
    for stop_first in [true, false] {
        let dir = tempfile::tempdir()?;
        let mut rt = working(&dir, Some(TWO))?;
        enqueue(&mut rt, "waiting")?;
        choose_count(&mut rt)?;
        let job = rt.state.jobs.get(&1).context("original job")?;
        let worker = job.handle.thread().id();
        let turn = job.live.turn.clone().context("original turn")?;
        // Deliver both actions before polling for the interrupted worker's exit.
        rt.update(|s, tx| {
            s.dismiss(tx);
            let stop = Action::InPane(1, PaneAction::Stop(worker));
            let switch = Action::SwitchNow(1, turn);
            if stop_first {
                s.act(stop, tx);
                s.act(switch, tx);
            } else {
                s.act(switch, tx);
                assert!(s.pick_busy());
                s.act(stop, tx);
            }
        });
        done(&mut rt, &dir, &["original"])?;
        assert_eq!(waiting(&rt), ["waiting"]);
        assert!(rt.state.selector.queued.is_empty());
        assert!(!rt.state.pick_busy());
        assert_eq!(Store::at(dir.path())?.thread_by_id(1)?.provider, "Count");
        press(&mut rt, 0, "now")?;
        done(&mut rt, &dir, &["original", "waiting"])?;
    }
    Ok(())
}

#[test]
fn send_now_during_a_switch_replaces_the_continuation_and_keeps_the_line() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = working(&dir, Some(TWO))?;
    enqueue(&mut rt, "later")?;
    enqueue(&mut rt, "urgent")?;
    choose_count(&mut rt)?;
    let turn = Store::at(dir.path())?
        .inspect(1)?
        .turn
        .context("original")?;
    let urgent = rt.state.active.queue.items.back().context("urgent")?.tag;
    rt.update(|s, tx| {
        s.act(Action::SwitchNow(1, turn), tx);
        assert!(s.pick_busy());
        s.act(Action::Queue(1, urgent, Input::Now), tx);
    });
    done(&mut rt, &dir, &["original", "urgent", "later"])?;
    assert!(rt.state.active.queue.is_empty());
    assert!(rt.state.selector.queued.is_empty());
    let picks = Store::at(dir.path())?.prompt_models(1, None)?;
    let accounts: Vec<_> = picks.values().map(|p| p.provider.as_str()).collect();
    assert_eq!(accounts, ["Echo", "Count", "Count"]);
    Ok(())
}

#[test]
fn a_paused_edit_rechecks_the_conversation_and_sends_only_that_message() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = working(&dir, None)?;
    enqueue(&mut rt, "first")?;
    enqueue(&mut rt, "second")?;
    rt.state.active.queue.pause();
    pump_until(&mut rt, |s| !s.thread_running(1))?;
    press(&mut rt, 1, "edit")?;
    rt.paste(" revised");
    rt.frame(0.);
    let store = Store::at(dir.path())?;
    store.edit(1, "corrected")?;
    click(&mut rt, "in-place-again")?;
    assert!(rt.state.inplace.is_some());
    assert_eq!(waiting(&rt), ["first", "second"]);
    assert_eq!(sent(&dir)?, ["corrected"]);
    rt.key(Key::Enter.into());
    rt.frame(0.);
    done(&mut rt, &dir, &["corrected", "second revised"])?;
    assert_eq!(waiting(&rt), ["first"]);
    assert!(!rt.state.active.queue.running);
    assert_eq!(store.snapshot()?.threads.len(), 2);
    Ok(())
}

#[test]
fn a_failed_action_joins_the_line_without_consuming_the_draft() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = working(&dir, None)?;
    enqueue(&mut rt, "already queued")?;
    rt.update(|s, _| {
        s.active.draft = rune::TextEdit::new("still writing");
        s.queue_action_review(1, "review failed action".into());
    });
    done(
        &mut rt,
        &dir,
        &["original", "already queued", "review failed action"],
    )?;
    assert_eq!(rt.state.active.draft.text, "still writing");
    Ok(())
}

#[test]
fn queued_attachment_edit_is_atomic_and_preserves_the_composer() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = working(&dir, Some(SLOW))?;
    enqueue(&mut rt, "next")?;
    press(&mut rt, 0, "edit")?;
    let path = dir.path().join("example.txt");
    std::fs::write(&path, "example")?;
    crate::pictures::tests::paste(
        &mut rt,
        rune::ClipboardContent::default().with_files([path]),
    );
    pump_until(&mut rt, |s| {
        s.inplace
            .as_ref()
            .is_some_and(|edit| edit.files.selected.len() == 1)
    })?;
    let session = rt.state.session.take();
    click(&mut rt, "in-place-save")?;
    let queued = |rt: &Runtime<Studio>| {
        rt.state
            .active
            .queue
            .items
            .front()
            .map(|item| item.files.len())
    };
    assert_eq!(queued(&rt), Some(0));
    assert!(rt.state.editing_unsaved());
    rt.state.session = session;
    click(&mut rt, "in-place-save")?;
    assert!(rt.state.inplace.is_none() && rt.state.active.files.is_empty());
    assert_eq!(queued(&rt), Some(1));
    drop(rt);
    let rt = open(&dir, (1420., 900.))?;
    assert_eq!(queued(&rt), Some(1));
    Ok(())
}
