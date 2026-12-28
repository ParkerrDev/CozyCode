//! caches: disposable caches on this machine, as reclaim candidates.
//!
//! A Linux port of Plonge (<https://github.com/mattt/plonge>, MIT, Copyright
//! 2026 Mattt). Two scanners:
//!
//! - [`ProjectScanner`] (`caches.project`): build and dependency folders
//!   (`node_modules`, `target`, `.venv` and the rest) inside quiet projects,
//!   each checked with Git and against the running processes.
//! - [`GlobalScanner`] (`caches.global`): package managers' shared caches,
//!   cleaned by each tool's own command or emptied, and old entries of the
//!   temporary directory.
//!
//! Both only look. The integrator takes what the person approves away
//! through reclaim, after scanning again.
//!
//! [`procs::users_of`] says which running processes use a path, for anyone
//! who needs to know before taking it away.

pub mod activity;
pub mod discover;
pub(crate) mod git;
pub mod global;
pub mod procs;
pub mod project;
pub mod rules;
pub(crate) mod run;
pub(crate) mod tmpdir;
pub(crate) mod tools;
pub(crate) mod tree;

pub use global::GlobalScanner;
pub use procs::{ProcessUse, Use, users_of};
pub use project::ProjectScanner;
pub use rules::{Rules, RulesError};
