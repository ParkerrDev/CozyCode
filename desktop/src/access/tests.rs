use crate::{
    Panel, Studio,
    check::{click, open, wait_until},
    layout::Pane,
};
use anyhow::{Context, Result};
use omarchycode::{Permission, Reach, Store, access::Wants};
use rune::Runtime;

fn studio(dir: &tempfile::TempDir) -> Result<Runtime<Studio>> {
    let mut rt = open(dir, (1420., 900.))?;
    rt.update(|s, tx| {
        s.setup(std::sync::Arc::new(|| {}));
        s.data.password = true;
        tx.settle();
    });
    rt.frame(0.);
    Ok(rt)
}

fn shown(s: &Studio) -> Reach {
    s.pane_reach(&s.active)
}

#[test]
fn a_blank_thread_takes_a_level_and_one_more_press_makes_it_the_default() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = studio(&dir)?;
    rt.update(|s, tx| {
        s.active = Pane::new(1, s.data.blank_target(), s.data.default_provider());
        tx.settle();
    });
    rt.frame(0.);
    assert_eq!(shown(&rt.state), Reach::Computer);
    click(&mut rt, "pane-1/access")?;
    assert_eq!(rt.state.panel, Some(Panel::Access));
    assert!(rt.find("access-default").is_none());
    click(&mut rt, "access-sudo")?;
    wait_until(&mut rt, |s| shown(s) == Reach::Sudo && !s.busy())?;
    assert_eq!(rt.state.panel, Some(Panel::Access), "it stays open");
    assert_eq!(rt.state.data.reach, Reach::Computer);
    click(&mut rt, "access-default")?;
    wait_until(&mut rt, |s| s.data.reach == Reach::Sudo && !s.busy())?;
    assert!(rt.find("access-default").is_none());
    let store = Store::at(dir.path())?;
    let id = rt.state.active.target.thread.context("thread")?;
    assert_eq!(store.thread_reach(id)?, Reach::Sudo);
    Ok(())
}

#[test]
fn sudo_access_asks_for_the_password_only_while_there_is_none() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut rt = studio(&dir)?;
    click(&mut rt, "pane-1/access")?;
    for (reach, saved, asked) in [
        (Reach::Computer, false, false),
        (Reach::Sudo, false, true),
        (Reach::Sudo, true, false),
    ] {
        rt.update(|s, tx| {
            s.data.reach = reach;
            for history in s.data.histories.values_mut() {
                history.reach = reach;
            }
            s.data.password = saved;
            tx.settle();
        });
        rt.frame(0.);
        assert_eq!(rt.find("sudo-password").is_some(), asked, "{reach:?}");
    }
    Ok(())
}

/// A thread whose agent does nothing but wait.
fn running(dir: &tempfile::TempDir) -> Result<(Runtime<Studio>, i64)> {
    drop(open(dir, (1420., 900.))?);
    std::fs::write(
        dir.path().join("providers.json"),
        r#"[{"name":"Echo","command":"sleep","args":["60"]}]"#,
    )?;
    let store = Store::at(dir.path())?;
    let id = store.thread(1, "Echo", None)?;
    let mut rt = studio(dir)?;
    let target = omarchycode::Target {
        thread: Some(id),
        ..omarchycode::Target::blank(1)
    };
    rt.update(|s, tx| s.act(crate::Action::Select(target), tx));
    click(&mut rt, "pane-1/prompt")?;
    rt.paste("Wait");
    click(&mut rt, "pane-1/send")?;
    wait_until(&mut rt, |s| {
        s.jobs.contains_key(&id) && s.thread(id).is_some_and(|t| t.status == "running")
    })?;
    Ok((rt, id))
}

#[test]
fn each_question_offers_the_answers_it_has() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut rt, id) = running(&dir)?;
    for (wants, once, always) in [
        (Wants::Tool, true, false),
        (Wants::Password, false, false),
        (Wants::Sudo, true, true),
    ] {
        let request = Permission {
            what: "sudo pacman -Syu".into(),
            ticket: format!("test-{wants:?}"),
            wants,
        };
        rt.update(|s, tx| {
            s.options.now.notify = true;
            s.effects.away = true;
            let sent = s.effects.sent.len();
            s.permission_changed(id, Some(request.clone()));
            s.permission_changed(id, Some(request));
            assert_eq!(s.effects.sent.len(), sent.saturating_add(1));
            tx.settle();
        });
        rt.frame(0.);
        let has = |end: &str| rt.find(&format!("decision-{id}-{end}")).is_some();
        assert_eq!(
            (has("false"), has("true"), has("always")),
            (true, once, always)
        );
        let field = rt.find("sudo-password").is_some();
        assert_eq!(field, wants == Wants::Password);
    }
    let db = rusqlite::Connection::open(dir.path().join("state.db"))?;
    db.execute(
        "INSERT INTO bs_permissions(thread,ticket,what) VALUES(?,'test-Sudo','id')",
        [id],
    )?;
    db.execute(
        "INSERT INTO sudo_questions(ticket,pid,kind) VALUES('test-Sudo',?,1)",
        [std::process::id()],
    )?;
    click(&mut rt, &format!("decision-{id}-always"))?;
    let store = Store::at(dir.path())?;
    wait_until(&mut rt, |_| {
        store.thread_reach(id).is_ok_and(|r| r == Reach::Sudo)
    })?;
    rt.update(|s, _| s.jobs.values().for_each(crate::worker::Job::stop));
    wait_until(&mut rt, |s| s.jobs.is_empty())
}

