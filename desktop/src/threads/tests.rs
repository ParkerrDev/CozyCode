use crate::{
    Studio,
    check::click,
    tests::{live_runtime, pump_until, workspace},
};
use anyhow::{Context, Result, ensure};
use omarchycode::Store;
use rune::{Key, KeyEvent, Mods, Runtime};
use tempfile::TempDir;

fn desk(dir: &TempDir, threads: usize) -> Result<(Store, Runtime<Studio>)> {
    drop(workspace(dir, threads)?);
    let store = Store::at(dir.path())?;
    for id in store.layout()? {
        store.rename_thread(id, &format!("Task {id}"))?;
    }
    let mut rt = live_runtime(&store);
    pump_until(&mut rt, |s| s.data.sidebar.threads.len() == threads)?;
    Ok((store, rt))
}

fn key(rt: &mut Runtime<Studio>, key: Key) {
    rt.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    rt.update(|_, tx| tx.settle());
    rt.frame(0.);
}

/// A key as the window receives it when no field takes it.
fn shortcut(rt: &mut Runtime<Studio>, key: Key) {
    let event = KeyEvent {
        key,
        mods: Mods::default(),
    };
    rt.update(|s, tx| {
        s.key(&event, tx);
    });
    rt.frame(0.);
    rt.frame(0.);
}

fn right_click(rt: &mut Runtime<Studio>, id: &str) -> Result<()> {
    rt.settle_all();
    rt.frame(0.);
    let (x, y) = rt.find(id).with_context(|| format!("no {id}"))?;
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    rt.frame(0.);
    Ok(())
}

#[test]
fn the_menu_settles_and_undoes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_store, mut rt) = desk(&dir, 2)?;
    right_click(&mut rt, "thread-2")?;
    click(&mut rt, "thread-menu-settle")?;
    pump_until(&mut rt, |s| s.facts(2).is_some_and(|f| f.settled.is_some()))?;
    ensure!(rt.find("shelf-settled").is_some(), "no settled shelf");
    ensure!(rt.find("thread-2").is_none(), "settled thread still listed");
    click(&mut rt, "thread-undo-action")?;
    pump_until(&mut rt, |s| s.facts(2).is_some_and(|f| f.settled.is_none()))?;
    ensure!(rt.find("thread-2").is_some());
    Ok(())
}

#[test]
fn a_snooze_leaves_the_list_and_wakes_from_its_shelf() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_store, mut rt) = desk(&dir, 2)?;
    right_click(&mut rt, "thread-2")?;
    click(&mut rt, "thread-menu-snooze")?;
    click(&mut rt, "thread-menu-snooze-0")?;
    pump_until(&mut rt, |s| s.facts(2).is_some_and(|f| f.wake.is_some()))?;
    ensure!(rt.find("thread-2").is_none());
    click(&mut rt, "shelf-snoozed")?;
    ensure!(rt.find("thread-2").is_some());
    right_click(&mut rt, "thread-2")?;
    click(&mut rt, "thread-menu-snooze")?;
    pump_until(&mut rt, |s| s.facts(2).is_some_and(|f| f.snoozed.is_none()))
}

#[test]
fn f2_renames_in_the_row_and_escape_keeps_the_title() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, mut rt) = desk(&dir, 1)?;
    shortcut(&mut rt, Key::Function(2));
    ensure!(
        rt.presented_focus_key() == Some("thread-edit"),
        "focus is on {:?}",
        rt.presented_focus_key()
    );
    rt.paste("Fix the login form");
    key(&mut rt, Key::Enter);
    pump_until(&mut rt, |s| {
        s.thread(1).is_some_and(|t| t.title == "Fix the login form")
    })?;
    ensure!(rt.find("thread-edit").is_none());
    shortcut(&mut rt, Key::Function(2));
    rt.paste("Something else");
    key(&mut rt, Key::Escape);
    ensure!(rt.find("thread-edit").is_none());
    ensure!(store.thread_by_id(1)?.title == "Fix the login form");
    Ok(())
}

