//! prune: what on this machine nobody uses, offered to the person, who alone
//! decides.
//!
//! Every scanner (the crates' and the usage suggesters in [`usage`]) only
//! looks. What they find is kept in `prune.db` as proposals. Agents
//! may read them, annotate them and suggest their own; only the person
//! approves. An approved proposal is applied by the executor, which scans its
//! source again first and refuses anything that changed. Nothing here
//! prints.

pub mod agent;
pub mod apply;
pub mod config;
pub mod db;
pub mod learn;
pub mod mcp;
pub mod places;
pub mod registry;
pub mod scan;
pub mod summary;
pub mod usage;
pub mod view;

/// Why a prune command could not be done.
#[derive(Debug, thiserror::Error)]
pub enum PruneError {
    #[error(transparent)]
    Db(#[from] db::DbError),
    #[error(transparent)]
    Places(#[from] places::PlacesError),
    #[error(transparent)]
    Registry(#[from] registry::RegistryError),
    #[error("{0}")]
    Refused(String),
}