fn review_request() -> serde_json::Value {
    let directory =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/variants/cozycode/coffee");
    let choices: Vec<_> = [
        ("Doppio", "Chunky serif and a terminal mug"),
        ("Honey", "Handwritten script and a heart"),
        ("Siesta", "Rounded letters and sleepy eyes"),
    ]
    .into_iter()
    .map(|(label, description)| {
        serde_json::json!({
            "label":label,"description":description,
            "media":directory.join(format!("{}.png",label.to_lowercase()))
        })
    })
    .collect();
    serde_json::json!({"id":12,"method":"tools/call","params":{"name":"ask_user",
        "arguments":{"question":"Which coffee logos should we keep?","multiple":true,"options":choices}}})
}

fn choose(rt: &mut Runtime<Studio>, id: i64) -> Result<()> {
    wait_until(rt, |s| {
        s.jobs.get(&id).is_some_and(|j| j.permission.is_some())
    })?;
    let ticket = rt
        .state
        .jobs
        .get(&id)
        .and_then(|j| j.permission.as_ref())
        .context("pending")?
        .ticket
        .clone();
    wait_until(rt, |s| {
        s.jobs
            .get(&id)
            .and_then(|j| j.permission.as_ref())
            .and_then(Permission::question)
            .is_some_and(|q| {
                q.options.iter().all(|o| {
                    o.media
                        .as_ref()
                        .is_some_and(|p| s.pictures.preview(std::path::Path::new(p)).is_some())
                })
            })
    })?;
    click(rt, &format!("pick-{ticket}-0"))?;
    let mut draw = crate::check::capture_review();
    draw(rt, "choices")?;
    click(rt, &format!("preview-{ticket}-0"))?;
    click(rt, "picture-plus")?;
    assert!(rt.find("picture-stage-0-1.5").is_some());
    click(rt, "picture-next")?;
    assert!(rt.find("picture-stage-1-1").is_some());
    click(rt, "gallery-select")?;
    draw(rt, "gallery")?;
    click(rt, "picture-close")?;
    click(rt, &format!("answer-{ticket}"))?;
    rt.paste("Keep both colors");
    click(rt, &format!("send-{ticket}"))?;
    wait_until(rt, |s| {
        s.data
            .histories
            .get(&id)
            .is_some_and(|h| !h.decisions.is_empty())
    })?;
    wait_until(rt, |s| {
        s.jobs.get(&id).is_some_and(|j| j.permission.is_none())
    })?;
    draw(rt, "summary")?;
    click(rt, &format!("review-{ticket}"))?;
    draw(rt, "answered")?;
    assert!(rt.find(&format!("preview-{ticket}-2")).is_some());
    assert!(rt.find(&format!("pick-{ticket}-2")).is_none());
    Ok(())
}

#[test]
fn interactive_question_round_trip() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut rt, id) = running(&dir)?;
    let store = Store::at(dir.path())?;
    let worker = store.clone();
    let waiting = std::thread::spawn(move || {
        omarchycode::mcp::Server::new(&worker, Some(id)).answer(&review_request())
    });
    let result = choose(&mut rt, id);
    rt.update(|s, _| s.jobs.values().for_each(crate::worker::Job::stop));
    wait_until(&mut rt, |s| s.jobs.is_empty())?;
    let response = waiting
        .join()
        .map_err(|_| anyhow::anyhow!("server stopped"))?
        .context("answer")?;
    result?;
    let raw = response
        .pointer("/result/content/0/text")
        .and_then(serde_json::Value::as_str)
        .context("text")?;
    assert!(raw.contains(r#""selected":["Doppio","Honey"]"#), "{raw}");
    let history = Store::at(dir.path())?.decisions(id)?;
    assert_eq!(history.len(), 1);
    let (_, _, record) = history.first().context("record")?;
    assert_eq!(record.answer.text, "Keep both colors");
    assert_eq!(record.labels(), ["Doppio", "Honey"]);
    Ok(())
}

#[test]
fn skip_and_deny_return_distinct_results() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut rt, id) = running(&dir)?;
    let store = Store::at(dir.path())?;
    for approval in [false, true] {
        let worker = store.clone();
        let waiting = std::thread::spawn(move || {
            let request = serde_json::json!({"id":13,"method":"tools/call","params":{"name":"ask_user",
                "arguments":{"question":"Continue with the selected files?","approval":approval}}});
            omarchycode::mcp::Server::new(&worker, Some(id)).answer(&request)
        });
        wait_until(&mut rt, |s| s.waiting_on(id).is_some())?;
        let key = rt.state.waiting_on(id).context("pending")?.ticket.clone();
        if approval {
            click(&mut rt, &format!("decision-{id}-false"))?;
        } else {
            click(&mut rt, &format!("skip-{key}"))?;
        }
        wait_until(&mut rt, |s| s.waiting_on(id).is_none())?;
        let response = waiting
            .join()
            .map_err(|_| anyhow::anyhow!("server stopped"))?
            .context("response")?;
        let raw = response
            .pointer("/result/content/0/text")
            .and_then(serde_json::Value::as_str)
            .context("text")?;
        let expected = if approval {
            r#""approved":false"#
        } else {
            r#""skipped":true"#
        };
        assert!(raw.contains(expected), "{raw}");
    }
    rt.update(|s, _| s.jobs.values().for_each(crate::worker::Job::stop));
    wait_until(&mut rt, |s| s.jobs.is_empty())?;
    let saved = store.decisions(id)?;
    assert_eq!(saved.len(), 2);
    assert!(saved.first().context("skipped")?.2.answer.skipped);
    assert_eq!(saved.last().context("denied")?.2.answer.text, "Denied");
    Ok(())
}