#[test]
fn deleting_an_open_thread_keeps_the_draft_in_an_empty_pane() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, mut rt) = desk(&dir, 2)?;
    rt.update(|s, _| s.active.draft.insert("Not sent yet"));
    let shown = rt.state.active.target.thread.context("open thread")?;
    right_click(&mut rt, &format!("thread-{shown}"))?;
    click(&mut rt, "thread-menu-delete")?;
    click(&mut rt, "thread-delete-cancel")?;
    ensure!(store.thread_by_id(shown).is_ok(), "cancel deleted it");
    right_click(&mut rt, &format!("thread-{shown}"))?;
    click(&mut rt, "thread-menu-delete")?;
    click(&mut rt, "thread-delete-confirm")?;
    pump_until(&mut rt, |s| s.active.target.thread.is_none())?;
    ensure!(store.thread_by_id(shown).is_err(), "still stored");
    ensure!(rt.state.active.draft.text == "Not sent yet");
    pump_until(&mut rt, |s| s.data.sidebar.threads.len() == 1)?;
    ensure!(rt.find(&format!("thread-{shown}")).is_none());
    Ok(())
}

#[test]
fn a_thread_deleted_elsewhere_leaves_its_pane() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, mut rt) = desk(&dir, 2)?;
    let shown = rt.state.active.target.thread.context("open thread")?;
    store.delete_thread(shown)?;
    rt.update(|s, _| s.refresh());
    pump_until(&mut rt, |s| s.active.target.thread.is_none())?;
    ensure!(rt.state.note.as_deref() == Some("That thread was deleted."));
    Ok(())
}

#[test]
fn deleting_a_running_thread_stops_its_agent_first() -> Result<()> {
    let dir = tempfile::tempdir()?;
    drop(workspace(&dir, 1)?);
    std::fs::write(
        dir.path().join("providers.json"),
        r#"[{"name":"Echo","command":"sleep","args":["60"]}]"#,
    )?;
    let store = Store::at(dir.path())?;
    let mut rt = live_runtime(&store);
    click(&mut rt, "pane-1/prompt")?;
    rt.paste("Wait");
    key(&mut rt, Key::Enter);
    pump_until(&mut rt, |s| {
        s.jobs.contains_key(&1) && s.thread(1).is_some_and(|t| t.status == "running")
    })?;
    ensure!(store.delete_thread(1).is_err(), "deleted while running");
    right_click(&mut rt, "thread-1")?;
    click(&mut rt, "thread-menu-delete")?;
    click(&mut rt, "thread-delete-confirm")?;
    pump_until(&mut rt, |s| s.active.target.thread.is_none())?;
    ensure!(rt.state.jobs.is_empty(), "agent still runs");
    ensure!(store.thread_by_id(1).is_err());
    Ok(())
}

#[test]
fn projects_without_threads_can_be_removed_one_by_one_or_together() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, mut rt) = desk(&dir, 1)?;
    let root = dir.path().to_string_lossy().into_owned();
    let mut ids = Vec::new();
    for name in ["Atlas", "Birch", "Cedar"] {
        ids.push(store.project(name, std::slice::from_ref(&root))?);
    }
    rt.update(|s, _| s.refresh());
    pump_until(&mut rt, |s| s.data.overview.projects.len() == 4)?;
    let first = *ids.first().context("project")?;
    rt.update(|s, tx| {
        s.act(crate::Action::Thread(super::Input::AskProject(first)), tx);
    });
    pump_until(&mut rt, |s| s.threads.asked.is_some())?;
    click(&mut rt, "thread-delete-confirm")?;
    pump_until(&mut rt, |s| s.data.overview.projects.len() == 3)?;
    rt.update(|s, tx| s.act(crate::Action::Thread(super::Input::AskEmpty), tx));
    pump_until(&mut rt, |s| s.threads.asked.is_some())?;
    click(&mut rt, "thread-delete-confirm")?;
    pump_until(&mut rt, |s| s.data.overview.projects.len() == 1)?;
    ensure!(rt.find("thread-1").is_some(), "the thread went too");
    Ok(())
}

