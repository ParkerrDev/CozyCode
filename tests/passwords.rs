//! Exercise the actual Linux executable with no installed password commands.
#![cfg(target_os = "linux")]
use anyhow::Context as _;
use serde_json::{Value, json};
use std::io::Write as _;
use std::process::{Command, Stdio};

fn ask(args: &[&str], request: &Value) -> anyhow::Result<Value> {
    let dir = tempfile::tempdir()?;
    let mut child = Command::new(env!("CARGO_BIN_EXE_omarchycode"))
        .args(args)
        .env_clear()
        .env("HOME", dir.path())
        .env("OMARCHYCODE_THREAD", "12")
        .env("DBUS_SESSION_BUS_ADDRESS", "disabled:")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    writeln!(child.stdin.take().context("missing input")?, "{request}")?;
    let answer = child.wait_with_output()?;
    anyhow::ensure!(answer.status.success(), "command failed");
    Ok(serde_json::from_slice(&answer.stdout)?)
}

#[test]
fn desktop_password_protocol_is_built_in() -> anyhow::Result<()> {
    let reply = ask(&["passwords", "app"], &json!({"op":"hello"}))?;
    assert_eq!(reply.pointer("/ok/protocol"), Some(&json!(1)));
    let denied = ask(&["passwords", "app"], &json!({"op":"list"}))?;
    assert!(denied.get("error").is_some());
    Ok(())
}

#[test]
fn old_servers_publish_nothing_and_refuse_stale_calls_in_a_thread() -> anyhow::Result<()> {
    for tool in ["passwords", "sudo"] {
        let args = [tool, "mcp"];
        let list = ask(&args, &json!({"id":1, "method":"tools/list"}))?;
        assert_eq!(list.pointer("/result/tools"), Some(&json!([])));
        let request = json!({"id":2,"method":"tools/call","params":{"name":"unknown"}});
        let denied = ask(&args, &request)?;
        assert_eq!(denied.pointer("/result/isError"), Some(&json!(true)));
        assert!(denied.to_string().contains("CozyCode tools"));
    }
    Ok(())
}
