use super::{ClaudeMenu, Lock, ResetKey};
use anyhow::{Context, Result};
use rustix::process::{Pid, WaitOptions, waitpid};
use std::{io::Write, process::Command, thread, time::Duration};
use tempfile::NamedTempFile;

const FIRST: &str = "Which reset do you want to use?\n> Full reset\n  Weekly reset";
const SECOND: &str = "Which reset do you want to use?\n  Full reset\n> Weekly reset";
const CONFIRM: &str = "Use a full reset?\n> Yes, use my full reset\n  No, keep it";
const OTHER: &str = "Trust this folder?\n> Yes\n  No";
const DONE: &str = "Reset used";

// A marker ends each batch of keys. The fake terminal refuses to advance
// if even one extra byte arrived, including on screens that expect no keys.
const FAKE: &str = r"
import os, signal, sys, tty
tty.setraw(0)
signal.alarm(30)
_, first, second, confirm, other, done = sys.argv
def step(screen, keys):
    os.write(1, b'\x1b[2J\x1b[H' + screen.encode().replace(b'\n', b'\r\n'))
    expected = keys + b'!'
    if sys.stdin.buffer.read(len(expected)) != expected:
        sys.exit(1)
step(other, b'')
step(first, b'\x1b[B')
step(second, b'\x1b[A')
step(first, b'\r')
step(confirm, b'\r')
step(done, b'')
";

fn open(file: &NamedTempFile) -> Result<ClaudeMenu> {
    let mut cmd = Command::new("/usr/bin/python3");
    cmd.env_clear()
        .current_dir("/")
        .args(["-I", "-S", "-c", FAKE, FIRST, SECOND, CONFIRM, OTHER, DONE]);
    Ok(ClaudeMenu::open(cmd, Lock::acquire(file.reopen()?)?)?)
}

fn settle(menu: &mut ClaudeMenu, screen: &str) -> Result<()> {
    for _ in 0..500 {
        if menu.update()? == screen {
            menu.changed = menu
                .changed
                .checked_sub(Duration::from_secs(1))
                .context("clock")?;
            return Ok(());
        }
        thread::sleep(Duration::from_millis(10));
    }
    anyhow::bail!("Expected {screen:?}, got {:?}", menu.update()?)
}

fn advance(menu: &mut ClaudeMenu, next: &str) -> Result<()> {
    menu.pty.write_all(b"!")?;
    settle(menu, next)
}

#[test]
fn only_the_current_reset_prompt_receives_a_single_selection() -> Result<()> {
    let file = NamedTempFile::new()?;
    let mut menu = open(&file)?;
    settle(&mut menu, OTHER)?;
    for key in [ResetKey::Down, ResetKey::Up, ResetKey::Choose] {
        assert!(menu.select(OTHER, key).is_err());
    }
    advance(&mut menu, FIRST)?;
    menu.select(FIRST, ResetKey::Down)?;
    assert!(menu.select(FIRST, ResetKey::Down).is_err());
    advance(&mut menu, SECOND)?;
    assert!(menu.select(FIRST, ResetKey::Choose).is_err());
    menu.select(SECOND, ResetKey::Up)?;
    advance(&mut menu, FIRST)?;
    menu.select(FIRST, ResetKey::Choose)?;
    advance(&mut menu, CONFIRM)?;
    assert!(menu.select(FIRST, ResetKey::Choose).is_err());
    menu.select(CONFIRM, ResetKey::Choose)?;
    assert!(menu.select(CONFIRM, ResetKey::Choose).is_err());
    advance(&mut menu, DONE)?;
    assert!(!ClaudeMenu::interactive(DONE));
    Ok(())
}

#[test]
fn closing_a_menu_reaps_the_child_and_releases_the_account_lock() -> Result<()> {
    let file = NamedTempFile::new()?;
    let mut menu = open(&file)?;
    settle(&mut menu, OTHER)?;
    let pid = Pid::from_child(&menu.child);
    assert!(menu.child.try_wait()?.is_none());
    assert!(matches!(
        Lock::acquire(file.reopen()?),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    drop(menu);
    assert!(matches!(
        waitpid(Some(pid), WaitOptions::NOHANG),
        Err(rustix::io::Errno::CHILD)
    ));
    drop(Lock::acquire(file.reopen()?)?);
    Ok(())
}
