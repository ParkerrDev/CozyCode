use super::{DAY, Entry, ROWS, name};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
    time::UNIX_EPOCH,
};

const BYTES: u64 = 65_536;

pub(super) fn read(path: &Path, source: &'static str, end: i64) -> io::Result<Vec<Entry>> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() {
        return Ok(Vec::new());
    }
    let changed = meta
        .modified()?
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    if i64::try_from(changed).unwrap_or_default() < end.saturating_sub(DAY) {
        return Ok(Vec::new());
    }
    let mut file = File::open(path)?;
    let offset = meta.len().saturating_sub(BYTES);
    file.seek(SeekFrom::Start(offset))?;
    let mut buf = Vec::new();
    file.take(BYTES).read_to_end(&mut buf)?;
    let text = String::from_utf8_lossy(&buf);
    Ok(parse(&text, source, end, offset != 0))
}

fn extended(line: &str) -> Option<(i64, u64, &str)> {
    let (times, cmd) = line.strip_prefix(": ")?.split_once(';')?;
    let (at, seconds) = times.split_once(':')?;
    Some((at.parse().ok()?, seconds.parse().ok()?, cmd))
}

pub(super) fn parse(text: &str, source: &'static str, end: i64, partial: bool) -> Vec<Entry> {
    let mut stamp = None;
    let mut skip = partial;
    let mut entries = Vec::new();
    let mut stamped = false;
    // Limit executable lookups even if a history file has thousands of tiny lines.
    let lines = text
        .lines()
        .rev()
        .take(ROWS.saturating_mul(3))
        .collect::<Vec<_>>();
    for line in lines.into_iter().rev() {
        let continued = skip;
        skip = line.ends_with('\\');
        if continued || skip {
            stamp = None;
            continue;
        }
        if let Some(at) = line.strip_prefix('#').and_then(|s| s.parse::<i64>().ok()) {
            stamp = Some(at);
            stamped = true;
            continue;
        }
        let (at, seconds, raw) = if let Some((at, seconds, raw)) = extended(line) {
            stamped = true;
            (Some(at), Some(seconds), raw)
        } else {
            (stamp.take(), None, line)
        };
        if (stamped && at.is_none())
            || at.is_some_and(|at| !(end.saturating_sub(DAY)..=end).contains(&at))
        {
            continue;
        }
        if let Some(command) = name(raw) {
            entries.push(Entry {
                source,
                at,
                command,
                exit: None,
                seconds,
                in_project: None,
            });
        }
    }
    entries.into_iter().rev().take(ROWS).collect()
}

/// Atuin accepts a quoted top-level `db_path`, including a leading ~/.
pub(super) fn database(home: &Path) -> Option<std::path::PathBuf> {
    let folder = super::absolute("ATUIN_CONFIG_DIR").unwrap_or_else(|| {
        super::absolute("XDG_CONFIG_HOME")
            .unwrap_or_else(|| home.join(".config"))
            .join("atuin")
    });
    let path = folder.join("config.toml");
    if !path.is_file() {
        return None;
    }
    let mut text = String::new();
    File::open(path)
        .ok()?
        .take(BYTES)
        .read_to_string(&mut text)
        .ok()?;
    configured(home, &text)
}

fn configured(home: &Path, text: &str) -> Option<std::path::PathBuf> {
    let line = text
        .lines()
        .take(2048)
        .map(str::trim)
        .take_while(|line| !line.starts_with('['))
        .find_map(|line| {
            let (key, value) = line.split_once('=')?;
            (key.trim() == "db_path").then(|| value.trim())
        })?;
    let quote = line.chars().next().filter(|q| matches!(q, '"' | '\''))?;
    let (value, _) = line.strip_prefix(quote)?.split_once(quote)?;
    if let Some(rel) = value.strip_prefix("~/") {
        return Some(home.join(rel));
    }
    let path = Path::new(value);
    path.is_absolute().then(|| path.to_path_buf())
}

#[cfg(test)]
#[test]
fn database_setting_only_uses_absolute_or_home_paths() {
    let home = Path::new("/home/me");
    assert_eq!(
        configured(
            home,
            "# db_path = 'ignore'\ndb_path = '~/custom.db' # comment"
        )
        .as_deref(),
        Some(Path::new("/home/me/custom.db"))
    );
    assert!(configured(home, "db_path='relative.db'").is_none());
    assert!(configured(home, "[other]\ndb_path='/other'").is_none());
}
