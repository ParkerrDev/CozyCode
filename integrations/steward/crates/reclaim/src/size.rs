//! How much a path takes on disk, and when anything in it last changed or was
//! last read.
//!
//! The walk is bounded (entries and depth), never follows a link and never
//! leaves the filesystem it starts on. Sizes are of blocks actually allocated,
//! which is what removing frees, not the files' lengths.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The most entries one measurement visits before it stops and says so.
pub const MAX_ENTRIES: usize = 2_000_000;
/// The deepest a measurement goes.
pub const MAX_DEPTH: usize = 64;

/// What a measurement found.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Measure {
    /// Bytes allocated on disk.
    pub bytes: u64,
    /// Files, folders and others seen, the path itself included.
    pub entries: u64,
    /// The newest change to anything inside, in seconds since the epoch.
    pub newest_change: i64,
    /// The newest read of any file inside, in seconds since the epoch. Under
    /// the default `relatime`, a read is recorded when it is the first since
    /// the file last changed or the last one is a day old.
    pub newest_access: i64,
    /// Whether the walk stopped at a bound, so the numbers are a floor.
    pub truncated: bool,
    /// Whether something inside could not be read.
    pub unreadable: bool,
}

/// Measures `path` without following links or leaving its filesystem.
///
/// # Errors
/// When `path` itself cannot be looked at.
pub fn measure(path: &Path) -> std::io::Result<Measure> {
    let top = std::fs::symlink_metadata(path)?;
    let device = top.dev();
    let mut measure = Measure::default();
    add(&mut measure, &top);
    if !top.is_dir() {
        return Ok(measure);
    }
    let mut pending: Vec<(PathBuf, usize)> = vec![(path.to_path_buf(), 0)];
    for _ in 0..MAX_ENTRIES {
        let Some((folder, depth)) = pending.pop() else {
            return Ok(measure);
        };
        let Ok(entries) = std::fs::read_dir(&folder) else {
            measure.unreadable = true;
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else {
                measure.unreadable = true;
                continue;
            };
            if usize::try_from(measure.entries).unwrap_or(usize::MAX) >= MAX_ENTRIES {
                measure.truncated = true;
                return Ok(measure);
            }
            add(&mut measure, &meta);
            if meta.is_dir() && meta.dev() == device {
                if depth >= MAX_DEPTH {
                    measure.truncated = true;
                } else {
                    pending.push((entry.path(), depth.saturating_add(1)));
                }
            }
        }
    }
    measure.truncated = !pending.is_empty();
    Ok(measure)
}

fn add(measure: &mut Measure, meta: &std::fs::Metadata) {
    measure.bytes = measure
        .bytes
        .saturating_add(meta.blocks().saturating_mul(512));
    measure.entries = measure.entries.saturating_add(1);
    measure.newest_change = measure.newest_change.max(meta.mtime()).max(meta.ctime());
    if meta.is_file() {
        measure.newest_access = measure.newest_access.max(meta.atime());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tree_is_added_up_without_following_links() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("tree");
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::write(root.join("a/b/file"), vec![1_u8; 10_000]).unwrap();
        std::fs::write(root.join("top"), b"x").unwrap();
        let outside = dir.path().join("outside");
        std::fs::write(&outside, vec![1_u8; 1_000_000]).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();

        let measure = measure(&root).unwrap();
        assert!(
            measure.bytes >= 10_000 && measure.bytes < 1_000_000,
            "{measure:?}"
        );
        assert_eq!(measure.entries, 6);
        assert!(measure.newest_change > 0);
        assert!(!measure.truncated);
    }

    #[test]
    fn a_single_file_is_its_own_measure_and_a_missing_one_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        std::fs::write(&file, b"hello").unwrap();
        assert_eq!(measure(&file).unwrap().entries, 1);
        assert!(measure(&dir.path().join("gone")).is_err());
    }
}
