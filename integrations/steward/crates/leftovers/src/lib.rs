//! leftovers: the files a removed pacman package left in the home folder.
//!
//! pacman removes a package's own files and leaves the ones its program made
//! in the home: `~/.config/steam`, `~/.cache/discord`. This finds them, the
//! way pacrid did: from the xdg-unused-data database of where applications
//! keep their files, and from the package's name in the XDG folders and as a
//! dot file. It runs as the person, never as root: which packages were
//! removed comes from pacman's log, and what is installed now from pacman's
//! local database, both of which everyone can read.
//!
//! Every removed package with something left is one [`reclaim::Candidate`]
//! of kind [`reclaim::Kind::Leftover`], with id `leftovers:<package>`, and an
//! item per path, each to be moved to the Trash. Nothing here removes
//! anything.

pub mod confidence;
pub mod index;
pub mod installed;
pub mod log;
pub mod names;
pub mod scan;
pub mod xdg;

pub use scan::{Leftovers, NAME, Sources, after_removal};

/// Why something could not be read.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A file or folder could not be read.
    #[error("{path} could not be read: {source}")]
    Io {
        path: std::path::PathBuf,
        source: std::io::Error,
    },
    /// pacman's local database names no package at all.
    #[error("{0} names no installed package")]
    NoPackages(std::path::PathBuf),
}
