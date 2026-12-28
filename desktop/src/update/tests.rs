use super::*;
use crate::{
    check::click,
    tests::{pump_until, workspace},
};
use rune::Runtime;
use std::os::unix::fs::PermissionsExt;

pub(super) fn script(path: &Path, body: &str) -> Result<()> {
    std::fs::write(path, format!("#!/bin/sh\n{body}"))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

/// A stand-in for GitHub: a release of v99.0.0 whose package is `install`
/// writing into `$HOME/.local/bin`. The files beside it switch failures on.
fn github(dir: &Path) -> Result<State> {
    let home = dir.join("home");
    let make = dir.join("make");
    for path in [&home, &make] {
        std::fs::create_dir_all(path)?;
    }
    let installed = installed_desktop(&home);
    let folder = installed.parent().context("install folder")?;
    script(
        &make.join("install"),
        &format!(
            r#"[ -e "$HOME/refuse" ] && exit 1
mkdir -p '{}'
cat > '{}' <<'END'
#!/bin/sh
echo ready >&0
read -r decision
END
chmod 755 '{}'
"#,
            folder.display(),
            installed.display(),
            installed.display()
        ),
    )?;
    // Filler that does not compress keeps the size worth reporting.
    let noise: Vec<u8> = (0..200_000u32)
        .flat_map(|i| blake(i).to_le_bytes())
        .collect();
    std::fs::write(make.join("filler"), noise)?;
    let package = dir.join("package.tar.gz");
    let packed = Command::new("tar")
        .arg("-czf")
        .arg(&package)
        .args(["-C"])
        .arg(&make)
        .args(["install", "filler"])
        .status()?;
    ensure!(packed.success(), "tar failed");
    let size = package.metadata()?.len();
    let release = serde_json::json!({
        "tagName": "v99.0.0", "isImmutable": true, "isPrerelease": false, "isDraft": false,
        "assets": [{"name": asset(), "size": size}],
        "body": "Notes\n- Faster start\n- Fewer clicks\n",
        "publishedAt": "2026-12-20T10:00:00Z",
        "url": "https://github.com/example/example/releases/tag/v99.0.0"
    });
    std::fs::write(dir.join("release.json"), release.to_string())?;
    let root = dir.display();
    let gh = dir.join("gh");
    script(
        &gh,
        &format!(
            "case \"$2\" in\nview) [ -e {root}/offline ] && exit 1; cat {root}/release.json;;\ndownload) [ -e {root}/broken ] && exit 1\n  head -c {half} {root}/package.tar.gz > {name}; while [ -e {root}/hold ]; do sleep 0.02; done\n  cp {root}/package.tar.gz {name};;\nverify-asset) [ ! -e {root}/forged ];;\nesac\n",
            half = size / 2,
            name = asset(),
        ),
    )?;
    Ok(State::from_fixture(gh, home))
}

fn blake(i: u32) -> u32 {
    i.wrapping_mul(2_654_435_761).rotate_left(i % 31) ^ i.wrapping_mul(40_503)
}

fn desk(dir: &Path) -> Result<(tempfile::TempDir, Runtime<Studio>)> {
    let home = tempfile::tempdir()?;
    let mut rt = workspace(&home, 1)?;
    let update = github(dir)?;
    rt.update(|s, _| {
        s.setup(Arc::new(|| {}));
        s.update = update;
    });
    click(&mut rt, "settings")?;
    click(&mut rt, "category-about")?;
    Ok((home, rt))
}

fn settled(s: &Studio) -> bool {
    !s.update.busy()
}

#[test]
fn an_update_downloads_with_progress_and_restarts_into_the_new_build() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_home, mut rt) = desk(dir.path())?;
    click(&mut rt, "check-update")?;
    pump_until(&mut rt, settled)?;
    assert_eq!(rt.state.update.stage, Stage::Available);
    assert_eq!(rt.state.update.changes().map(<[String]>::len), Some(2));
    click(&mut rt, "close-panel")?;
    std::fs::write(dir.path().join("hold"), "")?;
    click(&mut rt, "update-pill")?;
    pump_until(&mut rt, |s| {
        s.update.percent().is_some_and(|n| (49..=50).contains(&n))
    })?;
    assert_eq!(rt.state.update.stage, Stage::Downloading);
    std::fs::remove_file(dir.path().join("hold"))?;
    pump_until(&mut rt, settled)?;
    assert_eq!(rt.state.update.stage, Stage::Downloaded);
    let program = installed_desktop(&dir.path().join("home"));
    assert!(!program.exists());
    click(&mut rt, "update-pill")?;
    assert_eq!(rt.state.panel, Some(Panel::Update));
    click(&mut rt, "cancel")?;
    assert!(!program.exists());
    click(&mut rt, "update-pill")?;
    click(&mut rt, "install-update")?;
    pump_until(&mut rt, settled)?;
    assert_eq!(rt.state.update.stage, Stage::Installed);
    assert!(program.is_file());
    assert!(rt.state.update.next.take().is_some());
    Ok(())
}

