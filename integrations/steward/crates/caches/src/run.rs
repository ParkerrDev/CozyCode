//! Running a program without a shell, with a time limit and a cap on what it
//! may print.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

/// The most bytes read from one stream of one program.
const MAX_OUTPUT: u64 = 16 * 1024 * 1024;
/// How often a running program is looked at.
const POLL: Duration = Duration::from_millis(10);

/// What a program printed and how it ended.
#[derive(Debug, Clone, Default)]
pub(crate) struct Output {
    /// The exit code, or `None` when a signal ended it.
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Output {
    pub(crate) fn success(&self) -> bool {
        self.code == Some(0)
    }

    pub(crate) fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    /// The last line of standard error, for a reason.
    pub(crate) fn last_error_line(&self) -> String {
        last_line(&String::from_utf8_lossy(&self.stderr))
    }
}

/// Why a program did not run to its end.
#[derive(Debug, thiserror::Error)]
pub(crate) enum RunError {
    #[error("no program to run")]
    Empty,
    #[error("{0} could not start: {1}")]
    Spawn(String, std::io::Error),
    #[error("{0} did not finish in {1} seconds")]
    Timeout(String, u64),
    #[error("{0}: {1}")]
    Wait(String, std::io::Error),
}

/// A program to run.
pub(crate) struct Program<'a> {
    pub argv: &'a [String],
    pub dir: &'a Path,
    pub env: &'a [(String, String)],
    pub env_remove: &'a [&'a str],
    pub stdin: Option<Vec<u8>>,
    pub timeout: Duration,
}

impl<'a> Program<'a> {
    /// `argv` in `dir`, with nothing added to the environment.
    pub(crate) fn new(argv: &'a [String], dir: &'a Path, timeout: Duration) -> Self {
        Self {
            argv,
            dir,
            env: &[],
            env_remove: &[],
            stdin: None,
            timeout,
        }
    }
}

/// Runs a program to its end, or kills it at its time limit.
pub(crate) fn run(program: Program<'_>) -> Result<Output, RunError> {
    let (first, rest) = program.argv.split_first().ok_or(RunError::Empty)?;
    let mut command = Command::new(first);
    command
        .args(rest)
        .current_dir(program.dir)
        .stdin(if program.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for name in program.env_remove {
        command.env_remove(name);
    }
    for (name, value) in program.env {
        command.env(name, value);
    }
    let mut child = command
        .spawn()
        .map_err(|error| RunError::Spawn(first.clone(), error))?;
    if let (Some(mut input), Some(bytes)) = (child.stdin.take(), program.stdin) {
        std::thread::spawn(move || input.write_all(&bytes));
    }
    let stdout = child.stdout.take().map(reader);
    let stderr = child.stderr.take().map(reader);
    let polls = program
        .timeout
        .as_millis()
        .checked_div(POLL.as_millis())
        .unwrap_or(1)
        .max(1);
    let mut status = None;
    for _ in 0..polls {
        match child.try_wait() {
            Ok(Some(done)) => {
                status = Some(done);
                break;
            }
            Ok(None) => std::thread::sleep(POLL),
            Err(error) => return Err(RunError::Wait(first.clone(), error)),
        }
    }
    let Some(status) = status else {
        // Best effort: the program may have ended between the last look and now.
        let _killed = child.kill();
        let _reaped = child.wait();
        return Err(RunError::Timeout(first.clone(), program.timeout.as_secs()));
    };
    Ok(Output {
        code: status.code(),
        stdout: stdout.map(join).unwrap_or_default(),
        stderr: stderr.map(join).unwrap_or_default(),
    })
}

type Reader = std::thread::JoinHandle<Vec<u8>>;

fn reader(stream: impl Read + Send + 'static) -> Reader {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        // A read error leaves what was read so far, which is all there is.
        let _read = stream.take(MAX_OUTPUT).read_to_end(&mut bytes);
        bytes
    })
}

fn join(handle: Reader) -> Vec<u8> {
    handle.join().unwrap_or_default()
}

/// The last non-empty line of `text`, trimmed.
pub(crate) fn last_line(text: &str) -> String {
    text.trim()
        .lines()
        .next_back()
        .unwrap_or_default()
        .trim()
        .to_owned()
}

/// Finds `name` on `PATH`, passing over mise's shims, which cannot run a tool
/// mise does not activate.
pub(crate) fn find_on_path(
    name: &str,
    path: Option<&std::ffi::OsStr>,
) -> Option<std::path::PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let path = path?;
    std::env::split_paths(path).take(256).find_map(|dir| {
        let shims = dir.file_name().is_some_and(|base| base == "shims")
            && dir
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|parent| parent == "mise");
        if shims || !dir.is_absolute() {
            return None;
        }
        let candidate = dir.join(name);
        let meta = std::fs::metadata(&candidate).ok()?;
        (meta.is_file() && meta.permissions().mode() & 0o111 != 0).then_some(candidate)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    #[test]
    fn a_program_runs_and_its_output_comes_back() {
        let words = argv(&["sh", "-c", "echo out; echo err >&2; exit 3"]);
        let output = run(Program::new(
            &words,
            Path::new("/"),
            Duration::from_secs(10),
        ))
        .unwrap();
        assert_eq!(output.code, Some(3));
        assert_eq!(output.stdout_text(), "out\n");
        assert_eq!(output.last_error_line(), "err");
    }

    #[test]
    fn a_slow_program_is_stopped() {
        let words = argv(&["sleep", "5"]);
        let error = run(Program::new(
            &words,
            Path::new("/"),
            Duration::from_millis(50),
        ));
        assert!(matches!(error, Err(RunError::Timeout(..))));
    }

    #[test]
    fn standard_input_reaches_the_program() {
        let words = argv(&["cat"]);
        let mut program = Program::new(&words, Path::new("/"), Duration::from_secs(10));
        program.stdin = Some(b"hello".to_vec());
        assert_eq!(run(program).unwrap().stdout, b"hello");
    }

    #[test]
    fn mise_shims_are_passed_over() {
        let dir = tempfile::tempdir().unwrap();
        let shims = dir.path().join("mise/shims");
        std::fs::create_dir_all(&shims).unwrap();
        let tool = shims.join("tool");
        std::fs::write(&tool, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&tool, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let path = std::env::join_paths([&shims]).unwrap();
        assert_eq!(find_on_path("tool", Some(&path)), None);
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::copy(&tool, bin.join("tool")).unwrap();
        let path = std::env::join_paths([&shims, &bin]).unwrap();
        assert_eq!(find_on_path("tool", Some(&path)), Some(bin.join("tool")));
    }
}
