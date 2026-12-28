//! Reading other programs' files without being led astray by them.
//!
//! Every file is opened once, without following a link at its last step and
//! without blocking on a fifo, and judged on the open descriptor: a regular
//! file, one link, owned by this account or root, not writable by everyone,
//! and no larger than the caller allows. A file that is refused says why, so
//! a config that could not be read is never mistaken for one that is absent.
//!
//! A skill's `SKILL.md` is never read through a link at its last step. An
//! agent's config is: a dotfiles checkout that links `opencode.json` into
//! place is the person's own doing, so [`json`] and [`toml()`] resolve the link
//! first and then judge the file it names by the same rules.

use crate::jsonc;
use rustix::fs::{Mode, OFlags};
use std::io::Read as _;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// The most a skill's `SKILL.md` or an ordinary config may hold.
pub const MAX_READ: u64 = 1024 * 1024;
/// The most one of Claude Code's own state files may hold: `~/.claude.json`
/// keeps every project it has opened and grows past `MAX_READ`.
pub const LARGE_READ: u64 = 16 * 1024 * 1024;

/// Why a file was not read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReadError {
    /// Nothing is there, which on most machines is the ordinary answer.
    #[error("not there")]
    Absent,
    /// It is there, and was not read.
    #[error("refused, {0}")]
    Refused(String),
    /// It was read and is not what its name says.
    #[error("{0}")]
    Invalid(String),
}

impl ReadError {
    /// Whether this is worth telling the person: anything but absence.
    #[must_use]
    pub fn worth_saying(&self) -> bool {
        !matches!(self, Self::Absent)
    }
}

/// Opens `path` for reading without following a link at its last component.
fn open(path: &Path) -> Result<std::fs::File, ReadError> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    match rustix::fs::open(path, flags, Mode::empty()) {
        Ok(fd) => Ok(std::fs::File::from(fd)),
        Err(rustix::io::Errno::NOENT | rustix::io::Errno::NOTDIR) => Err(ReadError::Absent),
        Err(rustix::io::Errno::LOOP) => Err(ReadError::Refused(
            "reached through a symlink, which is not followed".into(),
        )),
        Err(rustix::io::Errno::ACCESS) => Err(ReadError::Refused("permission denied".into())),
        Err(error) => Err(ReadError::Refused(error.to_string())),
    }
}

/// The bytes of a file this account may trust, at most `max` of them.
///
/// # Errors
/// [`ReadError::Absent`] when nothing is there, and [`ReadError::Refused`]
/// with the reason when something is there and was not read.
pub fn bytes(path: &Path, max: u64) -> Result<Vec<u8>, ReadError> {
    let file = open(path)?;
    let meta = file
        .metadata()
        .map_err(|error| ReadError::Refused(error.to_string()))?;
    if !meta.file_type().is_file() {
        return Err(ReadError::Refused("not a regular file".into()));
    }
    if meta.nlink() != 1 {
        return Err(ReadError::Refused("more than one hard link".into()));
    }
    let me = rustix::process::getuid().as_raw();
    if meta.uid() != me && meta.uid() != 0 {
        return Err(ReadError::Refused("owned by another user".into()));
    }
    if meta.mode() & 0o002 != 0 {
        return Err(ReadError::Refused("world-writable".into()));
    }
    if meta.len() > max {
        return Err(ReadError::Refused(format!("larger than {max} bytes")));
    }
    let mut out = Vec::new();
    file.take(max.saturating_add(1))
        .read_to_end(&mut out)
        .map_err(|error| ReadError::Refused(error.to_string()))?;
    let read = u64::try_from(out.len()).unwrap_or(u64::MAX);
    if read > max {
        return Err(ReadError::Refused(format!("larger than {max} bytes")));
    }
    Ok(out)
}

/// The text of a file, with anything that is not UTF-8 replaced.
///
/// # Errors
/// As [`bytes`].
pub fn text(path: &Path, max: u64) -> Result<String, ReadError> {
    bytes(path, max).map(|raw| String::from_utf8_lossy(&raw).into_owned())
}

