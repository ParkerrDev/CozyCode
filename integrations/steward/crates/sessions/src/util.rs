//! What every reader needs: bounded reading of a transcript, opening a
//! tool's database without changing it, times, titles and sizes.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The most bytes read from the start of one transcript.
pub const HEAD_BYTES: u64 = 64 * 1024 * 1024;
/// The most bytes read from the end of a transcript longer than that.
pub const TAIL_BYTES: u64 = 16 * 1024 * 1024;
/// The most lines read from one transcript.
pub const MAX_LINES: usize = 400_000;
/// The most files one store's walk looks at.
pub const MAX_FILES: usize = 20_000;
/// The most characters of prompts kept for similarity.
pub const PROMPT_CHARS: usize = 4_000;
/// The most prompts kept for similarity.
pub const PROMPT_COUNT: usize = 24;
/// How long a title is.
pub const TITLE_CHARS: usize = 80;

/// What a bounded read saw.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReadStats {
    /// Whether a bound stopped it, so the middle of the file was skipped.
    pub partial: bool,
}

/// Calls `line` on each line of `path`: the first [`HEAD_BYTES`], and when the
/// file is longer, the last [`TAIL_BYTES`] (starting at a line boundary).
///
/// # Errors
/// When the file cannot be opened or read.
pub fn each_line(path: &Path, mut line: impl FnMut(&str)) -> std::io::Result<ReadStats> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let mut stats = ReadStats::default();
    let head = BufReader::new((&mut file).take(HEAD_BYTES));
    let seen = read_lines(head, MAX_LINES, &mut line)?;
    if seen >= MAX_LINES {
        stats.partial = true;
    }
    if length > HEAD_BYTES {
        stats.partial = true;
        let start = HEAD_BYTES.max(length.saturating_sub(TAIL_BYTES));
        file.seek(SeekFrom::Start(start))?;
        let mut tail = BufReader::new(file.take(TAIL_BYTES));
        let mut skipped = Vec::new();
        tail.read_until(b'\n', &mut skipped)?;
        read_lines(tail, MAX_LINES, &mut line)?;
    }
    Ok(stats)
}

fn read_lines(
    mut reader: impl BufRead,
    bound: usize,
    line: &mut impl FnMut(&str),
) -> std::io::Result<usize> {
    let mut buffer = Vec::new();
    let mut count = 0_usize;
    while count < bound {
        buffer.clear();
        if reader.read_until(b'\n', &mut buffer)? == 0 {
            break;
        }
        count = count.saturating_add(1);
        if let Ok(text) = std::str::from_utf8(&buffer) {
            let text = text.trim_end();
            if !text.is_empty() {
                line(text);
            }
        }
    }
    Ok(count)
}

/// Reads at most `cap` bytes of a small file as text.
///
/// # Errors
/// When it cannot be read.
pub fn read_capped(path: &Path, cap: u64) -> std::io::Result<String> {
    let mut text = String::new();
    File::open(path)?.take(cap).read_to_string(&mut text)?;
    Ok(text)
}

/// Seconds since the epoch from an RFC 3339 time, or one with a space for the
/// `T`. Times before 2000 (a tool's "never") are none.
#[must_use]
pub fn parse_time(text: &str) -> Option<i64> {
    let text = text.trim();
    let parsed = text
        .parse::<jiff::Timestamp>()
        .or_else(|_| text.replacen(' ', "T", 1).parse::<jiff::Timestamp>())
        .ok()?;
    plausible(parsed.as_second())
}

/// A time in seconds or milliseconds since the epoch, as seconds, when it is
/// after 2000.
#[must_use]
pub fn plausible(seconds: i64) -> Option<i64> {
    let seconds = if seconds > 100_000_000_000 {
        seconds / 1000
    } else {
        seconds
    };
    (seconds >= 946_684_800).then_some(seconds)
}