#[test]
fn each_failed_step_keeps_a_retry_and_installs_nothing() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_home, mut rt) = desk(dir.path())?;
    let flag = |name: &str| dir.path().join(name);
    let step = |rt: &mut Runtime<Studio>| -> Result<()> {
        click(rt, "check-update")?;
        pump_until(rt, settled)
    };
    std::fs::write(flag("offline"), "")?;
    step(&mut rt)?;
    assert!(matches!(
        rt.state.update.stage,
        Stage::Failed(Step::Check, _)
    ));
    std::fs::remove_file(flag("offline"))?;
    step(&mut rt)?;
    assert_eq!(rt.state.update.stage, Stage::Available);
    for bad in ["broken", "forged"] {
        std::fs::write(flag(bad), "")?;
        step(&mut rt)?;
        assert!(
            matches!(rt.state.update.stage, Stage::Failed(Step::Download, _)),
            "{bad}"
        );
        assert!(rt.state.update.package.is_none());
        std::fs::remove_file(flag(bad))?;
    }
    step(&mut rt)?;
    assert_eq!(rt.state.update.stage, Stage::Downloaded);
    std::fs::write(flag("home/refuse"), "")?;
    click(&mut rt, "check-update")?;
    click(&mut rt, "install-update")?;
    pump_until(&mut rt, settled)?;
    assert!(matches!(
        rt.state.update.stage,
        Stage::Failed(Step::Install, _)
    ));
    assert!(!flag("home/.local/bin/omarchycode-desktop").exists());
    std::fs::remove_file(flag("home/refuse"))?;
    click(&mut rt, "check-update")?;
    click(&mut rt, "install-update")?;
    pump_until(&mut rt, settled)?;
    assert_eq!(rt.state.update.stage, Stage::Installed);
    rt.state.update.next = None;
    Ok(())
}

#[test]
fn sidebar_shows_only_active_updates_and_offers_notes_on_keyboard_focus() -> Result<()> {
    let home = tempfile::tempdir()?;
    let mut rt = workspace(&home, 1)?;
    for stage in [Stage::Idle, Stage::Current] {
        rt.update(|s, _| s.update.stage = stage);
        rt.frame(0.);
        assert!(rt.find("update-pill").is_none());
    }
    rt.update(|s, _| {
        s.update.sample(Stage::Available, 0);
        s.update.hover = view::Hover::default();
    });
    rt.frame(0.);
    assert!(rt.find("update-card").is_none());
    rt.update(|_, tx| tx.focus("update-pill", true));
    rt.frame(0.);
    rt.frame(0.);
    assert!(rt.find("update-card").is_some());
    rt.key(rune::KeyEvent::from(rune::Key::Tab));
    rt.frame(0.);
    assert!(rt.find("update-notes").is_some());
    rt.key(rune::KeyEvent::from(rune::Key::Escape));
    rt.frame(0.);
    rt.frame(0.);
    assert!(rt.find("update-card").is_none());
    rt.update(|s, _| {
        s.update.hover.pin();
        if let Some(offer) = &mut s.update.offer {
            offer.notes.clear();
        }
    });
    rt.frame(0.);
    assert!(rt.find("update-card").is_none());
    Ok(())
}

