use super::{DeliveryTarget, Reported, Request, Session, Store, context};
use crate::{CONTINUE_SELECTION, Selection, Target, lab};
use anyhow::{Context, Result};

fn target(thread: i64) -> Target {
    Target {
        thread: Some(thread),
        ..Target::blank(1)
    }
}

fn start(
    store: &Store,
    id: i64,
    prompt: &str,
    route: &DeliveryTarget,
) -> Result<(Request, String)> {
    let (request, turn, _) =
        store.write(|db| store.start(db, id, (prompt, &[], &[]), (Some(route), None)))?;
    Ok((request, turn))
}

fn finish(store: &Store, request: &Request, turn: &str, status: &str) -> Result<()> {
    let (role, body) = match status {
        "idle" => ("assistant", "done"),
        "stopped" => ("error", "Stopped"),
        _ => ("error", "usage limit"),
    };
    store.finish(
        request,
        (turn, Reported::new()),
        &crate::work::Log::new(),
        (status, role, body),
    )?;
    Ok(())
}

#[test]
fn only_the_latest_pick_can_interrupt_and_continue_the_same_turn() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::at(dir.path())?;
    let id = store.thread(1, "Codex", None)?;
    let sent = store.delivery_target(id, "Codex")?;
    let (work, turn) = start(&store, id, "original request", &sent)?;
    let model = Selection::Model(target(id), "Codex", Some("test"), Some("high"));
    let first = store.choose_next(model)?.queued.context("queued model")?;
    let fast = Selection::Speed(target(id), "Codex", true);
    let last = store.choose_next(fast)?.queued.context("queued speed")?;
    assert_eq!(first.after, last.before);
    assert_eq!(turn, last.turn);
    assert_ne!(last.before, last.after);
    assert!(store.interrupt_for_selection(id, &first).is_err());
    assert!(!store.inspect(id)?.stopping);
    let goal = store.interrupt_for_selection(id, &last)?;
    assert!(store.inspect(id)?.stopping);
    assert!(store.interrupt_for_selection(id, &last).is_err());
    assert!(store.continue_selection(id, &last, goal.as_ref()).is_err());
    finish(&store, &work, &turn, "stopped")?;
    store.continue_selection(id, &last, goal.as_ref())?;
    let (next, _) = start(&store, id, CONTINUE_SELECTION, &last.after)?;
    assert_eq!(next.profile.fixed_model(), Some("test"));
    assert!(
        next.profile
            .args
            .iter()
            .any(|a| a == "service_tier=\"priority\"")
    );
    assert!(next.text.contains("original request"));
    assert!(store.continue_selection(id, &last, goal.as_ref()).is_err());
    assert!(start(&store, id, CONTINUE_SELECTION, &last.after).is_err());
    Ok(())
}

#[test]
fn fallback_cannot_overwrite_a_queued_model_effort_or_tier() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::at(dir.path())?;
    let id = store.thread_with_model(1, "Codex", None, Some("one"))?;
    let sent = store.delivery_target(id, "Codex")?;
    let (work, turn) = start(&store, id, "original request", &sent)?;
    let at = target(id);
    store.set_speed(at, "Codex", true)?;
    finish(&store, &work, &turn, "failed")?;
    let retry = || {
        store.fall_back_from(
            (at, "Codex"),
            ("Claude", None, None),
            "Usage limit",
            Some((&turn, &sent)),
        )
    };
    assert!(retry().is_err());
    assert!(store.thread_by_id(id)?.fast);
    store.set_speed(at, "Codex", false)?;
    store.configure_model(at, "Codex", Some("one"), Some("high"))?;
    assert!(retry().is_err());
    store.configure_model(at, "Codex", Some("two"), None)?;
    assert!(retry().is_err());
    assert_eq!(store.fallback_notes(id)?.len(), 0);
    store.configure_model(at, "Codex", Some("one"), None)?;
    assert_eq!(retry()?, id);
    assert_eq!(store.thread_by_id(id)?.provider, "Claude");
    assert_eq!(store.fallback_notes(id)?.len(), 1);
    Ok(())
}

