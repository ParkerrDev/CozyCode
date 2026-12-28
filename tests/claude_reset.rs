//! The subprocess has a private PATH containing only the fake provider.
use anyhow::{Context, Result};
use omarchycode::Store;
use serde_json::json;
use std::{fs, os::unix::fs::PermissionsExt, process::Command, time::Duration};

const PROVIDER: &str = r#"#!/bin/sh
set -eu
test "$CLAUDE_CONFIG_DIR" = "$HOME/work"
test -z "${ANTHROPIC_API_KEY:-}"
if test "$*" = "auth status --json"; then
    read -r account < "$HOME/who"
    echo "{\"loggedIn\":true,\"email\":\"$account@example.org\",\"orgId\":\"fixture\"}"
    exit 0
fi
test "$*" = "--safe-mode --strict-mcp-config --tools  -- /limit-reset"
echo started >> "$HOME/calls"
echo "Which reset do you want to use?"
read -r key || exit 0
echo selected >> "$HOME/calls"
"#;

#[test]
fn claude_reset_is_bound_to_the_reviewed_login() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fs::create_dir(root.join("work"))?;
    let fake = root.join("claude");
    fs::write(&fake, PROVIDER)?;
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o700))?;
    let profiles = json!([
        {"name":"Team","command":"claude","home":root.join("work")},
        {"name":"Report","command":"claude","usage_account":"team"}
    ]);
    fs::write(root.join("providers.json"), profiles.to_string())?;
    let saved = json!({"cachedUsageUtilization":{"utilization":{"cedar_ember":{
        "eligible":true,"grants":[{"resets_left":2,"ends_at":"2099-01-01T00:00:00Z"}]
    }}}});
    fs::write(root.join("work/.claude.json"), saved.to_string())?;
    let result = Command::new(std::env::current_exe()?)
        .args(["--ignored", "--exact", "claude_reset_fixture"])
        .current_dir(root)
        .env_clear()
        .env("PATH", root)
        .env("HOME", root)
        .env("TMPDIR", root)
        .env("ANTHROPIC_API_KEY", "fake")
        .env("FIXTURE", root)
        .output()?;
    anyhow::ensure!(
        result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
        "{result:?}"
    );
    Ok(())
}

#[test]
#[ignore = "run only inside the isolated fake provider environment"]
fn claude_reset_fixture() -> Result<()> {
    let root = std::env::current_dir()?;
    anyhow::ensure!(std::env::var_os("FIXTURE").as_deref() == Some(root.as_os_str()));
    anyhow::ensure!(std::env::var_os("PATH").as_deref() == Some(root.as_os_str()));
    anyhow::ensure!(fs::read_to_string(root.join("claude"))? == PROVIDER);
    let store = Store::at(&root)?;
    let who = root.join("who");
    let log = root.join("calls");
    fs::write(&who, "one\n")?;
    assert!(store.review_claude_reset("Report").is_err());
    let offer = store.review_claude_reset("Team")?;
    let proof = offer
        .get("review")
        .and_then(serde_json::Value::as_str)
        .context("proof")?;
    assert_eq!(offer.get("available"), Some(&json!(2)));
    assert_eq!(offer.get("account"), Some(&json!("one@example.org")));
    assert!(store.start_claude_reset("Team", "bad").is_err());
    fs::write(&who, "two\n")?;
    assert!(store.start_claude_reset("Team", proof).is_err());
    assert!(!log.exists());
    fs::write(&who, "one\n")?;
    let mut menu = store.start_claude_reset("Team", proof)?;
    for _ in 0..200 {
        if !menu.update()?.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(omarchycode::ClaudeMenu::interactive(menu.update()?));
    assert!(store.start_claude_reset("Team", proof).is_err());
    drop(menu);
    assert_eq!(fs::read_to_string(log)?, "started\n");
    Ok(())
}