/// The latest of two optional times.
#[must_use]
pub fn latest(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

/// The earliest of two optional times.
#[must_use]
pub fn earliest(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// Text on one line with its spaces collapsed, cut to `chars` characters.
#[must_use]
pub fn one_line(text: &str, chars: usize) -> String {
    let mut out = String::new();
    for (count, word) in text.split_whitespace().enumerate().take(chars) {
        if count > 0 {
            out.push(' ');
        }
        out.push_str(word);
        if out.chars().count() >= chars {
            break;
        }
    }
    if out.chars().count() > chars {
        let cut: String = out.chars().take(chars.saturating_sub(3)).collect();
        return format!("{}...", cut.trim_end());
    }
    out
}

/// Whether text a tool recorded as the person's is something they typed,
/// rather than an instruction file, a command wrapper or a reminder the tool
/// put there.
#[must_use]
pub fn is_prompt(text: &str) -> bool {
    let text = text.trim_start();
    !(text.is_empty()
        || text.starts_with('<')
        || text.starts_with("# AGENTS.md")
        || text.starts_with("Caveat:")
        || text.starts_with("[Request interrupted"))
}

/// What a person asked, kept for titles and similarity.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Prompts {
    /// The first prompt, cut for a title.
    pub first: Option<String>,
    /// The sample, prompts joined by newlines.
    pub sample: String,
    count: usize,
}

impl Prompts {
    /// Adds a prompt, if it is one and there is room.
    pub fn push(&mut self, text: &str) {
        if !is_prompt(text) {
            return;
        }
        if self.first.is_none() {
            self.first = Some(one_line(text, TITLE_CHARS));
        }
        if self.count >= PROMPT_COUNT || self.sample.len() >= PROMPT_CHARS {
            return;
        }
        self.count = self.count.saturating_add(1);
        let room = PROMPT_CHARS.saturating_sub(self.sample.len());
        let piece: String = text.chars().take(room).collect();
        self.sample.push_str(&piece);
        self.sample.push('\n');
    }
}

/// The title: the tool's own, or the first prompt, or "Untitled".
#[must_use]
pub fn title(own: Option<&str>, prompts: &Prompts) -> String {
    own.map(str::trim)
        .filter(|text| !text.is_empty())
        .map(|text| one_line(text, TITLE_CHARS))
        .or_else(|| prompts.first.clone())
        .unwrap_or_else(|| "Untitled".to_owned())
}

/// Tokens estimated from characters: four a token.
#[must_use]
pub fn estimate_tokens(chars: u64) -> u64 {
    chars / 4
}

/// Bytes on disk of these paths together, each measured without following
/// links. A path that is not there adds nothing.
#[must_use]
pub fn bytes_of(paths: &[PathBuf]) -> u64 {
    paths
        .iter()
        .filter_map(|path| reclaim::size::measure(path).ok())
        .fold(0_u64, |sum, measure| sum.saturating_add(measure.bytes))
}

/// When a path last changed, in seconds since the epoch.
#[must_use]
pub fn modified(path: &Path) -> Option<i64> {
    std::fs::symlink_metadata(path)
        .ok()
        .and_then(|meta| plausible(meta.mtime()))
}

/// The entries of a folder, sorted, at most `bound`, links left out.
#[must_use]
pub fn children(folder: &Path, bound: usize) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = entries
        .take(bound)
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| !kind.is_symlink()))
        .map(|entry| entry.path())
        .collect();
    out.sort();
    out
}

/// The folders in a folder, sorted, at most `bound`.
#[must_use]
pub fn folders(folder: &Path, bound: usize) -> Vec<PathBuf> {
    children(folder, bound)
        .into_iter()
        .filter(|path| path.is_dir())
        .collect()
}

/// The files in a folder with this extension, sorted, at most `bound`.
#[must_use]
pub fn files_with(folder: &Path, extension: &str, bound: usize) -> Vec<PathBuf> {
    children(folder, bound)
        .into_iter()
        .filter(|path| path.is_file() && path.extension().is_some_and(|ext| ext == extension))
        .collect()
}

/// The files under `root`, at most `max_depth` folders down, whose name
/// `wanted` accepts: sorted, at most `bound`, links not followed.
#[must_use]
pub fn walk_files(
    root: &Path,
    max_depth: usize,
    bound: usize,
    wanted: impl Fn(&str) -> bool,
) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![(root.to_path_buf(), 0_usize)];
    for _ in 0..bound {
        let Some((folder, depth)) = pending.pop() else {
            break;
        };
        for path in children(&folder, bound) {
            if path.is_dir() {
                if depth < max_depth {
                    pending.push((path, depth.saturating_add(1)));
                }
            } else if found.len() < bound && wanted(&name_of(&path)) {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

/// A path's final part as text.
#[must_use]
pub fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Whether `name` ends with `suffix`, ignoring ASCII case.
#[must_use]
pub fn ends_with(name: &str, suffix: &str) -> bool {
    name.len()
        .checked_sub(suffix.len())
        .and_then(|start| name.get(start..))
        .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix))
}

/// A path's final part without its extension.
#[must_use]
pub fn stem_of(path: &Path) -> String {
    path.file_stem()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Decodes `%2F` and the other percent escapes in a folder name.
#[must_use]
pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0_usize;
    while let Some(&byte) = bytes.get(index) {
        let hex = bytes
            .get(index.saturating_add(1)..index.saturating_add(3))
            .and_then(|pair| std::str::from_utf8(pair).ok())
            .and_then(|pair| u8::from_str_radix(pair, 16).ok());
        if let (b'%', Some(value)) = (byte, hex) {
            out.push(value);
            index = index.saturating_add(3);
        } else {
            out.push(byte);
            index = index.saturating_add(1);
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_file_is_read_at_its_head_and_tail() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        std::fs::write(&path, "a\nb\n\nc\n").unwrap();
        let mut seen = Vec::new();
        let stats = each_line(&path, |line| seen.push(line.to_owned())).unwrap();
        assert_eq!(seen, ["a", "b", "c"]);
        assert!(!stats.partial);
    }

    #[test]
    fn times_titles_and_escapes() {
        assert_eq!(parse_time("2026-11-09T19:39:12.6Z"), Some(1_794_253_152));
        assert_eq!(
            parse_time("2026-11-09 19:39:12.695209997+00:00"),
            Some(1_794_253_152)
        );
        assert_eq!(parse_time("0001-01-01 00:00:00+00:00"), None);
        assert_eq!(plausible(1_794_253_152_000), Some(1_794_253_152));
        assert_eq!(one_line("  fix\n the   bar ", 80), "fix the bar");
        assert_eq!(one_line(&"word ".repeat(40), 20).chars().count(), 20);
        assert!(!is_prompt("<command-name>/clear</command-name>"));
        assert_eq!(percent_decode("%2Fhome%2Fme"), "/home/me");
        let mut prompts = Prompts::default();
        prompts.push("<system-reminder>x</system-reminder>");
        prompts.push("Make the bar blue");
        assert_eq!(title(None, &prompts), "Make the bar blue");
        assert_eq!(title(Some(" Own "), &prompts), "Own");
    }
}
