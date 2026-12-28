//! Desktop notifications, for the one thing the daemon says out loud: that a
//! daily limit was passed.

use std::ffi::OsString;
use std::process::{Command, Stdio};
use std::sync::Mutex;

/// Somewhere to send a notification.
pub trait Notifier: Send + Sync {
    /// Show `title` and `body` to the person.
    ///
    /// # Errors
    ///
    /// When the notification could not be sent, with what went wrong.
    fn notify(&self, title: &str, body: &str) -> Result<(), String>;
}

/// Sends notifications with `notify-send`.
#[derive(Clone, Debug)]
pub struct NotifySend {
    program: OsString,
}

impl NotifySend {
    /// A notifier that runs the `notify-send` found on the path.
    #[must_use]
    pub fn new() -> Self {
        Self::with_program("notify-send")
    }

    /// A notifier that runs `program` in place of `notify-send`.
    #[must_use]
    pub fn with_program(program: impl Into<OsString>) -> Self {
        Self {
            program: program.into(),
        }
    }
}

impl Default for NotifySend {
    fn default() -> Self {
        Self::new()
    }
}

impl Notifier for NotifySend {
    fn notify(&self, title: &str, body: &str) -> Result<(), String> {
        let mut child = Command::new(&self.program)
            .args(["--app-name=steward", "--urgency=normal", "--"])
            .args([title, body])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|why| format!("cannot run notify-send: {why}"))?;
        // Left to finish on its own, but waited for, so it is not left a zombie.
        std::thread::spawn(move || child.wait().ok());
        Ok(())
    }
}

impl<T: Notifier + ?Sized> Notifier for std::sync::Arc<T> {
    fn notify(&self, title: &str, body: &str) -> Result<(), String> {
        (**self).notify(title, body)
    }
}

/// A notifier that keeps what it is sent, for tests.
#[derive(Debug, Default)]
pub struct Recorded {
    sent: Mutex<Vec<(String, String)>>,
}

impl Recorded {
    /// Everything sent so far, as (title, body).
    #[must_use]
    pub fn sent(&self) -> Vec<(String, String)> {
        self.sent
            .lock()
            .map(|sent| sent.clone())
            .unwrap_or_default()
    }
}

impl Notifier for Recorded {
    fn notify(&self, title: &str, body: &str) -> Result<(), String> {
        if let Ok(mut sent) = self.sent.lock() {
            sent.push((title.to_string(), body.to_string()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recording_notifier_keeps_what_it_is_sent() {
        let recorded = Recorded::default();
        recorded.notify("a", "b").unwrap();
        assert_eq!(recorded.sent(), vec![("a".to_string(), "b".to_string())]);
    }

    #[test]
    fn notify_send_is_given_the_text_as_arguments_and_never_as_options() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("args");
        let program = dir.path().join("fake-notify-send");
        std::fs::write(
            &program,
            format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n", out.display()),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        NotifySend::with_program(&program)
            .notify("--evil", "a body\nwith lines")
            .unwrap();
        let mut seen = String::new();
        for _ in 0..200 {
            seen = std::fs::read_to_string(&out).unwrap_or_default();
            if seen.contains("with lines") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(
            seen,
            "--app-name=steward\n--urgency=normal\n--\n--evil\na body\nwith lines\n"
        );
    }

    #[test]
    fn a_missing_program_is_an_error_not_a_panic() {
        let error = NotifySend::with_program("steward-no-such-program-xyz")
            .notify("a", "b")
            .unwrap_err();
        assert!(error.starts_with("cannot run notify-send"), "{error}");
    }
}
