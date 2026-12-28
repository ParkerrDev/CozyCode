//! steward's core: Screen Time for Omarchy.
//!
//! It records which app has the person's attention, and whether the person is
//! at the machine, as spans of (app, start, end) in a local database. See
//! README.md for what is recorded and what deliberately is not.
//!
//! Everything that knows about spans, the database and the status interface
//! is here, and none of it prints: it answers its callers in values and in
//! errors, and tells of itself through [`note::Reporter`]. The program in
//! `main.rs` is a thin face over this.
//!
//! The logic that decides what a span is ([`tracker`]) is pure: it is handed
//! signals and the time they happened at, and reads no clock and no socket.
//! The sources of signals ([`source`]) are behind a small trait so that
//! another compositor is another implementation and nothing else.

pub mod backoff;
pub mod config;
pub mod daemon;
pub mod doctor;
pub mod engine;
pub mod hyprland;
pub mod idle;
pub mod limits;
pub mod lock;
pub mod names;
pub mod note;
pub mod notify;
pub mod paths;
pub mod prune;
pub mod recorder;
pub mod render;
pub mod report;
pub mod source;
pub mod span;
pub mod status;
pub mod store;
pub mod tally;
pub mod time;
pub mod tracker;
