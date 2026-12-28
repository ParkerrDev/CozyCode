//! Start the replacement before giving up the working window. The socket
//! carries readiness and permission to open, never a prompt or a session.
use anyhow::{Context, Result, bail, ensure};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::{
        fd::{AsFd, OwnedFd},
        unix::net::UnixStream,
    },
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};

pub(crate) fn install_lock(program: &Path) -> Result<std::fs::File> {
    let directory = program.parent().context("Missing program directory")?;
    let lock = if cfg!(target_os = "macos") && directory.ends_with("Tasto.app/Contents/MacOS") {
        let apps = directory
            .ancestors()
            .nth(3)
            .context("Missing Applications directory")?;
        std::fs::File::options()
            .create(true)
            .append(true)
            .open(apps.join(".boocode-install.lock"))?
    } else {
        std::fs::File::open(directory)?
    };
    lock.try_lock_shared()
        .context("Installation in progress. Retry when it finishes.")?;
    Ok(lock)
}

pub struct Prepared {
    _installation: std::fs::File,
    child: Child,
    socket: UnixStream,
    committed: bool,
}

impl Prepared {
    pub(super) fn start(program: &Path, slot: u8, home: &Path) -> Result<Self> {
        let installation = install_lock(program)?;
        let (socket, other) = UnixStream::pair()?;
        socket.set_read_timeout(Some(Duration::from_secs(12)))?;
        let mut cmd = Command::new(program);
        super::clean(&mut cmd);
        // Older binaries recognize the first flag and exit without a window.
        let child = cmd
            .args(["--check-ui", "--resume-window"])
            .arg(slot.to_string())
            .env("TASTO_HOME", home)
            .stdin(Stdio::from(OwnedFd::from(other)))
            .spawn()
            .context("Could not start the installed desktop")?;
        let pending = Self {
            _installation: installation,
            child,
            socket,
            committed: false,
        };
        let mut reply = String::new();
        BufReader::new(&pending.socket)
            .take(1024)
            .read_line(&mut reply)?;
        if reply != "ready\n" {
            ensure!(
                !reply.is_empty(),
                "The installed desktop did not confirm it could start."
            );
            bail!("{}", reply.trim());
        }
        Ok(pending)
    }

    pub(super) fn commit(mut self) {
        self.committed = self.socket.write_all(b"open\n").is_ok();
    }
}

impl Drop for Prepared {
    fn drop(&mut self) {
        if !self.committed {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// The replacement may open only after an explicit handoff and the old
/// process closing its end of the socket. A failed save cancels both.
pub(crate) fn receive() -> Result<()> {
    let mut channel = UnixStream::from(std::io::stdin().as_fd().try_clone_to_owned()?);
    if let Err(error) = check_resume() {
        writeln!(channel, "{error}")?;
        return Err(error);
    }
    channel.write_all(b"ready\n")?;
    let mut decision = Vec::new();
    channel.take(6).read_to_end(&mut decision)?;
    ensure!(decision == b"open\n", "Restart cancelled");
    Ok(())
}

fn check_resume() -> Result<()> {
    omarchycode::Store::check_update()?;
    let slot = std::env::args()
        .nth(3)
        .context("Missing session slot")?
        .parse::<u8>()?;
    ensure!((1..=16).contains(&slot), "Invalid session slot");
    let folder = std::env::var_os("TASTO_HOME").context("Missing workspace")?;
    crate::session::check_saved(&Path::new(&folder).join(format!("desktop-{slot}.json")))
}