#[test]
fn a_background_check_stays_quiet_when_it_fails() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (_home, mut rt) = desk(dir.path())?;
    click(&mut rt, "close-panel")?;
    std::fs::write(dir.path().join("offline"), "")?;
    rt.update(|s, _| s.check_update(false));
    pump_until(&mut rt, settled)?;
    // A failed check leaves a neutral retry button.
    assert!(rt.find("update-pill").is_some());
    assert!(rt.state.note.is_none());
    click(&mut rt, "update-pill")?;
    pump_until(&mut rt, settled)?;
    assert!(
        rt.state
            .note
            .as_deref()
            .is_some_and(|n| n.starts_with("Could not check"))
    );
    Ok(())
}

#[test]
fn the_new_build_starts_only_after_the_old_one_ends() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mark = dir.path().join("started");
    let program = dir.path().join("next");
    script(&program, &format!("touch {}\n", mark.display()))?;
    let mut old = Command::new("sleep").arg("30").spawn()?;
    let mut helper = restart(&program, old.id()).spawn()?;
    std::thread::sleep(Duration::from_millis(300));
    assert!(!mark.exists());
    old.kill()?;
    old.wait()?;
    assert!(helper.wait()?.success());
    assert!(mark.exists());
    Ok(())
}

#[test]
fn releases_are_stable_newer_immutable_and_platform_specific() -> Result<()> {
    let mut r = Release {
        tag_name: "v2.0.1".into(),
        is_immutable: true,
        is_draft: false,
        is_prerelease: false,
        assets: vec![Asset {
            name: asset(),
            size: 10,
        }],
        body: String::new(),
        published_at: None,
        url: String::new(),
    };
    assert!(available(&r)?);
    r.is_immutable = false;
    assert!(available(&r).is_err());
    r.is_immutable = true;
    r.tag_name = "v0.0.1".into();
    assert!(!available(&r)?);
    r.tag_name = "v3.0.0".into();
    r.assets.clear();
    assert!(available(&r).is_err());
    for bad in ["v1.0.2-beta", "v1.0", "v1.0.0/../", "--repo", "v01.2.3"] {
        assert!(version(bad).is_err());
    }
    Ok(())
}

fn background(rt: &mut Runtime<Studio>) {
    rt.update(|s, _| {
        s.setup(Arc::new(|| {}));
        s.connect_agents();
    });
}

#[test]
fn restart_rejoins_the_same_agent_without_resending() -> Result<()> {
    let dir = tempfile::tempdir()?;
    drop(workspace(&dir, 1)?);
    let profile = r#"[{"name":"Echo","command":"sh","args":["-c","cat >/dev/null; printf progress; sleep 30"]}]"#;
    std::fs::write(dir.path().join("providers.json"), profile)?;
    let open = || crate::check::open(&dir, (1420., 900.));
    let mut rt = open()?;
    background(&mut rt);
    click(&mut rt, "pane-1/prompt")?;
    rt.paste("only once");
    click(&mut rt, "pane-1/send")?;
    let working = |s: &Studio| s.jobs.get(&1).is_some_and(|j| j.live.reply() == "progress");
    pump_until(&mut rt, working)?;
    let store = omarchycode::Store::at(dir.path())?;
    let turn = store.inspect(1)?.turn.context("turn")?;
    click(&mut rt, "pane-1/prompt")?;
    rt.paste("wait for success");
    click(&mut rt, "pane-1/queue")?;
    click(&mut rt, "pane-1/prompt")?;
    rt.paste("still a draft");
    rt.frame(0.);
    assert_eq!(rt.state.active.draft.text, "still a draft");
    let next = dir.path().join("next");
    script(&next, "echo ready >&0; read -r decision")?;
    rt.state.update.ready = Some(next);
    rt.update(|s, _| s.restart_update());
    pump_until(&mut rt, settled)?;
    assert!(rt.state.update.next.take().is_some());
    rt.update(Studio::shutdown);
    drop(rt);
    ensure!(store.inspect(1)?.running());
    let mut rt = open()?;
    background(&mut rt);
    pump_until(&mut rt, working)?;
    assert_eq!(rt.state.active.draft.text, "still a draft");
    assert_eq!(
        rt.state.jobs.get(&1).context("agent")?.live.turn.as_ref(),
        Some(&turn)
    );
    assert_eq!(store.messages(1)?.len(), 1);
    assert!(rt.state.active.queue.waiting().1);
    click(&mut rt, "pane-1/stop")?;
    pump_until(&mut rt, |s| s.jobs.is_empty())?;
    let (queue, running) = rt.state.active.queue.waiting();
    assert!(!running);
    assert_eq!(queue.first().context("queue")?.prompt, "wait for success");
    assert_eq!(store.inspect(1)?.status, "stopped");
    Ok(())
}