#[test]
fn a_thread_left_without_a_word_is_discarded_and_one_with_a_draft_stays() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, mut rt) = desk(&dir, 1)?;
    let blank = store.thread(1, "Echo", None)?;
    let drafted = store.thread(1, "Echo", None)?;
    rt.update(|s, _| s.refresh());
    pump_until(&mut rt, |s| s.data.sidebar.threads.len() == 3)?;
    ensure!(
        rt.find(&format!("thread-{blank}")).is_none(),
        "blank thread listed"
    );
    let open = |rt: &mut Runtime<Studio>, id| {
        let target = crate::Target {
            project: 1,
            thread: Some(id),
            parent: None,
        };
        rt.update(|s, tx| s.select(target, tx));
        rt.frame(0.);
    };
    open(&mut rt, drafted);
    rt.paste("Later");
    rt.frame(0.);
    open(&mut rt, blank);
    ensure!(rt.find(&format!("thread-{drafted}")).is_some());
    click(&mut rt, "thread-1")?;
    pump_until(&mut rt, |s| s.data.sidebar.threads.len() == 2)?;
    ensure!(store.thread_deleted(blank)?);
    ensure!(!store.thread_deleted(drafted)?);
    ensure!(rt.state.note.is_none(), "{:?}", rt.state.note);
    Ok(())
}

#[test]
fn a_project_is_renamed_in_its_row() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, mut rt) = desk(&dir, 1)?;
    right_click(&mut rt, "project-1")?;
    click(&mut rt, "thread-menu-project-rename")?;
    ensure!(rt.state.panel.is_none(), "a popup opened");
    ensure!(rt.presented_focus_key() == Some("project-edit"));
    rt.paste("Lighthouse");
    key(&mut rt, Key::Enter);
    ensure!(rt.find("project-edit").is_none());
    pump_until(&mut rt, |_| {
        store
            .snapshot()
            .is_ok_and(|now| now.projects.iter().any(|p| p.name == "Lighthouse"))
    })?;
    ensure!(rt.find("project-1").is_some());
    Ok(())
}

#[test]
fn a_thread_can_start_outside_every_project() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_store, mut rt) = desk(&dir, 1)?;
    click(&mut rt, "scratch")?;
    let target = rt.state.active.target;
    ensure!(target.project != 1 && target.thread.is_none());
    let project = rt.state.data.overview.projects.iter();
    let own = project.clone().find(|p| p.id == target.project);
    ensure!(own.is_some_and(|p| rt.state.scratch(p)));
    ensure!(rt.presented_focus_key() == Some("pane-1/prompt"));
    click(&mut rt, "thread-1")?;
    click(&mut rt, "scratch")?;
    ensure!(rt.state.active.target.project == target.project);
    Ok(())
}

#[test]
fn a_draft_left_behind_waits_in_the_list() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, mut rt) = desk(&dir, 1)?;
    let other = store.thread(1, "Echo", None)?;
    store.rename_thread(other, "Another")?;
    rt.update(|s, _| s.refresh());
    pump_until(&mut rt, |s| s.thread(other).is_some())?;
    let other = format!("thread-{other}");
    let blank = crate::Target::blank(1);
    rt.update(|s, tx| s.select(blank, tx));
    rt.paste("Sketch the hinge\nand more");
    rt.frame(0.);
    click(&mut rt, "thread-1")?;
    ensure!(rt.find("draft-0").is_some(), "the draft is not listed");
    rt.paste("Half a reply");
    rt.frame(0.);
    click(&mut rt, &other)?;
    ensure!(rt.state.waiting_draft(1).as_deref() == Some("Half a reply"));
    click(&mut rt, "draft-0")?;
    ensure!(rt.state.active.draft.text == "Sketch the hinge\nand more");
    ensure!(rt.state.active.target == blank);
    click(&mut rt, &other)?;
    let at = rt.state.drafts.iter().position(|p| p.target == blank);
    let at = at.context("the draft is gone")?;
    click(&mut rt, &format!("draft-drop-{at}"))?;
    ensure!(rt.state.drafts.iter().all(|p| p.target != blank));
    Ok(())
}

