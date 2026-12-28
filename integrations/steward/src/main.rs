//! steward: Screen Time for Omarchy.
//!
//! This is the program: a thin face over the core in `lib.rs`. The daemon
//! that records, and the commands that read what it recorded. None of it
//! writes to standard output or standard error itself: all of it goes through
//! `out`.

mod cli;
mod out;

use std::process::ExitCode;

fn main() -> ExitCode {
    // An argument that is not text names no command this program knows, and
    // is told so like any other that does not.
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    match cli::run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        // Whoever was reading has gone. There is nothing to add, and no one
        // to tell.
        Err(error) if matches!(error.downcast_ref(), Some(out::Error::Closed)) => ExitCode::SUCCESS,
        Err(error) => {
            // If even this cannot be said, the exit status still says it.
            let _ = out::note(format_args!("steward: {error:#}"));
            ExitCode::FAILURE
        }
    }
}