/// A JSON file, or a JSONC one where `comments` says the format allows them.
///
/// # Errors
/// As [`bytes`], and [`ReadError::Invalid`] when it does not parse.
pub fn json(path: &Path, max: u64, comments: bool) -> Result<serde_json::Value, ReadError> {
    let body = text(&resolve(path)?, max)?;
    parse_json(&body, comments)
}

/// Where a config really is: `path`, or the file a link there names.
fn resolve(path: &Path) -> Result<std::path::PathBuf, ReadError> {
    match std::fs::canonicalize(path) {
        Ok(real) => Ok(real),
        Err(_) if path.symlink_metadata().is_ok() => {
            Err(ReadError::Refused("broken symlink".into()))
        }
        Err(_) => Err(ReadError::Absent),
    }
}

/// Parses JSON, trying JSONC only after strict JSON has failed.
///
/// # Errors
/// [`ReadError::Invalid`] with the line of the fault.
pub fn parse_json(body: &str, comments: bool) -> Result<serde_json::Value, ReadError> {
    if body.trim().is_empty() {
        return Err(ReadError::Invalid("empty".into()));
    }
    let strict = serde_json::from_str(body);
    match strict {
        Ok(value) => Ok(value),
        Err(error) if !comments => Err(ReadError::Invalid(format!(
            "invalid json at line {}",
            error.line()
        ))),
        Err(_) => serde_json::from_str(&jsonc::strip(body))
            .map_err(|error| ReadError::Invalid(format!("invalid json at line {}", error.line()))),
    }
}

/// A TOML file as a table.
///
/// # Errors
/// As [`bytes`], and [`ReadError::Invalid`] when it does not parse.
pub fn toml(path: &Path) -> Result<toml::Table, ReadError> {
    let body = text(&resolve(path)?, MAX_READ)?;
    body.parse::<toml::Table>()
        .map_err(|error| ReadError::Invalid(format!("invalid toml: {}", error.message())))
}

/// At most `limit` characters of someone else's text, with control
/// characters taken out.
#[must_use]
pub fn clip(text: &str, limit: usize) -> String {
    let mut out = String::new();
    let mut count = 0_usize;
    for ch in text.chars().filter(|ch| *ch == '\t' || !ch.is_control()) {
        if count >= limit {
            out.pop();
            out.push('\u{2026}');
            return out;
        }
        out.push(ch);
        count = count.saturating_add(1);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn reads_a_plain_file_and_refuses_what_it_should() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.json");
        std::fs::write(&file, "{\"a\": 1}").unwrap();
        assert_eq!(json(&file, MAX_READ, false).unwrap()["a"], 1);
        assert_eq!(
            bytes(&dir.path().join("none"), MAX_READ),
            Err(ReadError::Absent)
        );
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert!(matches!(bytes(&link, MAX_READ), Err(ReadError::Refused(_))));
        assert_eq!(json(&link, MAX_READ, false).unwrap()["a"], 1);
        let broken = dir.path().join("broken");
        std::os::unix::fs::symlink(dir.path().join("gone"), &broken).unwrap();
        assert!(matches!(
            json(&broken, MAX_READ, false),
            Err(ReadError::Refused(_))
        ));
        assert!(matches!(bytes(&file, 3), Err(ReadError::Refused(_))));
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o666)).unwrap();
        assert_eq!(
            bytes(&file, MAX_READ),
            Err(ReadError::Refused("world-writable".into()))
        );
    }

    #[test]
    fn comments_are_only_accepted_where_the_format_allows_them() {
        let body = "{\n// note\n\"a\": \"http://x\", }";
        assert!(parse_json(body, false).is_err());
        assert_eq!(parse_json(body, true).unwrap()["a"], "http://x");
    }

    #[test]
    fn clipping_drops_control_characters_and_marks_the_cut() {
        assert_eq!(clip("a\u{1b}[2Jb", 10), "a[2Jb");
        assert_eq!(clip("abcdef", 3), "ab\u{2026}");
    }
}