#[test]
fn threads_without_a_project_stand_under_chats() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, mut rt) = desk(&dir, 1)?;
    let home = store.scratch()?;
    let id = store.thread(home, "Echo", None)?;
    store.rename_thread(id, "Plan the weekend")?;
    rt.update(|s, _| s.refresh());
    pump_until(&mut rt, |s| s.thread(id).is_some())?;
    ensure!(rt.find("chats").is_some() && rt.find(&format!("project-{home}")).is_none());
    ensure!(rt.state.project_name(home) == "Chat");
    click(&mut rt, "chats")?;
    ensure!(
        rt.find(&format!("thread-{id}")).is_none(),
        "the heading does not fold"
    );
    Ok(())
}

/// Branches are what tells threads of one project apart, so a card names the
/// one checked out in the project's folder as well as a worktree's.
#[test]
fn a_card_names_the_branch_of_every_checkout() -> Result<()> {
    let dir = tempfile::tempdir()?;
    drop(workspace(&dir, 2)?);
    let store = Store::at(dir.path())?;
    let (main, tree) = (dir.path().join("lamp"), dir.path().join("lamp-hinge"));
    let linked = main.join(".git/worktrees/lamp-hinge");
    std::fs::create_dir_all(&linked)?;
    std::fs::create_dir_all(&tree)?;
    std::fs::write(main.join(".git/HEAD"), "ref: refs/heads/master\n")?;
    std::fs::write(linked.join("HEAD"), "ref: refs/heads/fix/hinge\n")?;
    let pointer = format!("gitdir: {}\n", linked.display());
    std::fs::write(tree.join(".git"), pointer)?;
    let roots = [&main, &tree].map(|p| p.display().to_string());
    let project = store.project("Lamp", &roots)?;
    let threads = [
        store.thread(project, "Echo", None)?,
        store.thread(project, "Echo", None)?,
    ];
    let [plain, apart] = threads;
    store.set_folder(apart, tree.to_str())?;
    for id in threads {
        store.rename_thread(id, &format!("Lamp {id}"))?;
    }
    let mut rt = live_runtime(&store);
    pump_until(&mut rt, |s| s.thread_place(apart).is_some())?;
    rt.settle_all();
    rt.frame(0.);
    let branch = |id| rt.state.thread_place(id).map(|p| p.branch.as_str());
    ensure!(branch(plain) == Some("master") && branch(apart) == Some("fix/hinge"));
    let all = rt.elements();
    for id in threads {
        let card = format!("thread-{id}");
        let card = all.iter().find(|e| e.key.as_deref() == Some(card.as_str()));
        let [x, y, w, h] = card.context("no card")?.rect;
        let inside = |[bx, by, bw, bh]: [f32; 4]| {
            bw > 20. && bx >= x && by >= y && bx + bw <= x + w && by + bh <= y + h
        };
        let mut named = all.iter().filter(|e| e.key.as_deref() == Some("branch"));
        ensure!(named.any(|e| inside(e.rect)), "no branch on {id}");
    }
    Ok(())
}

#[test]
fn sidebar_reopens_the_parked_draft_once_and_can_manage_its_pane() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_, mut rt) = desk(&dir, 2)?;
    rt.update(|s, tx| {
        s.focus_pane(2, tx);
        s.active.draft = rune::TextEdit::new("  my draft ");
        s.close_pane(2, tx);
    });
    right_click(&mut rt, "thread-2")?;
    click(&mut rt, "thread-menu-beside")?;
    ensure!(rt.state.active.target.thread == Some(2));
    ensure!(rt.state.active.draft.text == "  my draft " && rt.state.drafts.is_empty());
    right_click(&mut rt, "thread-1")?;
    click(&mut rt, "thread-menu-context")?;
    ensure!(rt.state.active.target.thread == Some(1));
    ensure!(rt.state.panel == Some(crate::Panel::Insight));
    ensure!(rt.state.references.menu.is_none());
    click(&mut rt, "close-panel")?;
    ensure!(rt.state.panel.is_none());
    right_click(&mut rt, "thread-2")?;
    click(&mut rt, "thread-menu-zoom")?;
    ensure!(rt.state.expanded);
    rt.state.active.draft = rune::TextEdit::new("  \t\n ");
    right_click(&mut rt, "thread-2")?;
    click(&mut rt, "thread-menu-close-pane")?;
    ensure!(rt.state.others.is_empty() && rt.state.drafts.is_empty());
    Ok(())
}