#[test]
fn fallback_allows_only_the_revision_created_by_the_failed_edit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::at(dir.path())?;
    for later_edit in [false, true] {
        let id = store.thread(1, "Codex", None)?;
        let route = store.delivery_target(id, "Codex")?;
        let (work, turn) = start(&store, id, "original", &route)?;
        finish(&store, &work, &turn, "idle")?;
        let first = store.turn_anchors(id)?.pop().context("original prompt")?;
        let (edit, prompt, files, quotes) = store.prepare_edit(id, first, 0, "replacement")?;
        let sent = store.delivery_target(id, "Codex")?;
        let (work, turn, _) = store.write(|db| {
            store.start(
                db,
                id,
                (&prompt, &files, &quotes),
                (Some(&sent), Some(edit)),
            )
        })?;
        finish(&store, &work, &turn, "failed")?;
        let retry = || {
            store.fall_back_from(
                (target(id), "Codex"),
                ("Claude", None, None),
                "Usage limit",
                Some((&turn, &sent)),
            )
        };
        store.set_speed(target(id), "Codex", true)?;
        assert!(retry().is_err());
        store.set_speed(target(id), "Codex", false)?;
        if later_edit {
            let replacement = store
                .turn_anchors(id)?
                .pop()
                .context("replacement prompt")?;
            store.edit(replacement, "changed again")?;
            assert!(retry().is_err());
            assert_eq!(store.fallback_notes(id)?.len(), 0);
        } else {
            assert_eq!(retry()?, id);
            assert_eq!(store.thread_by_id(id)?.provider, "Claude");
        }
    }
    Ok(())
}

#[test]
fn a_switch_carries_the_whole_request_once_and_respects_new_sessions() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::at(dir.path())?;
    let id = store.thread(1, "Codex", None)?;
    let route = store.delivery_target(id, "Codex")?;
    let prompt = format!(
        "{}keep this instruction{}",
        "a".repeat(40_000),
        "b".repeat(65_000)
    );
    let (work, turn) = start(&store, id, &prompt, &route)?;
    finish(&store, &work, &turn, "stopped")?;
    let route = store.delivery_target(id, "Codex")?;
    let (next, turn) = start(&store, id, CONTINUE_SELECTION, &route)?;
    assert_eq!(next.text.matches(&prompt).count(), 1);
    finish(&store, &next, &turn, "stopped")?;
    let lab = lab::Lab {
        on: true,
        history: lab::History::None,
        ..lab::Lab::default()
    };
    let read = |ask| context(&store.db()?, (id, None), (ask, ask), &lab);
    assert_eq!(read(CONTINUE_SELECTION)?.0.matches(&prompt).count(), 1);
    store.set_goal(id, "finish the work")?;
    let route = store.delivery_target(id, "Codex")?;
    let (goal, turn) = start(&store, id, crate::goal::GO_ON, &route)?;
    finish(&store, &goal, &turn, "failed")?;
    let route = store.delivery_target(id, "Codex")?;
    let retry = format!("{}{}", crate::goal::GO_ON, crate::fallback::RESUME);
    let (attempt, turn) = start(&store, id, &retry, &route)?;
    finish(&store, &attempt, &turn, "stopped")?;
    let resumed = read(crate::goal::GO_ON)?.0;
    assert_eq!(resumed.matches(&prompt).count(), 1);
    assert!(!resumed.contains(crate::fallback::RESUME));
    assert_eq!(read("another request")?.0, "another request");
    store.arm_fresh(id, true)?;
    assert_eq!(read(CONTINUE_SELECTION)?.0, CONTINUE_SELECTION);
    Ok(())
}

