//! A private home exercises the CLI, an ordinary provider, MCP and ActionShell.
use anyhow::{Context, Result, ensure};
use omarchycode::{Reach, Store};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn cli(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_omarchycode"));
    cmd.env_clear()
        .env("HOME", dir)
        .env("TASTO_HOME", dir)
        .env("PATH", "/usr/bin:/bin")
        .env("COZYCODE_REVIEW", "off");
    cmd
}

fn run(dir: &Path, args: &[&str]) -> Result<String> {
    let out = cli(dir).args(args).output()?;
    ensure!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8(out.stdout)?)
}

fn memory(dir: &Path, id: &str, changes: &str) -> Result<Value> {
    let mut process = cli(dir)
        .arg("mcp")
        .env("OMARCHYCODE_THREAD", id)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
        "params":{"name":"memory","arguments":{"changes":changes}}});
    writeln!(process.stdin.take().context("no input")?, "{request}")?;
    let out = process.wait_with_output()?;
    ensure!(out.status.success());
    Ok(serde_json::from_slice(&out.stdout)?)
}

#[test]
fn mcp_and_stateless_providers_share_the_shell_memory_only_when_enabled() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path();
    fs::write(
        dir.join("providers.json"),
        r#"[{"name":"Echo","command":"cat","args":[]}]"#,
    )?;
    let store = Store::at(dir)?;
    let thread = store.thread(1, "Echo", None)?;
    let id = thread.to_string();
    let send = || run(dir, &["send", &id, "A sample"]);
    let fact = "User prefers metric units.";
    let add = format!("add user {fact}");
    assert!(!send()?.contains("shared-memory"));
    run(dir, &["learning", "on"])?;
    let result = memory(dir, &id, &add)?;
    ensure!(result.to_string().contains(fact), "{result}");
    memory(dir, &id, &add)?;
    let events = store.story(thread)?;
    assert_eq!(events.len(), 1);
    let shell =
        actionshellengine::memory::Store::at(&dir.join(".local/share/actionshell/memories"));
    assert_eq!(
        shell.entries(actionshellengine::memory::Target::User),
        [fact]
    );
    let other = store.thread(1, "Echo", None)?;
    let ask = || run(dir, &["send", &other.to_string(), "A second sample"]);
    assert!(ask()?.contains(fact));
    store.set_thread_reach(thread, Some(Reach::Project))?;
    assert!(!send()?.contains(fact));
    assert!(!memory(dir, &id, "")?.to_string().contains(fact));
    run(dir, &["learning", "off"])?;
    let fresh = store.thread(1, "Echo", None)?;
    assert!(!run(dir, &["send", &fresh.to_string(), "A third sample"])?.contains(fact));
    Ok(())
}
