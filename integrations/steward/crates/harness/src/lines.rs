//! Reading a JSON-lines transcript, whole and in bounds, from where the last
//! read stopped.
//!
//! Transcripts only grow, so a read remembers the offset after the last
//! complete line and a fingerprint of the bytes just before it. The next
//! read checks those bytes are still there and goes on from the offset; a
//! file that was rewritten rather than grown is read again from the start.
//! A line still being written (no newline yet) is left for the next read.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

/// The longest line passed on; a longer one is skipped whole.
pub const MAX_LINE: usize = 64 * 1024 * 1024;
/// The most lines read from one file in one read.
pub const MAX_LINES: u64 = 50_000_000;
/// How many bytes before the offset the fingerprint covers.
const PRINT_BYTES: u64 = 64;

/// Where a read stopped.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stop {
    /// The offset after the last complete line.
    pub offset: u64,
    /// The fingerprint of the bytes before it.
    pub print: u64,
    /// Whether a bound stopped the read early.
    pub partial: bool,
}

/// FNV-1a over `bytes`.
#[must_use]
pub fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The fingerprint of the bytes of `file` before `offset`.
///
/// # Errors
/// When the file cannot be read there.
pub fn print_at(file: &mut File, offset: u64) -> std::io::Result<u64> {
    let start = offset.saturating_sub(PRINT_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut buffer = Vec::new();
    file.by_ref()
        .take(offset.saturating_sub(start))
        .read_to_end(&mut buffer)?;
    Ok(fnv(&buffer))
}

/// Whether `path` still holds what a read that stopped at `stop` saw.
#[must_use]
pub fn continues(path: &Path, stop: Stop) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let long_enough = file.metadata().is_ok_and(|meta| meta.len() >= stop.offset);
    long_enough && print_at(&mut file, stop.offset).is_ok_and(|print| print == stop.print)
}

/// Calls `line` on every complete line of `path` from `from`, and says where
/// it stopped.
///
/// # Errors
/// When the file cannot be opened or read.
pub fn read_from(path: &Path, from: u64, line: impl FnMut(&str)) -> std::io::Result<Stop> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(from))?;
    let (read, partial) = each(BufReader::new(&mut file), true, line)?;
    let offset = from.saturating_add(read);
    Ok(Stop {
        offset,
        print: print_at(&mut file, offset)?,
        partial,
    })
}

/// Calls `line` on every line of a stream, the last one too whether or not
/// it ends in a newline.
///
/// # Errors
/// When the stream cannot be read.
pub fn read_stream(reader: impl Read, line: impl FnMut(&str)) -> std::io::Result<bool> {
    each(BufReader::new(reader), false, line).map(|(_, partial)| partial)
}

/// The lines of `reader`: how many bytes were taken, and whether a bound
/// stopped it. With `whole_only`, a last line with no newline is not passed
/// on or counted.
fn each(
    mut reader: impl BufRead,
    whole_only: bool,
    mut line: impl FnMut(&str),
) -> std::io::Result<(u64, bool)> {
    let mut buffer: Vec<u8> = Vec::new();
    let mut taken = 0_u64;
    let mut count = 0_u64;
    loop {
        if count >= MAX_LINES {
            return Ok((taken, true));
        }
        count = count.saturating_add(1);
        buffer.clear();
        let (read, too_long) = next_line(&mut reader, &mut buffer)?;
        if read == 0 {
            return Ok((taken, false));
        }
        let complete = buffer.last() == Some(&b'\n') || too_long;
        if whole_only && !complete {
            return Ok((taken, false));
        }
        taken = taken.saturating_add(read);
        if too_long {
            continue;
        }
        if let Ok(text) = std::str::from_utf8(&buffer) {
            let text = text.trim_end();
            if !text.is_empty() {
                line(text);
            }
        }
    }
}

/// One line into `buffer`, at most [`MAX_LINE`] bytes of it kept: the bytes
/// taken, and whether it was longer than that (and so dropped).
fn next_line(reader: &mut impl BufRead, buffer: &mut Vec<u8>) -> std::io::Result<(u64, bool)> {
    let mut taken = 0_u64;
    let mut too_long = false;
    // Each pass consumes at least one byte or ends, so a line of any length
    // needs at most its length in passes; the bound is far past MAX_LINE.
    for _ in 0..u32::MAX {
        let chunk = reader.fill_buf()?;
        if chunk.is_empty() {
            break;
        }
        let (part, done) = match chunk.iter().position(|b| *b == b'\n') {
            Some(at) => (chunk.get(..=at).unwrap_or(chunk), true),
            None => (chunk, false),
        };
        let used = part.len();
        if !too_long && buffer.len().saturating_add(used) <= MAX_LINE {
            buffer.extend_from_slice(part);
        } else {
            too_long = true;
            buffer.clear();
        }
        reader.consume(used);
        taken = taken.saturating_add(u64::try_from(used).unwrap_or(u64::MAX));
        if done {
            break;
        }
    }
    Ok((taken, too_long))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_growing_file_is_read_on_from_where_it_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("t.jsonl");
        std::fs::write(&file, "one\ntwo\nthr").unwrap();
        let mut seen = Vec::new();
        let stop = read_from(&file, 0, |line| seen.push(line.to_owned())).unwrap();
        assert_eq!(seen, ["one", "two"]);
        assert_eq!(stop.offset, 8);
        std::fs::write(&file, "one\ntwo\nthree\nfour\n").unwrap();
        assert!(continues(&file, stop));
        let stop = read_from(&file, stop.offset, |line| seen.push(line.to_owned())).unwrap();
        assert_eq!(seen, ["one", "two", "three", "four"]);
        std::fs::write(&file, "ONE\ntwo\nthree\nfour\nfive\n").unwrap();
        assert!(!continues(&file, stop));
    }

    #[test]
    fn a_stream_passes_on_its_last_line() {
        let mut seen = Vec::new();
        read_stream("a\nb".as_bytes(), |line| seen.push(line.to_owned())).unwrap();
        assert_eq!(seen, ["a", "b"]);
    }
}
