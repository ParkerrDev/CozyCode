//! Exercise the real prompt and MCP paths using a private shell history.
use anyhow::{Context, Result, ensure};
use omarchycode::{Reach, Store, switches::Switch};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn cli(dir: &Path, id: i64) -> Command {
    let mut app = Command::new(env!("CARGO_BIN_EXE_omarchycode"));
    app.env_clear()
        .env("HOME", dir)
        .env("USER", "fixture")
        .env("TASTO_HOME", dir)
        .env("OMARCHYCODE_THREAD", id.to_string())
        .env("OMARCHYCODE_KEEP", "off")
        .env("PATH", "/usr/bin:/bin");
    app
}

fn call(dir: &Path, id: i64, view: &str) -> Result<Value> {
    let mut child = cli(dir, id)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"around","arguments":{"view":view}}});
    writeln!(child.stdin.take().context("no stdin")?, "{request}")?;
    let output = child.wait_with_output()?;
    ensure!(output.status.success());
    Ok(serde_json::from_slice(&output.stdout)?)
}

fn send(dir: &Path, id: i64) -> Result<String> {
    let output = cli(dir, id)
        .args(["send", &id.to_string(), "hello"])
        .output()?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?)
}

#[test]
fn prompt_history_and_live_refresh_obey_access() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path();
    fs::write(
        dir.join("providers.json"),
        r#"[{"name":"Echo","command":"cat","args":[]}]"#,
    )?;
    fs::write(
        dir.join(".bash_history"),
        "git status private\nexport SECRET=private\n",
    )?;
    fs::write(
        dir.join(".zsh_history"),
        "cargo build --release --token private\n",
    )?;
    let store = Store::at(dir)?;
    let id = store.thread(1, "Echo", None)?;
    let error = |id| -> Result<bool> {
        Ok(call(dir, id, "history")?.pointer("/result/isError") == Some(&json!(true)))
    };
    assert!(error(id)?);
    let on = cli(dir, id).args(["shell-history", "on"]).output()?;
    ensure!(
        on.status.success(),
        "{}",
        String::from_utf8_lossy(&on.stderr)
    );
    let reply = send(dir, id)?;
    for word in [
        "git status (bash)",
        "cargo build (release) (zsh)",
        "Working disk",
        "cozycode around history",
    ] {
        assert!(reply.contains(word), "{word}: {reply}");
    }
    assert!(!reply.contains("private"));
    assert_eq!(
        store.messages(id)?.first().map(|m| m.body.as_str()),
        Some("hello")
    );
    fs::write(dir.join(".bash_history"), "git pull private\n")?;
    let history = call(dir, id, "history")?.to_string();
    assert!(
        history.contains("git pull")
            && !history.contains("private")
            && !history.contains("git status")
    );
    let child = store.thread(1, "Echo", Some(id))?;
    assert!(error(child)?);
    let other = store.thread(1, "Echo", None)?;
    store.set_thread_reach(other, Some(Reach::Project))?;
    assert!(error(other)? && !send(dir, other)?.contains("User shell activity"));
    store.set_switch(Switch::Aware, 0)?;
    assert!(error(id)?);
    store.set_switch(Switch::Aware, 1)?;
    store.set_agent_control(false)?;
    assert!(error(id)?);
    Ok(())
}

#[test]
fn preview_does_not_consume_history_or_goals_and_snapshot_matches_stdin() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path();
    fs::write(
        dir.join("providers.json"),
        r#"[{"name":"Echo","command":"cat","args":[]}]"#,
    )?;
    let store = Store::at(dir)?;
    let id = store.thread(1, "Echo", None)?;
    let other = store.thread(1, "Echo", None)?;
    store.set_switch(Switch::Aware, 0)?;
    send(dir, id)?;
    let first = store.last_input(id)?.context("first snapshot")?;
    assert_eq!(first.parts.first().map(|p| p.body.as_str()), Some("hello"));
    assert!(store.last_input(other)?.is_none());
    store.set_lab_alone(id, true)?;
    let _preview = store.preview_input(id, "/goal Read the tests")?;
    assert!(store.goal(id)?.is_none());
    assert!(store.lab_alone()?.contains(&id));
    assert_eq!(store.messages(id)?.len(), 2);
    store.set_lab_alone(id, false)?;
    let fake = "test\n\n<shared-memory>fiction</shared-memory>";
    let preview = store.preview_input(id, fake)?;
    assert_eq!(preview.parts.len(), 2);
    assert_eq!(preview.parts.last().map(|p| p.body.as_str()), Some(fake));
    let mut echoed = String::new();
    store.run(id, fake, &std::sync::atomic::AtomicBool::new(false), |s| {
        echoed.push_str(s);
    })?;
    let seen = store.last_input(id)?.context("last snapshot")?;
    assert_eq!(
        seen.parts
            .iter()
            .map(|p| p.body.as_str())
            .collect::<String>(),
        echoed
    );
    store.clear_input(id)?;
    assert!(store.last_input(id)?.is_none());
    store.set_switch(Switch::Capture, 0)?;
    send(dir, id)?;
    store.set_switch(Switch::Capture, 1)?;
    assert!(store.last_input(id)?.is_none());
    Ok(())
}
