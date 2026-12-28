use crate::{
    Studio,
    check::{capture_review, click, open},
    tests::{fixture, pump_until, workspace},
};
use anyhow::{Context, Result, ensure};
use omarchycode::{NOTE, Tool, ToolState, Work};
use rune::Runtime;
use std::sync::Arc;

fn visible(rt: &Runtime<Studio>, words: &str) -> bool {
    rt.elements()
        .iter()
        .any(|e| !e.exiting && e.text.as_deref() == Some(words))
}

#[test]
fn send_now_keeps_the_partial_reply_above_the_followup() -> Result<()> {
    let dir = tempfile::tempdir()?;
    drop(workspace(&dir, 1)?);
    let profile = r#"[{"name":"Echo","command":"sh","args":["-c","cat >/dev/null; printf 'The draft is saved locally.'; exec sleep 12"]}]"#;
    std::fs::write(dir.path().join("providers.json"), profile)?;
    let mut rt = open(&dir, (1420., 900.))?;
    rt.update(|s, _| s.setup(Arc::new(|| {})));
    click(&mut rt, "pane-1/prompt")?;
    rt.paste("Check the desktop draft");
    rt.frame(0.);
    click(&mut rt, "pane-1/send")?;
    pump_until(&mut rt, |s| s.jobs.get(&1).is_some_and(|j| j.live.began()))?;
    click(&mut rt, "pane-1/prompt")?;
    rt.paste("Also check the phone");
    rt.frame(0.);
    rt.update(Studio::send_now);
    pump_until(&mut rt, |s| s.message_by_id(3).is_some())?;
    let (_, y) = rt.find("calls-2-said-0").context("partial answer")?;
    ensure!(y < rt.find("message-3").context("followup")?.1);
    ensure!(!visible(&rt, "Stopped"));
    click(&mut rt, "tools-2")?;
    ensure!(rt.find("calls-2-said-0").is_none());
    click(&mut rt, "pane-1/stop")?;
    pump_until(&mut rt, |s| {
        s.jobs.is_empty() && s.message_by_id(4).is_some()
    })?;
    ensure!(rt.find("calls-2-said-0").is_none());
    click(&mut rt, "tools-2")?;
    ensure!(rt.find("calls-2-said-0").is_some());
    drop(rt);
    let mut reopened = open(&dir, (1420., 900.))?;
    reopened.update(|s, _| s.setup(Arc::new(|| {})));
    pump_until(&mut reopened, |s| !s.interrupted_work().is_empty())?;
    ensure!(reopened.find("calls-2-said-0").is_some());
    Ok(())
}

#[test]
fn interrupted_work_is_ordered_and_failures_are_quiet() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = fixture(&dir, 1, 2)?;
    let history = rt.state.data.histories.get_mut(&1).context("messages")?;
    let [first, stop, follow, failure] = history.messages.as_mut_slice() else {
        anyhow::bail!("expected two turns")
    };
    first.body = "Check the phone build and save a draft".into();
    stop.role = "error".into();
    stop.body = "Stopped".into();
    stop.work = Some(Work {
        turn: "sample".into(),
        elapsed_ms: 190_000,
        tools: 2,
        issues: 2,
        notes: true,
    });
    follow.body = "Give me a second, the phone died".into();
    failure.role = "error".into();
    failure.body = "The phone went offline. Reconnect it to resume the install.".into();
    let note = |text| Tool::new(NOTE, ToolState::Completed).carry("", text);
    let items = vec![
        note("I saved the draft. The desktop build is ready."),
        Tool::new("Read", ToolState::Completed).describe("Info.plist"),
        Tool::new("Shell", ToolState::Interrupted).carry("check-device", ""),
        note("The installer is waiting for the phone to reconnect."),
    ];
    history
        .interrupted
        .insert("sample".into(), Arc::new(Ok(items)));
    let copied = rt
        .state
        .message_copy_text(rt.state.message_by_id(2).context("stop")?);
    ensure!(copied.ends_with("phone to reconnect.") && !copied.contains("check-device"));
    rt.update(|_, tx| tx.settle());
    rt.frame(0.);
    let mut y = 0.;
    for key in [
        "work-2",
        "calls-2-said-0",
        "calls-2-1-group",
        "calls-2-said-3",
        "message-3",
        "message-4",
    ] {
        let (_, next) = rt.find(key).with_context(|| format!("missing {key}"))?;
        ensure!(next > y, "{key} out of order");
        y = next;
    }
    ensure!(!visible(&rt, "Stopped") && !visible(&rt, "2 issues") && !visible(&rt, "failed"));
    ensure!(visible(&rt, "You stopped after 3m 10s") && visible(&rt, "interrupted"));
    ensure!(rt.find("delete-message-2").is_some());
    verify_error_color(&rt)?;
    capture_review()(&mut rt, "interrupted")?;
    Ok(())
}

fn verify_error_color(rt: &Runtime<Studio>) -> Result<()> {
    let colors = rt.state.data.colors;
    let elements = rt.elements();
    let failure = elements
        .iter()
        .find(|e| {
            e.text
                .as_deref()
                .is_some_and(|t| t.starts_with("The phone went"))
        })
        .context("failure")?;
    ensure!(failure.text_color == Some(colors.muted));
    Ok(())
}

#[test]
fn consecutive_prompts_keep_individual_actions_and_close_spacing() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = fixture(&dir, 1, 2)?;
    let history = rt.state.data.histories.get_mut(&1).context("messages")?;
    let [first, next, last, answer] = history.messages.as_mut_slice() else {
        anyhow::bail!("expected four messages")
    };
    first.body = "Can you check the build?".into();
    next.role = "user".into();
    next.body = "Just the desktop for now".into();
    last.body = "Keep the draft too".into();
    answer.body = "The desktop build passed. Your draft is still in the composer.".into();
    rt.update(|_, tx| tx.settle());
    rt.frame(0.);
    for key in ["copy-1", "copy-2", "copy-3", "delete-message-2"] {
        ensure!(rt.find(key).is_some(), "lost {key}");
    }
    let elements = rt.elements();
    let rect = |key: &str| {
        elements
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .map(|e| e.rect)
            .context("row")
    };
    let [_, top, _, height] = rect("message-1")?;
    let [_, second, _, _] = rect("message-2")?;
    ensure!((second - top - height - 4.).abs() < 1.);
    capture_review()(&mut rt, "grouped")?;
    Ok(())
}