fn waiting_desktop(dir: &tempfile::TempDir) -> Result<Runtime<Studio>> {
    let flag = dir.path().join("done");
    let wait = format!(
        "cat >/dev/null; printf ready; i=0; while [ ! -f '{}' ] && [ $i -lt 300 ]; do sleep 0.1; i=$((i+1)); done; printf finished; test ! -s '{}'",
        flag.display(),
        flag.display()
    );
    let profiles = serde_json::json!([{"name":"Echo","command":"sh","args":["-c", wait]}]);
    std::fs::write(dir.path().join("providers.json"), profiles.to_string())?;
    let mut rt = crate::check::open(dir, (1420., 900.))?;
    background(&mut rt);
    Ok(rt)
}

fn finished_while_closed(failed: bool) -> Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    drop(workspace(&dir, 1)?);
    let mut rt = waiting_desktop(&dir)?;
    click(&mut rt, "pane-1/prompt")?;
    rt.paste("original");
    click(&mut rt, "pane-1/send")?;
    pump_until(&mut rt, |s| {
        s.jobs.get(&1).is_some_and(|j| j.live.reply() == "ready")
    })?;
    click(&mut rt, "pane-1/prompt")?;
    rt.paste("queued");
    click(&mut rt, "pane-1/queue")?;
    rt.update(Studio::finish_quit);
    rt.update(Studio::shutdown);
    drop(rt);
    let (flag, status) = if failed {
        ("fail", "failed")
    } else {
        ("", "idle")
    };
    std::fs::write(dir.path().join("done"), flag)?;
    let store = omarchycode::Store::at(dir.path())?;
    for _ in 0..500 {
        if store.inspect(1)?.status == status {
            return Ok(dir);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    anyhow::bail!("The background turn did not finish")
}

#[test]
fn a_reply_while_closed_releases_the_queue_only_once() -> Result<()> {
    let dir = finished_while_closed(false)?;
    let store = omarchycode::Store::at(dir.path())?;
    for _ in 0..2 {
        let mut rt = crate::check::open(&dir, (1420., 900.))?;
        background(&mut rt);
        pump_until(&mut rt, |s| s.jobs.is_empty() && s.active.queue.is_empty())?;
        let messages = store.messages(1)?;
        assert_eq!(messages.len(), 4);
        assert_eq!(messages.get(2).context("follow-up")?.body, "queued");
        rt.update(Studio::finish_quit);
        rt.update(Studio::shutdown);
    }
    Ok(())
}

fn check_paused(dir: &tempfile::TempDir) -> Result<()> {
    let mut rt = crate::check::open(dir, (1420., 900.))?;
    background(&mut rt);
    rt.update(|s, tx| {
        s.poll(0., tx);
    });
    assert!(rt.state.jobs.is_empty());
    let (queue, running) = rt.state.active.queue.waiting();
    assert!(!running);
    assert_eq!(queue.first().context("queue")?.prompt, "queued");
    Ok(())
}

#[test]
fn a_failure_while_closed_keeps_the_queue_paused() -> Result<()> {
    let dir = finished_while_closed(true)?;
    check_paused(&dir)
}

#[test]
fn a_changed_connection_while_closed_keeps_the_queue_paused() -> Result<()> {
    let dir = finished_while_closed(false)?;
    std::fs::write(
        dir.path().join("providers.json"),
        r#"[{"name":"Echo","command":"cat","args":[]}]"#,
    )?;
    check_paused(&dir)
}

#[test]
fn another_turn_while_closed_keeps_the_queue_paused() -> Result<()> {
    let dir = finished_while_closed(false)?;
    let store = omarchycode::Store::at(dir.path())?;
    store.run(1, "elsewhere", &AtomicBool::new(false), |_| {})?;
    check_paused(&dir)?;
    assert_eq!(store.messages(1)?.len(), 4);
    Ok(())
}

#[test]
fn install_rejoins_two_agents_and_delivers_followups_once() -> Result<()> {
    let dir = tempfile::tempdir()?;
    drop(workspace(&dir, 2)?);
    let package = tempfile::tempdir()?;
    let flag = dir.path().join("done");
    let mut rt = waiting_desktop(&dir)?;
    for n in 1..=2 {
        click(&mut rt, &format!("pane-{n}/prompt"))?;
        rt.paste(format!("task {n}"));
        click(&mut rt, &format!("pane-{n}/send"))?;
        pump_until(&mut rt, |s| {
            s.jobs.get(&n).is_some_and(|j| j.live.reply() == "ready")
        })?;
    }
    click(&mut rt, "pane-2/prompt")?;
    for prompt in ["first follow-up", "second follow-up"] {
        rt.paste(prompt);
        click(&mut rt, "pane-2/queue")?;
    }
    rt.state.update = github(package.path())?;
    rt.update(|s, _| s.check_update(true));
    pump_until(&mut rt, settled)?;
    rt.update(Studio::download_update);
    pump_until(&mut rt, settled)?;
    rt.update(|s, _| s.install_update());
    pump_until(&mut rt, settled)?;
    ensure!(rt.state.update.next.take().is_some());
    rt.update(Studio::shutdown);
    drop(rt);
    let mut rt = crate::check::open(&dir, (1420., 900.))?;
    background(&mut rt);
    pump_until(&mut rt, |s| {
        s.jobs.len() == 2 && s.jobs.values().all(|j| j.live.reply() == "ready")
    })?;
    std::fs::write(flag, "")?;
    pump_until(&mut rt, |s| s.jobs.is_empty())?;
    let store = omarchycode::Store::at(dir.path())?;
    assert_eq!(store.messages(1)?.len(), 2);
    let messages = store.messages(2)?;
    let prompts: Vec<_> = messages
        .iter()
        .filter(|m| m.role == "user")
        .map(|m| m.body.as_str())
        .collect();
    assert_eq!(prompts, ["task 2", "first follow-up", "second follow-up"]);
    assert_eq!(messages.len(), 6);
    assert_eq!(messages.last().context("reply")?.body, "readyfinished");
    assert!(rt.state.active.queue.is_empty());
    Ok(())
}

#[test]
fn restart_keeps_the_switch_attached_to_the_original_turn() -> Result<()> {
    let dir = tempfile::tempdir()?;
    drop(workspace(&dir, 1)?);
    let profiles = r#"[{"name":"Echo","command":"sh","args":["-c","cat >/dev/null; printf progress; sleep 30"]},
        {"name":"Count","command":"wc","args":["-w"]}]"#;
    std::fs::write(dir.path().join("providers.json"), profiles)?;
    let open = || crate::check::open(&dir, (1120., 820.));
    let mut rt = open()?;
    background(&mut rt);
    click(&mut rt, "pane-1/prompt")?;
    rt.paste("only once");
    click(&mut rt, "pane-1/send")?;
    let working = |s: &Studio| s.jobs.get(&1).is_some_and(|j| j.live.reply() == "progress");
    pump_until(&mut rt, |s| {
        working(s)
            && s.data
                .histories
                .get(&1)
                .is_some_and(|h| !h.messages.is_empty())
    })?;
    crate::check::open_models(&mut rt, 1)?;
    click(&mut rt, "tab-Count")?;
    pump_until(&mut rt, |s| {
        !s.pending.write && s.selector.queued.contains_key(&1)
    })?;
    let store = omarchycode::Store::at(dir.path())?;
    let turn = store.inspect(1)?.turn.context("turn")?;
    rt.update(|s, tx| {
        s.finish_quit(tx);
        s.shutdown(tx);
    });
    drop(rt);
    let mut rt = open()?;
    background(&mut rt);
    pump_until(&mut rt, working)?;
    let agent = rt.state.jobs.get(&1).context("reconnected agent")?;
    assert!(agent.input.sent_target().is_some());
    assert_eq!(agent.live.turn.as_ref(), Some(&turn));
    assert_eq!(store.messages(1)?.len(), 1);
    click(&mut rt, "switch-now-1")?;
    pump_until(&mut rt, |s| s.jobs.is_empty())?;
    let prompts = store.prompt_models(1, None)?;
    let providers: Vec<_> = prompts.values().map(|p| p.provider.as_str()).collect();
    assert_eq!(providers, ["Echo", "Count"]);
    assert_eq!(store.snapshot()?.threads.len(), 1);
    Ok(())
}

