//! reclaim: what can be taken off a disk, why, and the guarded ways of taking
//! it.
//!
//! Every scanner in steward (the caches of Plonge, the modules of Omarchy
//! Cleaner, the leftovers of pacrid, and the apps, games and files nobody uses)
//! describes what it found as a [`Candidate`]: a thing, its size, the evidence
//! for it, and the [`Item`]s it is made of, each with the one [`Action`] that
//! would take it away. Nothing here decides that anything should go. That is
//! the person's, through the proposals steward keeps.
//!
//! What is here does the taking, and only through the [`Guard`]: a path must be
//! one the guard allows before it is moved to the Trash, emptied or deleted,
//! and every walk stays on one filesystem, never follows a link and has a
//! bound. Whatever goes to the Trash is written to the [`journal`], so it can
//! be put back.

pub mod candidate;
pub mod guard;
pub mod journal;
pub mod remove;
pub mod scan;
pub mod size;
pub mod trash;

pub use candidate::{Action, Candidate, Confidence, Evidence, Item, Kind, Risk};
pub use guard::{Guard, Refusal};
pub use scan::{Context, Findings, Refused, Scanner};