#[test]
fn the_old_shell_cannot_restore_its_session_after_a_switch() -> Result<()> {
    let dir = tempfile::tempdir()?;
    std::fs::write(
        dir.path().join("providers.json"),
        r#"[{"name":"A","command":"bs"},{"name":"B","command":"bs"}]"#,
    )?;
    let store = Store::at(dir.path())?;
    let id = store.thread(1, "A", None)?;
    let sent = store.delivery_target(id, "A")?;
    let (work, turn) = start(&store, id, "original request", &sent)?;
    let watch = work.watch.as_ref().context("turn watcher")?;
    assert!(
        watch
            .completed
            .set(("scope".into(), "old".into(), None))
            .is_ok()
    );
    let change = Selection::Provider(id, "A", "B", None, None);
    let pick = store
        .choose_next(change)?
        .queued
        .context("queued provider")?;
    finish(&store, &work, &turn, "idle")?;
    assert!(store.continue_selection(id, &pick, None).is_err());
    let (next, _) = start(&store, id, "follow up", &pick.after)?;
    assert_eq!(next.session, Session::New);
    assert!(next.text.contains("original request"));
    assert!(next.text.contains("assistant: done"));
    let watch = next.watch.as_ref().context("new watcher")?;
    assert!(watch.resume("scope")?.is_none());
    Ok(())
}

#[test]
fn a_replacement_goal_cannot_resume_the_interrupted_request() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::at(dir.path())?;
    let id = store.thread(1, "Codex", None)?;
    store.set_goal(id, "first")?;
    let route = store.delivery_target(id, "Codex")?;
    let (work, turn) = start(&store, id, "work", &route)?;
    let pick = store
        .choose_next(Selection::Speed(target(id), "Codex", true))?
        .queued
        .context("queued speed")?;
    let goal = store.interrupt_for_selection(id, &pick)?.context("goal")?;
    store.set_goal(id, "replacement")?;
    store.change(
        "UPDATE goals SET begun=? WHERE thread=?",
        rusqlite::params![goal.begun, id],
    )?;
    finish(&store, &work, &turn, "stopped")?;
    assert!(store.continue_selection(id, &pick, Some(&goal)).is_err());
    assert_eq!(store.goal(id)?.context("new goal")?.wanted, "replacement");
    Ok(())
}

#[test]
fn a_failed_switch_cannot_reactivate_a_goal_before_acceptance() -> Result<()> {
    use crate::goal::{GO_ON, Rules, State};
    use std::sync::atomic::AtomicBool;
    let dir = tempfile::tempdir()?;
    let store = Store::at(dir.path())?;
    let id = store.thread(1, "Codex", None)?;
    store.set_goal_rules(
        None,
        Rules {
            can_pause: true,
            ..Rules::default()
        },
    )?;
    store.set_goal(id, "first")?;
    let route = store.delivery_target(id, "Codex")?;
    let (work, turn) = start(&store, id, "work", &route)?;
    let pick = store
        .choose_next(Selection::Speed(target(id), "Codex", true))?
        .queued
        .context("queued speed")?;
    let goal = store.interrupt_for_selection(id, &pick)?;
    finish(&store, &work, &turn, "stopped")?;
    let (_, resume) = store.continue_selection(id, &pick, goal.as_ref())?;
    let submit = || {
        store.run_checked(
            (id, Some(&pick.after), None, Some(&resume)),
            (GO_ON, &[], &[]),
            &AtomicBool::new(false),
            (|_| {}, |_| {}),
        )
    };
    assert_eq!(
        store.goal(id)?.context("stopped goal")?.state,
        State::Paused
    );
    store.set_speed(target(id), "Codex", false)?;
    assert!(submit().is_err());
    assert_eq!(
        store.goal(id)?.context("unchanged goal")?.state,
        State::Paused
    );
    store.set_speed(target(id), "Codex", true)?;
    store.set_goal(id, "new request")?;
    assert!(submit().is_err());
    assert_eq!(store.goal(id)?.context("new goal")?.wanted, "new request");
    assert_eq!(store.messages(id)?.len(), 2);
    Ok(())
}
