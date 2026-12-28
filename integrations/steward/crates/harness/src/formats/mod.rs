//! One reader per transcript format. Each turns what it finds into events
//! on a [`crate::sink::Sink`]; what a format does not record is said in
//! [`crate::scan::gaps`].

pub mod antigravity;
pub mod claude;
pub mod codex;
pub mod cursor;
pub mod grok;
pub mod opencode;
pub mod pi;
pub mod qwen;
