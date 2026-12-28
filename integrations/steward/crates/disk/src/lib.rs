//! disk: what fills the disk, and what in it could go.
//!
//! Three things. [`report()`] and [`inspect()`] give disktree's own report of a
//! folder (the tree to a depth, the largest children at each level, what each
//! is, free space and freshness) from the scan cache the disktree app keeps.
//! [`Duplicates`] finds files with the same content, and [`Backups`] finds
//! backups and editor leftovers; both are [`reclaim::Scanner`]s, look and
//! never change anything, and offer each copy or leftover for the Trash.

pub mod backups;
pub mod classify;
pub mod duplicates;
pub mod report;
pub mod walk;

pub use backups::{Backups, BackupsConfig};
pub use classify::{Category, Reclaim};
pub use duplicates::{Duplicates, DuplicatesConfig};
pub use report::{Cache, DiskReport, Node, ReportOptions, inspect, report};