#[test]
fn working_precedes_more_recent_idle_threads() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_, mut rt) = desk(&dir, 2)?;
    for t in &mut rt.state.data.overview.threads {
        if t.id == 1 {
            t.status = "running".into();
        }
    }
    ensure!(rt.state.recent_threads().first().is_some_and(|t| t.id == 1));
    Ok(())
}

fn mixed_groups(rt: &mut Runtime<Studio>) -> Result<()> {
    let first = rt
        .state
        .data
        .overview
        .projects
        .first()
        .cloned()
        .context("project")?;
    rt.update(|s, tx| {
        s.active.draft.insert("Still writing");
        for (id, name) in [(20, "Second"), (30, "Unused")] {
            s.data.overview.projects.push(omarchycode::Project {
                id,
                name: name.into(),
                ..first.clone()
            });
        }
        for thread in &mut s.data.overview.threads {
            match thread.id {
                2 => thread.project = 20,
                3 => thread.project = 40,
                _ => (),
            }
        }
        s.data.loose.insert(40);
        s.away_sample();
        tx.settle();
    });
    rt.frame(0.);
    Ok(())
}

#[test]
fn collapse_all_folds_every_group_and_keeps_the_open_prompt() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_, mut rt) = desk(&dir, 3)?;
    let target = rt.state.active.target;
    mixed_groups(&mut rt)?;
    ensure!(rt.find("pane-1/refine").is_none() && rt.find("refine-part").is_none());
    click(&mut rt, "other-projects")?;
    click(&mut rt, "project-20")?;
    click(&mut rt, "collapse-all")?;
    for key in [
        "project-1",
        "project-20",
        "chats",
        "other-projects",
        "device-laptop",
    ] {
        ensure!(rt.find(key).is_some(), "lost heading {key}");
    }
    let rows = [
        "thread-1",
        "thread-2",
        "thread-3",
        "project-30",
        "away-laptop-4",
    ];
    for key in rows {
        ensure!(rt.find(key).is_none(), "{key} remained visible");
    }
    ensure!(rt.state.active.target == target && rt.state.active.draft.text == "Still writing");
    click(&mut rt, "expand-all")?;
    for key in rows {
        ensure!(rt.find(key).is_some(), "did not reopen {key}");
    }
    click(&mut rt, "collapse-all")?;
    click(&mut rt, "project-1")?;
    ensure!(rt.find("thread-1").is_some() && rt.find("thread-2").is_none());
    ensure!(rt.find("collapse-all").is_some());
    Ok(())
}

#[test]
fn collapse_all_in_recent_only_folds_the_shelves() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_, mut rt) = desk(&dir, 2)?;
    click(&mut rt, "recent-order")?;
    ensure!(rt.find("collapse-all").is_none() && rt.find("expand-all").is_none());
    rt.update(|s, tx| {
        s.data.sidebar.threads.entry(2).or_default().settled = Some(1);
        s.threads.shelves.insert(super::Shelf::Settled);
        tx.settle();
    });
    rt.frame(0.);
    click(&mut rt, "collapse-all")?;
    ensure!(rt.find("thread-1").is_some() && rt.find("thread-2").is_none());
    ensure!(rt.state.collapsed.is_empty());
    click(&mut rt, "expand-all")?;
    ensure!(rt.find("thread-2").is_some());
    Ok(())
}

