//! A new local turn may use a newer installed backend. The candidate has
//! no prompt until this exact process accepts our protocol and workspace.
//! Once a request is sent, only reconnect is allowed.
use anyhow::{Result, ensure};
use std::{
    io::{Read, Write},
    os::{
        fd::{AsFd, OwnedFd},
        unix::{fs::MetadataExt, net::UnixStream, process::CommandExt},
    },
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};

type Link = (UnixStream, Child);

// Bump when Start, Frame, the reconnect protocol or the meaning of a
// submission changes incompatibly. Never let a turn perform a new migration.
const WIRE: u32 = 1;

fn version() -> [u8; 8] {
    let schema = include_str!("../../../../src/schema.sql");
    let catalog = include_str!("../../../../src/catalog.sql");
    crate::prose::digest(&format!("{WIRE}:{schema}:{catalog}")).to_le_bytes()
}

pub(crate) fn accept() -> Result<()> {
    omarchycode::Store::check_update()?;
    let mut socket = UnixStream::from(std::io::stdin().as_fd().try_clone_to_owned()?);
    socket.write_all(&version())?;
    super::serve()
}

fn spawn(cmd: &mut Command) -> Result<Link> {
    let (socket, child) = UnixStream::pair()?;
    let process = cmd
        .process_group(0)
        .stdin(Stdio::from(OwnedFd::from(child)))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok((socket, process))
}

fn negotiate(path: &Path, home: &Path, expected: [u8; 8]) -> Result<Link> {
    let _lock = crate::update::handoff::install_lock(path)?;
    let meta = path.symlink_metadata()?;
    let owner = std::fs::metadata(home)?.uid();
    ensure!(
        meta.is_file() && meta.uid() == owner && meta.mode() & 0o022 == 0,
        "Untrusted worker"
    );
    let mut cmd = Command::new(path);
    cmd.env("TASTO_HOME", home);
    // A pre-protocol build knows the first argument and exits without a GUI.
    #[cfg(not(test))]
    cmd.args(["--check-workspace", "--prepare-turn"]);
    #[cfg(test)]
    cmd.args([
        "--exact",
        "worker::background::upgrade::tests::candidate",
        "--ignored",
    ]);
    let (mut socket, mut child) = spawn(&mut cmd)?;
    let mut version = [0; 8];
    let ready = socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .and_then(|()| socket.read_exact(&mut version))
        .is_ok();
    if ready && version == expected {
        return Ok((socket, child));
    }
    drop(socket);
    let _ = child.kill();
    let _ = child.wait();
    anyhow::bail!("Worker did not accept the current desktop protocol")
}

pub(super) fn connect(home: &Path) -> Result<Link> {
    if let Some(path) = crate::update::worker_candidate()
        && let Ok(link) = negotiate(&path, home, version())
    {
        return Ok(link);
    }
    spawn(&mut super::program()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::{
        Submission,
        background::{Start, send},
    };
    use omarchycode::Store;

    #[test]
    #[ignore = "private worker launched over stdin by the negotiation test"]
    fn candidate() -> Result<()> {
        accept()
    }

    #[test]
    fn a_new_backend_must_agree_before_receiving_a_single_request() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let home = dir.path();
        std::fs::write(
            home.join("providers.json"),
            r#"[{"name":"Echo","command":"cat","args":[]}]"#,
        )?;
        let store = Store::at(home)?;
        let id = store.thread(1, "Echo", None)?;
        let path = std::env::current_exe()?;
        let mut stale = version();
        stale.reverse();
        assert!(negotiate(&path, home, stale).is_err());
        assert!(store.messages(id)?.is_empty());
        let (mut socket, mut child) = negotiate(&path, home, version())?;
        assert!(store.messages(id)?.is_empty());
        let request = Start {
            home: home.to_owned(),
            id,
            slot: 1,
            target: Some(Box::new(store.delivery_target(id, "Echo")?)),
            input: Submission::message("exactly once".to_owned()),
        };
        send(&mut socket, &request)?;
        drop(socket);
        ensure!(child.wait()?.success());
        let saved = store.messages(id)?;
        ensure!(
            saved.len() == 2
                && saved
                    .last()
                    .is_some_and(|m| m.body.contains("exactly once"))
        );
        Ok(())
    }
}
