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
            stream_context: true,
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

    #[test]
    fn rejoining_a_worker_drops_an_answered_ticket_and_restores_the_context() -> Result<()> {
        use super::super::{Broadcast, Frame, Live, Update};
        use std::io::{BufRead, BufReader};
        let dir = tempfile::tempdir()?;
        let store = Store::at(dir.path())?;
        let id = store.thread(1, "Codex", None)?;
        let db = rusqlite::Connection::open(dir.path().join("state.db"))?;
        db.execute("INSERT INTO live_turns(thread) VALUES(?)", [id])?;
        db.execute(
            "INSERT INTO bs_permissions(thread,what) VALUES(?,'check')",
            [id],
        )?;
        let mut broadcast = Broadcast {
            socket: None,
            live: Live::new(),
            permission: store.permission(id)?,
        };
        broadcast.live.apply(Update::Context(41_000));
        broadcast.live.apply(Update::Window(128_000));
        let (mut sender, receiver) = UnixStream::pair()?;
        broadcast.replay(&mut sender, &Submission::message("hello".into()))?;
        drop(sender);
        let mut lines = BufReader::new(receiver).lines();
        let mut receive = || -> Result<Frame> {
            let line = lines
                .next()
                .ok_or_else(|| anyhow::anyhow!("Missing frame"))??;
            Ok(serde_json::from_str(&line)?)
        };
        let mut joined = receive()?;
        joined.check_ticket(&store, id);
        let Frame::Joined {
            permission: Some(ref shown),
            ..
        } = joined
        else {
            anyhow::bail!("No live ticket");
        };
        store.decide(id, &shown.ticket, false)?;
        joined.check_ticket(&store, id);
        ensure!(matches!(
            joined,
            Frame::Joined {
                permission: None,
                ..
            }
        ));
        ensure!(matches!(receive()?, Frame::Stream(Update::Window(128_000))));
        ensure!(matches!(receive()?, Frame::Stream(Update::Context(41_000))));
        Ok(())
    }

    // Exercise the same process boundary as a real desktop. Pass a packaged
    // executable to repeat this test after an installation.
    fn fixture(home: &Path) -> Result<Link> {
        use std::os::unix::fs::PermissionsExt;
        let stub = home.join("codex");
        let body = include_str!("../../../../tests/connector_approvals.py");
        std::fs::write(&stub, format!("#!/usr/bin/env python3\n{body}"))?;
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o700))?;
        std::fs::write(home.join("sudo-fixture"), "")?;
        let mut cmd = if let Some(path) = std::env::var_os("COZYCODE_TEST_WORKER") {
            let mut cmd = Command::new(path);
            cmd.arg("--agent-turn");
            cmd
        } else {
            super::super::program()?
        };
        let paths = [home, Path::new("/usr/bin"), Path::new("/bin")];
        cmd.env_clear()
            .env("HOME", home)
            .env("PATH", std::env::join_paths(paths)?)
            .env("OMARCHYCODE_KEEP", "off")
            .env("TASTO_HOME", home)
            .env("TMPDIR", home);
        spawn(&mut cmd)
    }

    #[test]
    fn sudo_worker_handles_connector_requests_without_sending_an_approval_card() -> Result<()> {
        use super::super::Frame;
        use std::io::{BufRead, BufReader};
        let dir = tempfile::tempdir()?;
        let home = dir.path();
        let store = Store::at(home)?;
        let id = store.thread(1, "Codex", None)?;
        store.set_thread_reach(id, Some(omarchycode::Reach::Sudo))?;
        let request = Start {
            home: home.to_owned(),
            stream_context: false,
            id,
            slot: 1,
            target: Some(Box::new(store.delivery_target(id, "Codex")?)),
            input: Submission::message("Check the connectors".to_owned()),
        };
        let (mut socket, mut child) = fixture(home)?;
        let result = (|| -> Result<()> {
            socket.set_read_timeout(Some(Duration::from_secs(12)))?;
            send(&mut socket, &request)?;
            for line in BufReader::new(socket).lines().take(100) {
                match serde_json::from_str::<Frame>(&line?)? {
                    Frame::Ask(Some(_)) => anyhow::bail!("Unexpected approval in a Sudo thread"),
                    Frame::Done(Some(error)) => anyhow::bail!(error),
                    Frame::Done(None) => return Ok(()),
                    _ => (),
                }
            }
            anyhow::bail!("Incomplete worker reply")
        })();
        if result.is_err() {
            if let Some(turn) = store.inspect(id)?.turn {
                let _stop = store.stop_turn(id, &turn, omarchycode::Origin::Local);
            }
            let _kill = child.kill();
        }
        let status = child.wait()?;
        result?;
        ensure!(status.success() && store.permission(id)?.is_none());
        ensure!(store.decisions(id)?.is_empty());
        ensure!(
            store
                .messages(id)?
                .last()
                .is_some_and(|m| m.body == "Decisions received")
        );
        Ok(())
    }
}