#[test]
fn another_windows_turn_has_a_working_stop_button() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, mut rt) = desk(&dir, 1)?;
    std::fs::write(
        dir.path().join("providers.json"),
        r#"[{"name":"Echo","command":"sleep","args":["15"]}]"#,
    )?;
    let outside = Store::at(dir.path())?;
    let (ready, started) = std::sync::mpsc::channel();
    let task = std::thread::spawn(move || {
        outside.run_notified(
            1,
            "Wait",
            &std::sync::atomic::AtomicBool::new(false),
            (
                |turn| {
                    let _ = ready.send(turn);
                },
                |_| {},
            ),
        )
    });
    let turn = started.recv_timeout(std::time::Duration::from_secs(5))?;
    rt.update(|s, _| s.refresh());
    pump_until(&mut rt, |s| {
        s.facts(1).and_then(|f| f.turn.as_ref()) == Some(&turn)
    })?;
    ensure!(rt.state.jobs.is_empty() && rt.find("pane-1/send").is_none());
    click(&mut rt, "pane-1/stop")?;
    ensure!(task.join().is_ok());
    ensure!(store.inspect(1)?.status == "stopped");
    rt.update(|s, _| s.refresh());
    pump_until(&mut rt, |s| !s.thread_running(1))?;
    ensure!(rt.find("pane-1/send").is_some());
    Ok(())
}

#[test]
fn detach_is_available_before_the_first_chat_and_keeps_the_open_draft() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (store, mut rt) = desk(&dir, 1)?;
    let id = rt.state.active.target.thread.context("thread")?;
    rt.state.active.draft.insert("keep this draft");
    right_click(&mut rt, &format!("thread-{id}"))?;
    click(&mut rt, "thread-menu-move")?;
    click(&mut rt, "thread-menu-detach")?;
    pump_until(&mut rt, |s| s.loose(s.active.target.project))?;
    ensure!(rt.state.active.target.thread == Some(id));
    ensure!(rt.state.active.draft.text == "keep this draft");
    ensure!(store.thread_by_id(id)?.project == store.scratch()?);
    right_click(&mut rt, &format!("thread-{id}"))?;
    click(&mut rt, "thread-menu-move")?;
    ensure!(rt.find("thread-menu-detach").is_none());
    click(&mut rt, "thread-menu-move-1")?;
    pump_until(&mut rt, |s| s.active.target.project == 1)?;
    ensure!(rt.state.active.draft.text == "keep this draft");
    Ok(())
}

#[test]
fn the_open_desktop_follows_metadata_and_draws_the_selected_thread_icon() -> Result<()> {
    use serde_json::json;
    let dir = tempfile::tempdir()?;
    let (store, mut rt) = desk(&dir, 1)?;
    let folder = dir.path().join("paint");
    std::fs::create_dir(&folder)?;
    let meta = folder.join("identity.json");
    std::fs::write(&meta, r#"{"title":"Paint","icon":"art.svg"}"#)?;
    std::fs::write(
        folder.join("art.svg"),
        include_bytes!("../../../assets/icon.svg"),
    )?;
    let project = store.project("Art", &[folder.display().to_string()])?;
    let server = omarchycode::mcp::Server::new(&store, Some(1));
    let answer = server.answer(&json!({
        "jsonrpc":"2.0","id":1,"method":"tools/call","params":{
            "name":"update_threads","arguments":{"changes":[{"project":project,"title_from":"identity.json"}]}
        }
    })).context("tool call")?;
    ensure!(
        answer.pointer("/result/isError") == Some(&json!(false)),
        "{answer}"
    );
    pump_until(&mut rt, |s| {
        s.active.target.project == project && s.thread_mark(1, 14.).is_some()
    })?;
    ensure!(rt.find("thread-icon-1").is_some());
    ensure!(rt.find("thread-project-icon-1").is_none());
    ensure!(rt.state.thread(1).is_some_and(|t| t.title == "Paint"));
    rt.state.active.draft.insert("no interruption");
    std::fs::write(&meta, r#"{"title":"Sketch"}"#)?;
    pump_until(&mut rt, |s| {
        s.thread(1).is_some_and(|t| t.title == "Sketch") && s.thread_mark(1, 14.).is_none()
    })?;
    ensure!(rt.state.active.draft.text == "no interruption");
    ensure!(rt.find("thread-icon-1").is_none());
    ensure!(rt.find("thread-project-icon-1").is_some());
    Ok(())
}