#[test]
fn refused_or_broken_replacement_keeps_the_current_window_and_draft() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = workspace(&dir, 1)?;
    background(&mut rt);
    click(&mut rt, "pane-1/prompt")?;
    rt.paste("retain my draft");
    let next = dir.path().join("candidate");
    for body in ["exit 1", "echo 'Workspace needs a newer version' >&0"] {
        script(&next, body)?;
        rt.state.update.ready = Some(next.clone());
        rt.update(|s, _| s.restart_update());
        pump_until(&mut rt, settled)?;
        assert_eq!(rt.state.update.stage, Stage::Installed);
        assert!(!rt.state.pending.quit && rt.state.update.next.is_none());
        assert_eq!(rt.state.active.draft.text, "retain my draft");
        assert!(
            rt.state
                .note
                .as_deref()
                .is_some_and(|n| n.contains("Restart cancelled"))
        );
    }
    Ok(())
}

#[test]
fn replacement_waits_for_commit_and_uses_the_saved_slot() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let next = dir.path().join("candidate");
    script(
        &next,
        r#"echo ready >&0
read -r decision
[ "$decision" = open ] && echo "$3" > "$TASTO_HOME/slot"
"#,
    )?;
    let marker = dir.path().join("slot");
    drop(handoff::Prepared::start(&next, 3, dir.path())?);
    let replacement = handoff::Prepared::start(&next, 7, dir.path())?;
    assert!(!marker.exists());
    replacement.commit();
    for _ in 0..100 {
        if std::fs::read_to_string(&marker).is_ok_and(|s| s.trim() == "7") {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    bail!("Window did not resume")
}

#[test]
fn running_build_fits_between_mac_controls_and_sidebar_toggle() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = workspace(&dir, 1)?;
    for mac in [false, true] {
        if mac {
            crate::check::mac_insets(&mut rt);
        }
        for width in [210., 360., 520.] {
            rt.update(|s, tx| {
                s.splits = serde_json::from_value(
                    serde_json::json!({"columns":0.5,"rows":0.5,"rail":width}),
                )
                .unwrap_or_default();
                tx.settle();
            });
            rt.frame(0.);
            let bounds = |key: &str| {
                rt.elements()
                    .into_iter()
                    .find(|e| e.key.as_deref() == Some(key))
                    .map(|e| e.rect)
                    .context("header control")
            };
            let [left, top, w, h] = bounds("desktop-build")?;
            let [toggle, ..] = bounds("sidebar")?;
            let [_, y, _, height] = bounds("rail-title")?;
            assert!(w > 60. && left + w <= toggle && top >= y && top + h <= y + height);
            if mac {
                assert!(left >= 72.);
            }
        }
    }
    Ok(())
}
