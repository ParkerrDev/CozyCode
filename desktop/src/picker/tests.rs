use super::Choice;
use crate::{
    Panel, Studio,
    check::{click, open, open_models, wait_until},
    worker::Worker,
};
use anyhow::{Context, Result};
use omarchycode::{Store, interface::Preset};
use rune::{Key, KeyEvent, Mods, Runtime};
use std::sync::Arc;

fn working(dir: &tempfile::TempDir) -> Result<(Store, i64, Runtime<Studio>)> {
    std::fs::write(
        dir.path().join("providers.json"),
        r#"[{"name":"Echo","command":"sh","args":["-c","cat >/dev/null; sleep 20"]},
            {"name":"Work","command":"codex","args":["exec","-"]}]"#,
    )?;
    let store = Store::at(dir.path())?;
    let id = store.thread(1, "Echo", None)?;
    store.save_layout(&[id])?;
    let mut rt = open(dir, (1120., 820.))?;
    rt.state.worker = Some(Worker::new(store.clone(), Arc::new(|| {})));
    click(&mut rt, "pane-1/prompt")?;
    rt.paste("original");
    rt.frame(0.);
    click(&mut rt, "pane-1/send")?;
    wait_until(&mut rt, |s| {
        s.jobs.get(&id).is_some_and(|j| j.live.turn.is_some())
            && s.data
                .histories
                .get(&id)
                .is_some_and(|h| !h.messages.is_empty())
    })?;
    let models = ["first", "second"].map(|id| Choice {
        provider: "Work".into(),
        id: id.into(),
        name: id.into(),
        levels: vec!["low".into(), "high".into()],
        ..Choice::default()
    });
    rt.state.prefs.presets = models
        .iter()
        .map(|m| Preset {
            provider: m.provider.clone(),
            model: m.id.clone(),
            effort: Some("high".into()),
        })
        .collect();
    rt.state
        .selector
        .available
        .insert("Work".into(), models.to_vec());
    Ok((store, id, rt))
}

fn choose_work(rt: &mut Runtime<Studio>, id: i64) -> Result<()> {
    open_models(rt, 1)?;
    let next = KeyEvent {
        key: Key::Down,
        mods: Mods {
            shift: true,
            ..Mods::CMD
        },
    };
    // A repeated key during the write must leave Work's model list open.
    rt.key(next.clone());
    rt.key(next);
    rt.frame(0.);
    wait_until(rt, |s| {
        !s.pending.write && s.thread(id).is_some_and(|t| t.provider == "Work")
    })?;
    assert_eq!(rt.state.panel, Some(Panel::Picker));
    assert!(rt.find(&format!("switch-now-{id}")).is_some());
    assert!(rt.find("pick-Work-first").is_some());
    Ok(())
}

#[test]
fn returning_to_the_running_account_restores_custom_model_effort_and_fast() -> Result<()> {
    let dir = tempfile::tempdir()?;
    drop(crate::tests::fixture(&dir, 1, 1)?);
    std::fs::write(
        dir.path().join("providers.json"),
        r#"[{"name":"Echo","command":"codex","args":["exec","-"]},
            {"name":"Home","command":"codex","args":["exec","-"]},
            {"name":"Count","command":"wc","args":["-w"]}]"#,
    )?;
    let store = Store::at(dir.path())?;
    let target = omarchycode::Target {
        thread: Some(1),
        ..omarchycode::Target::blank(1)
    };
    store.configure_model(target, "Echo", Some("custom"), Some("high"))?;
    store.set_speed(target, "Echo", true)?;
    let mut rt = open(&dir, (1120., 820.))?;
    rt.state
        .prefs
        .accounts
        .insert("codex".into(), "Home".into());
    // Stand in for another window's live turn without launching Codex.
    let db = rusqlite::Connection::open(dir.path().join("state.db"))?;
    db.execute_batch(
        "UPDATE threads SET status='running' WHERE id=1;
         INSERT INTO live_turns(thread) VALUES(1);",
    )?;
    let original = store.delivery_target(1, "Echo")?;
    rt.state.worker = Some(Worker::new(store.clone(), Arc::new(|| {})));
    open_models(&mut rt, 1)?;
    click(&mut rt, "tab-Count")?;
    wait_until(&mut rt, |s| {
        !s.pending.write && s.thread(1).is_some_and(|t| t.provider == "Count")
    })?;
    assert!(rt.find("switch-now-1").is_some());
    assert_eq!(rt.state.pool_face("codex").as_deref(), Some("Echo"));
    click(&mut rt, "tab-Echo")?;
    wait_until(&mut rt, |s| {
        !s.pending.write && s.thread(1).is_some_and(|t| t.provider == "Echo")
    })?;
    let saved = store.thread_by_id(1)?;
    assert_eq!(saved.model.as_deref(), Some("custom"));
    assert_eq!(saved.effort.as_deref(), Some("high"));
    assert!(saved.fast);
    assert_eq!(original, store.delivery_target(1, "Echo")?);
    assert!(rt.state.selector.queued.is_empty());
    assert!(rt.find("switch-now-1").is_none());
    Ok(())
}

#[test]
fn advanced_presets_and_fast_queue_one_change_for_the_same_turn() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, id, mut rt) = working(&dir)?;
    let original = store.delivery_target(id, "Echo")?;
    let switch = format!("switch-now-{id}");
    choose_work(&mut rt, id)?;
    click(&mut rt, "effort-2")?;
    wait_until(&mut rt, |s| {
        !s.pending.write
            && s.thread(id)
                .is_some_and(|t| t.effort.as_deref() == Some("high"))
    })?;
    assert_eq!(rt.state.panel, None);
    assert!(rt.find(&switch).is_some());
    click(&mut rt, "pane-1/providers")?;
    rt.key(Key::Right.into());
    rt.frame(0.);
    wait_until(&mut rt, |s| {
        !s.pending.write
            && s.thread(id)
                .is_some_and(|t| t.model.as_deref() == Some("second"))
    })?;
    click(&mut rt, "presets-fast")?;
    wait_until(&mut rt, |s| {
        !s.pending.write && s.thread(id).is_some_and(|t| t.fast)
    })?;
    assert!(rt.find(&switch).is_some());
    let job = rt.state.jobs.get(&id).context("original job")?;
    let pick = rt
        .state
        .selector
        .queued
        .get(&id)
        .context("queued selection")?;
    assert!(!job.stopping());
    assert_eq!(job.live.turn.as_ref(), Some(&pick.turn));
    assert_eq!(pick.before, original);
    assert_eq!(pick.after, store.delivery_target(id, "Work")?);
    rt.key(Key::Escape.into());
    rt.frame(0.);
    click(&mut rt, "pane-1/stop")?;
    wait_until(&mut rt, |s| !s.jobs.contains_key(&id))?;
    assert!(!rt.state.selector.queued.contains_key(&id));
    Ok(())
}
