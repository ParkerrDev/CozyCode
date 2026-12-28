//! Claude owns both authentication and redemption. Older installations can
//! spend a reset immediately on launch, so review must never open the menu.
use super::{Duration, invalid, reset::offer};
use crate::{Profile, Result, Store, accounts::usage::banked, check, lock::Lock};
use pty_process::blocking::{Command, Pty};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    path::PathBuf,
    process::Child,
    time::Instant,
};

/// The only keys an embedded Claude reset menu accepts.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ResetKey {
    Up,
    Down,
    Choose,
}

/// A private interactive session. Closing the review also closes its child.
pub struct ClaudeMenu {
    child: Child,
    pty: Pty,
    parser: vt100::Parser,
    started: Instant,
    changed: Instant,
    screen: String,
    selected: Option<String>,
    _lock: Lock,
}

fn pinned(mut profile: Profile) -> Result<Profile> {
    if profile.home.is_none() {
        profile.home = std::env::var_os("CLAUDE_CONFIG_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
    }
    if profile.home.is_none() {
        let mut cmd = tokio::process::Command::new("omarchy-agent-account-home");
        cmd.arg("claude").current_dir("/");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        match runtime.block_on(crate::rpc::bounded(cmd, None, Duration::from_secs(4))) {
            Ok(home) if !home.trim().is_empty() => profile.home = Some(home.trim().into()),
            Ok(_) => (),
            Err(crate::Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(_) => return Err(invalid("Could not identify the active Claude account")),
        }
    }
    check(
        profile
            .home
            .as_ref()
            .is_none_or(|h| h.is_absolute() && h.is_dir()),
        "Claude account folder unavailable",
    )?;
    Ok(profile)
}

fn command(profile: &Profile) -> Result<std::process::Command> {
    let mut cmd = std::process::Command::new("claude");
    for key in [
        "CLAUDECODE",
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "CLAUDE_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR",
        "CLAUDE_CODE_OAUTH_TOKEN_FILE",
        "ANTHROPIC_BASE_URL",
    ] {
        cmd.env_remove(key);
    }
    cmd.envs(profile.account_variables()?)
        .env("OMARCHY_AGENT_CLAUDE_HOME", "")
        .env("DISABLE_AUTOUPDATER", "1")
        .env("CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION", "false")
        .current_dir(std::env::var_os("HOME").ok_or_else(|| invalid("Set HOME"))?);
    Ok(cmd)
}

fn identity(profile: &Profile) -> Result<Value> {
    let mut cmd = command(profile)?;
    cmd.args(["auth", "status", "--json"]);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let result = runtime
        .block_on(crate::rpc::bounded(
            cmd.into(),
            None,
            Duration::from_secs(15),
        ))
        .map_err(|_| invalid("Check your Claude sign-in before using a reset."))?;
    let status: Value = serde_json::from_str(&result)?;
    check(
        status.get("loggedIn") == Some(&Value::Bool(true))
            && status
                .get("email")
                .and_then(Value::as_str)
                .is_some_and(|email| {
                    email.contains('@')
                        && email.len() <= 160
                        && !email.chars().any(char::is_control)
                }),
        "Sign in to a Claude subscription first.",
    )?;
    Ok(json!([
        status.get("email"),
        status.get("orgId"),
        status.get("authMethod")
    ]))
}

impl Store {
    fn claude_offer(&self, name: &str, confirmation: Option<&str>) -> Result<(Profile, Value)> {
        let profile = pinned(self.reset_profile(name, "claude")?)?;
        let who = identity(&profile)?;
        let now = time::OffsetDateTime::now_utc().unix_timestamp();
        let saved = banked::read(&profile, now);
        let data = json!([who, saved]);
        let now = u64::try_from(now).map_err(|_| invalid("Check system time"))?;
        let (review, stamp) = offer(&profile, &data, confirmation, now);
        if let Some(proof) = confirmation {
            check(
                proof == review && now >= stamp && now.saturating_sub(stamp) <= 120,
                "Claude account or reset balance changed. Review again.",
            )?;
        }
        Ok((
            profile,
            json!({"provider":"Claude","outcome":"review","review":review,
            "account":who.get(0),"available":saved.as_ref().map(|s|s.0),
            "expires":saved.and_then(|s|s.1)}),
        ))
    }

    /// Check the signed-in identity and saved balance without invoking a reset.
    /// # Errors
    /// Returns an error if the selected login cannot be identified.
    pub fn review_claude_reset(&self, name: &str) -> Result<Value> {
        self.claude_offer(name, None).map(|(_, view)| view)
    }

    /// Start Claude's reset command only after explicit consent to spend one.
    /// # Errors
    /// Rejects stale reviews, concurrent requests and unavailable logins.
    pub fn start_claude_reset(&self, name: &str, proof: &str) -> Result<ClaudeMenu> {
        let file = std::fs::File::create(self.directory().join("claude-reset.lock"))?;
        let lock = Lock::acquire(file).map_err(|_| invalid("A Claude reset is already open"))?;
        let (profile, _) = self.claude_offer(name, Some(proof))?;
        let mut cmd = command(&profile)?;
        cmd.env("TERM", "xterm-256color").args([
            "--safe-mode",
            "--strict-mcp-config",
            "--tools",
            "",
            "--",
            "/limit-reset",
        ]);
        ClaudeMenu::open(cmd, lock)
    }
}

impl ClaudeMenu {
    fn open(cmd: std::process::Command, lock: Lock) -> Result<Self> {
        let unavailable = |_| invalid("Could not open Claude’s reset menu.");
        let (pty, pts) = pty_process::blocking::open().map_err(unavailable)?;
        pty.resize(pty_process::Size::new(24, 80))
            .map_err(unavailable)?;
        let child = Command::from(cmd).spawn(pts).map_err(unavailable)?;
        Ok(Self {
            child,
            pty,
            parser: vt100::Parser::default(),
            started: Instant::now(),
            changed: Instant::now(),
            screen: String::new(),
            selected: None,
            _lock: lock,
        })
    }

    /// Read the current screen without accepting anything or waiting for input.
    /// # Errors
    /// An interrupted or timed out menu has an unknown result.
    pub fn update(&mut self) -> Result<&str> {
        use rustix::event::{PollFd, PollFlags, Timespec, poll};
        check(
            self.started.elapsed() < Duration::from_secs(180),
            "Claude reset timed out. Check usage before retrying.",
        )?;
        let mut bytes = [0; 8192];
        for _ in 0..8 {
            let mut fds = [PollFd::new(&self.pty, PollFlags::IN)];
            if poll(&mut fds, Some(&Timespec::default())).map_err(std::io::Error::from)? == 0 {
                break;
            }
            let n = self.pty.read(&mut bytes).unwrap_or_default();
            check(
                n > 0,
                "Claude closed the menu. Check usage before retrying.",
            )?;
            self.parser
                .process(bytes.get(..n).ok_or_else(|| invalid("Invalid screen"))?);
            let screen = self.parser.screen().contents();
            if screen != self.screen {
                self.changed = Instant::now();
                self.screen = screen;
            }
        }
        Ok(&self.screen)
    }

    /// Accept only an explicit key on the same settled reset screen.
    /// # Errors
    /// Refuses stale or unrelated prompts.
    pub fn select(&mut self, screen: &str, key: ResetKey) -> Result<()> {
        check(
            self.update()? == screen
                && Self::interactive(screen)
                && self.selected.as_deref() != Some(screen)
                && self.changed.elapsed() >= Duration::from_millis(350),
            "Wait for Claude’s choices to settle.",
        )?;
        if key == ResetKey::Choose {
            self.selected = Some(screen.to_owned());
        }
        self.pty.write_all(match key {
            ResetKey::Up => b"\x1b[A",
            ResetKey::Down => b"\x1b[B",
            ResetKey::Choose => b"\r",
        })?;
        self.changed = Instant::now();
        Ok(())
    }

    #[must_use]
    pub fn interactive(screen: &str) -> bool {
        let words = screen.to_lowercase();
        words.contains("which reset do you want to use?")
            || (words.contains("yes, use my") && words.contains("reset") && words.contains("no"))
    }
}

impl Drop for ClaudeMenu {
    fn drop(&mut self) {
        let _stop = self.child.kill();
        let _done = self.child.wait();
    }
}

#[cfg(test)]
mod tests;
