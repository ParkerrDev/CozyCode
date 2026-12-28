//! sweep: Omarchy Cleaner, in Rust, on reclaim's model.
//!
//! Each of Cleaner's disk modules is a [`reclaim::Scanner`] named
//! `sweep.<id>` ([`ModuleScanner`], made by [`scanners`]). A scan looks and
//! never changes anything; what it finds is one candidate per module whose
//! items carry the action that would take each away: emptying a cache
//! folder, moving a file to the Trash, a fixed root verb, or a tool's own
//! cleanup command.
//!
//! The root verbs are in [`root`]: [`root::root_argv`] turns a verb into the
//! exact programs it runs, and [`root::run_root`] runs them, as root only.
//! The maintenance tasks are in [`catalog::TASKS`] and [`tasks`], and the
//! memory view, with its guarded quit and kill, is in [`mod@memory`].
//!
//! The library never prints.

pub mod catalog;
pub mod config;
mod disk;
pub mod host;
mod machine;
pub mod memory;
pub mod parse;
pub mod root;
pub mod scanner;
pub mod tasks;

pub use catalog::{
    MODULES, Mode, ModuleInfo, Runs, TASKS, TaskInfo, defaults, module_info, task_info,
};
pub use config::SweepConfig;
pub use host::{Host, RealHost, System};
pub use machine::human;
pub use memory::{MemoryReport, kill, memory, quit};
pub use root::{RootError, RootOutcome, root_argv, run_root};
pub use scanner::{ModuleScan, ModuleScanner, SweepScan, protect, scan_modules, scanners};
pub use tasks::{TaskOutcome, run_user_task};

#[cfg(test)]
mod tests;
