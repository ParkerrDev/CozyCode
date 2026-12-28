//! The machine as the scanners see it: which programs are installed, what a
//! read-only command prints, and where the system folders are. Tests hand the
//! scanners a fake one.

use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// The most a command's output is read, in bytes.
pub const MAX_OUTPUT: u64 = 4 * 1024 * 1024;
/// How long a scanner waits for a read-only command.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a maintenance task may take.
pub const TASK_TIMEOUT: Duration = Duration::from_secs(300);
/// The most folders on `PATH` that are looked in.
const MAX_PATH_DIRS: usize = 64;
const POLL: Duration = Duration::from_millis(20);

/// What a command did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Ran {
    /// Whether it exited with status 0.
    pub success: bool,
    /// What it printed on standard output, cut at [`MAX_OUTPUT`].
    pub stdout: String,
    /// What it printed on standard error, cut at [`MAX_OUTPUT`].
    pub stderr: String,
}

/// Programs, and running them.
pub trait Host: Send + Sync {
    /// Where `program` is, when it is installed.
    fn find(&self, program: &str) -> Option<PathBuf>;

    /// Runs `argv` without a shell, with standard input closed, and waits at
    /// most `timeout`.
    ///
    /// # Errors
    /// When the program is not installed, cannot be started or runs too long.
    fn run(&self, argv: &[&str], timeout: Duration) -> Result<Ran, String>;
}

/// The real machine, searching the folders on `PATH`.
#[derive(Debug, Clone)]
pub struct RealHost {
    path: Vec<PathBuf>,
}

impl RealHost {
    /// A host that looks in the folders of this `PATH` value.
    #[must_use]
    pub fn new(path: &std::ffi::OsStr) -> Self {
        Self {
            path: std::env::split_paths(path)
                .filter(|dir| dir.is_absolute())
                .take(MAX_PATH_DIRS)
                .collect(),
        }
    }

    /// A host that looks in the folders of this process's `PATH`.
    #[must_use]
    pub fn from_env() -> Self {
        Self::new(&std::env::var_os("PATH").unwrap_or_default())
    }
}

impl Host for RealHost {
    fn find(&self, program: &str) -> Option<PathBuf> {
        find_in(&self.path, program)
    }

    fn run(&self, argv: &[&str], timeout: Duration) -> Result<Ran, String> {
        let (program, rest) = argv.split_first().ok_or("nothing to run")?;
        let path = self
            .find(program)
            .ok_or_else(|| format!("{program} is not installed"))?;
        let mut command = Command::new(path);
        command.args(rest).env("LC_ALL", "C");
        run_bounded(&mut command, timeout)
    }
}

/// Where `program` is among `dirs`: a plain name only, never a path.
#[must_use]
pub fn find_in(dirs: &[PathBuf], program: &str) -> Option<PathBuf> {
    if program.is_empty() || program.contains('/') {
        return None;
    }
    dirs.iter()
        .take(MAX_PATH_DIRS)
        .map(|dir| dir.join(program))
        .find(|candidate| is_executable(candidate))
}

/// Whether `path` is a file anyone may run.
#[must_use]
pub fn is_executable(path: &Path) -> bool {
    std::fs::metadata(path)
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// Runs `command` with standard input closed, reading at most [`MAX_OUTPUT`]
/// of each of its outputs and stopping it after `timeout`.
///
/// # Errors
/// When it cannot be started, or runs too long.
pub fn run_bounded(command: &mut Command, timeout: Duration) -> Result<Ran, String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| error.to_string())?;
    let stdout = read_capped(child.stdout.take());
    let stderr = read_capped(child.stderr.take());
    let polls = timeout
        .as_millis()
        .checked_div(POLL.as_millis())
        .unwrap_or(0);
    let mut status = None;
    for _ in 0..=polls {
        match child.try_wait() {
            Ok(Some(done)) => {
                status = Some(done);
                break;
            }
            Ok(None) => std::thread::sleep(POLL),
            Err(error) => return Err(error.to_string()),
        }
    }
    let Some(status) = status else {
        // It ran too long. Stopping it fails only when it has just exited.
        child.kill().ok();
        child.wait().ok();
        return Err(format!("still running after {} s", timeout.as_secs()));
    };
    let text = |reader: std::thread::JoinHandle<Vec<u8>>| {
        String::from_utf8_lossy(&reader.join().unwrap_or_default()).into_owned()
    };
    Ok(Ran {
        success: status.success(),
        stdout: text(stdout),
        stderr: text(stderr),
    })
}

