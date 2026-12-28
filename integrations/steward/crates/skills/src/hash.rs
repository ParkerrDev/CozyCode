//! A fingerprint of a skill folder: `SKILL.md` and every file beside it.
//!
//! Two folders with the same fingerprint hold the same files with the same
//! bytes under the same names. The walk is bounded, never follows a link (a
//! link inside is fingerprinted by where it points), and an unreadable or
//! oversized file is fingerprinted by its name and size, so the result is
//! always the same for the same folder.

use rustix::fs::{Mode, OFlags};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::io::Read as _;
use std::path::{Path, PathBuf};

/// The most files fingerprinted in one folder.
pub const MAX_FILES: usize = 4096;
/// The deepest the walk goes.
pub const MAX_DEPTH: usize = 16;
/// The largest file whose bytes are read.
pub const MAX_FILE: u64 = 8 * 1024 * 1024;

/// One thing in the folder, by its path inside it.
enum Entry {
    File(PathBuf),
    Link(PathBuf, PathBuf),
}

/// `sha256:` and the first 16 hex digits over the folder's contents.
#[must_use]
pub fn folder(path: &Path) -> String {
    let (mut entries, truncated) = list(path);
    entries.sort_by(|a, b| key(a).cmp(key(b)));
    let mut hasher = Sha256::new();
    for entry in &entries {
        match entry {
            Entry::File(relative) => {
                hasher.update(b"f\0");
                hasher.update(relative.as_os_str().as_encoded_bytes());
                hasher.update(b"\0");
                file(&path.join(relative), &mut hasher);
            }
            Entry::Link(relative, target) => {
                hasher.update(b"l\0");
                hasher.update(relative.as_os_str().as_encoded_bytes());
                hasher.update(b"\0");
                hasher.update(target.as_os_str().as_encoded_bytes());
            }
        }
        hasher.update(b"\0");
    }
    if truncated {
        hasher.update(b"truncated");
    }
    let digest = hasher.finalize();
    let mut out = String::from("sha256:");
    for byte in digest.iter().take(8) {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn key(entry: &Entry) -> &Path {
    match entry {
        Entry::File(path) | Entry::Link(path, _) => path,
    }
}

/// Every file and link under `root`, relative to it, and whether a bound
/// cut the list short.
fn list(root: &Path) -> (Vec<Entry>, bool) {
    let mut out = Vec::new();
    let mut pending: Vec<(PathBuf, usize)> = vec![(PathBuf::new(), 0)];
    for _ in 0..MAX_FILES {
        let Some((relative, depth)) = pending.pop() else {
            return (out, false);
        };
        let Ok(listing) = std::fs::read_dir(root.join(&relative)) else {
            continue;
        };
        for entry in listing.flatten().take(MAX_FILES) {
            if out.len() >= MAX_FILES {
                return (out, true);
            }
            let inside = relative.join(entry.file_name());
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_symlink() {
                let target = std::fs::read_link(entry.path()).unwrap_or_default();
                out.push(Entry::Link(inside, target));
            } else if kind.is_dir() && depth < MAX_DEPTH {
                pending.push((inside, depth.saturating_add(1)));
            } else if kind.is_file() {
                out.push(Entry::File(inside));
            }
        }
    }
    (out, !pending.is_empty())
}

/// Feeds a file's bytes to the hasher, or its size where it cannot be read
/// whole.
fn file(path: &Path, hasher: &mut Sha256) {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let Ok(fd) = rustix::fs::open(path, flags, Mode::empty()) else {
        hasher.update(b"unreadable");
        return;
    };
    let file = std::fs::File::from(fd);
    let size = file.metadata().map_or(0, |meta| meta.len());
    if size > MAX_FILE {
        hasher.update(format!("size {size}").as_bytes());
        return;
    }
    let mut bytes = Vec::new();
    if file.take(MAX_FILE).read_to_end(&mut bytes).is_ok() {
        hasher.update(&bytes);
    } else {
        hasher.update(b"unreadable");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_files_give_the_same_print_and_any_change_another() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        for root in [&a, &b] {
            std::fs::create_dir_all(root.join("refs")).unwrap();
            std::fs::write(root.join("SKILL.md"), "---\nname: x\n---\n").unwrap();
            std::fs::write(root.join("refs/one.md"), "one").unwrap();
        }
        assert_eq!(folder(&a), folder(&b));
        assert!(folder(&a).starts_with("sha256:"));
        assert_eq!(folder(&a).len(), 7 + 16);
        std::fs::write(b.join("refs/one.md"), "two").unwrap();
        assert_ne!(folder(&a), folder(&b));
        std::fs::write(b.join("refs/one.md"), "one").unwrap();
        std::fs::write(b.join("extra"), "").unwrap();
        assert_ne!(folder(&a), folder(&b));
    }
}
