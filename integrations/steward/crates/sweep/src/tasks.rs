//! Running a maintenance task as the person. The root tasks are root verbs
//! of the same name, run through [`crate::root::run_root`].

use crate::catalog::task_info;
use crate::host::{Host, TASK_TIMEOUT};
use reclaim::Context;
use serde::Serialize;

/// What a task did: the same shape as a root verb's outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TaskOutcome {
    /// The task's id.
    pub verb: String,
    /// Whether it succeeded.
    pub ok: bool,
    /// What went wrong, or what it said.
    pub message: String,
}

/// The program a user task runs: `fc-cache -f`, or
/// `update-desktop-database ~/.local/share/applications`. `None` for an
/// unknown task or a root one.
#[must_use]
pub fn user_task_argv(id: &str, context: &Context) -> Option<Vec<String>> {
    match id {
        "font-cache" => Some(vec!["fc-cache".into(), "-f".into()]),
        "desktop-db" => Some(vec![
            "update-desktop-database".into(),
            context
                .data_home
                .join("applications")
                .to_string_lossy()
                .into_owned(),
        ]),
        _ => None,
    }
}

/// Runs the user task `id` and says how it went. A root task is refused with
/// the verb to use instead.
#[must_use]
pub fn run_user_task(id: &str, context: &Context, host: &dyn Host) -> TaskOutcome {
    let outcome = |ok, message: String| TaskOutcome {
        verb: id.to_owned(),
        ok,
        message,
    };
    let Some(task) = task_info(id) else {
        return outcome(false, format!("unknown task {id:?}"));
    };
    if task.root {
        return outcome(false, format!("{id} runs as root: use the root verb {id}"));
    }
    let Some(argv) = user_task_argv(id, context) else {
        return outcome(false, format!("unknown task {id:?}"));
    };
    let words: Vec<&str> = argv.iter().map(String::as_str).collect();
    match host.run(&words, TASK_TIMEOUT) {
        Ok(ran) if ran.success => outcome(true, String::new()),
        Ok(ran) => outcome(false, ran.stderr.trim().chars().take(400).collect()),
        Err(error) => outcome(false, error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::fake::FakeHost;

    #[test]
    fn a_user_task_runs_its_program_and_a_root_task_is_sent_to_its_verb() {
        let context = Context::under(std::path::Path::new("/home/me"), 0).unwrap();
        let host = FakeHost::default().prints("fc-cache -f", true, "").prints(
            "update-desktop-database /home/me/.local/share/applications",
            false,
            "",
        );
        assert!(run_user_task("font-cache", &context, &host).ok);
        assert!(!run_user_task("desktop-db", &context, &host).ok);
        let root = run_user_task("trim", &context, &host);
        assert!(!root.ok && root.message.contains("root verb trim"));
        assert!(!run_user_task("nothing", &context, &host).ok);
    }
}