/// Reads a pipe on its own thread, keeping at most [`MAX_OUTPUT`] bytes.
/// Whatever is past the cap is read and dropped, so the program is never
/// stuck writing to a full pipe.
fn read_capped<R: Read + Send + 'static>(pipe: Option<R>) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut buffer = Vec::new();
        if let Some(mut pipe) = pipe {
            let read = (&mut pipe).take(MAX_OUTPUT).read_to_end(&mut buffer);
            let rest = std::io::copy(&mut pipe, &mut std::io::sink());
            if read.is_err() || rest.is_err() {
                buffer.clear();
            }
        }
        buffer
    })
}

/// The machine sweep scans: its programs, and where its system folders are.
pub struct System {
    /// Programs, and running them.
    pub host: Box<dyn Host>,
    /// Where systemd-coredump keeps crash dumps.
    pub coredump_dir: PathBuf,
    /// Folders whose children are mounted drives: `/run/media/<user>` and
    /// `/media`.
    pub mount_parents: Vec<PathBuf>,
    /// The person's user id, for the `.Trash-<uid>` folders on drives.
    pub uid: u32,
    /// Where Omarchy's package lists are, whose packages are never removed.
    pub package_lists: PathBuf,
}

impl System {
    /// The real machine.
    #[must_use]
    pub fn real() -> Self {
        let uid = rustix::process::getuid().as_raw();
        let user = std::env::var("USER").unwrap_or_default();
        let mut mount_parents = Vec::new();
        if !user.is_empty() && !user.contains('/') {
            mount_parents.push(Path::new("/run/media").join(user));
        }
        mount_parents.push(PathBuf::from("/media"));
        Self {
            host: Box::new(RealHost::from_env()),
            coredump_dir: PathBuf::from("/var/lib/systemd/coredump"),
            mount_parents,
            uid,
            package_lists: PathBuf::from(crate::root::OMARCHY_PACKAGE_LISTS),
        }
    }
}

impl std::fmt::Debug for System {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("System")
            .field("coredump_dir", &self.coredump_dir)
            .field("mount_parents", &self.mount_parents)
            .field("uid", &self.uid)
            .field("package_lists", &self.package_lists)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
pub mod fake {
    //! A host whose programs and outputs are written down beforehand.

    use super::{Host, Ran};
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::time::Duration;

    /// Programs that exist, and what each command line prints.
    #[derive(Debug, Default)]
    pub struct FakeHost {
        pub programs: Vec<&'static str>,
        pub outputs: BTreeMap<String, Ran>,
    }

    impl FakeHost {
        #[must_use]
        pub fn with(mut self, program: &'static str) -> Self {
            self.programs.push(program);
            self
        }

        #[must_use]
        pub fn prints(mut self, argv: &str, success: bool, stdout: &str) -> Self {
            self.outputs.insert(
                argv.to_owned(),
                Ran {
                    success,
                    stdout: stdout.to_owned(),
                    stderr: String::new(),
                },
            );
            self
        }
    }

    impl Host for FakeHost {
        fn find(&self, program: &str) -> Option<PathBuf> {
            self.programs
                .contains(&program)
                .then(|| PathBuf::from("/usr/bin").join(program))
        }

        fn run(&self, argv: &[&str], _timeout: Duration) -> Result<Ran, String> {
            self.outputs
                .get(&argv.join(" "))
                .cloned()
                .ok_or_else(|| format!("no output written for {}", argv.join(" ")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_found_only_by_a_plain_name_and_only_when_executable() {
        let dir = tempfile::tempdir().unwrap();
        let tool = dir.path().join("tool");
        std::fs::write(&tool, b"#!/bin/sh\n").unwrap();
        let dirs = vec![dir.path().to_path_buf()];
        assert_eq!(find_in(&dirs, "tool"), None);
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(find_in(&dirs, "tool"), Some(tool));
        assert_eq!(find_in(&dirs, "../tool"), None);
        assert_eq!(find_in(&dirs, ""), None);
    }

    #[test]
    fn a_bounded_run_reads_what_a_program_prints_and_stops_one_that_hangs() {
        let ran = run_bounded(
            Command::new("/bin/sh").args(["-c", "echo hello"]),
            Duration::from_secs(5),
        )
        .unwrap();
        assert!(ran.success);
        assert_eq!(ran.stdout, "hello\n");
        let slow = run_bounded(
            Command::new("/bin/sh").args(["-c", "sleep 5"]),
            Duration::from_millis(100),
        );
        assert!(slow.is_err());
    }
}
