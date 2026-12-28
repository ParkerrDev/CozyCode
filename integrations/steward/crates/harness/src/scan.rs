//! Finding every harness's transcripts, and reading the ones that changed.
//!
//! What a transcript holds is kept between scans in one JSON file in the
//! state folder the integrator names, keyed by the transcript's path and
//! used again while its modification time and length are what they were. A
//! JSON-lines transcript that only grew is read on from where the last read
//! stopped (see [`crate::lines`]); anything else that changed is read whole.
//! Transcripts are read on several threads.

use crate::formats::{antigravity, claude, codex, cursor, grok, opencode, pi, qwen};
use crate::lines::{self, Stop};
use crate::model::{Harness, Note};
use crate::sink::Sink;
use crate::tally::{Pending, Tally};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;

/// The cache's file in the state folder.
pub const CACHE_FILE: &str = "harness-usage-v1.json";
/// The largest cache read back.
const MAX_CACHE: u64 = 512 * 1024 * 1024;
/// The most transcripts found under one root.
const MAX_SOURCES: usize = 50_000;
/// The largest single-object transcript read.
const MAX_OBJECT: u64 = 256 * 1024 * 1024;

/// How a transcript is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Claude,
    Codex,
    /// A Codex rollout compressed with zstd.
    CodexArchive,
    Opencode,
    Grok,
    Cursor,
    Pi,
    Qwen,
    AntigravityDb,
    AntigravityHistory,
}

impl Format {
    /// Whether it is JSON lines that only grow, so can be read on.
    fn appends(self) -> bool {
        matches!(
            self,
            Self::Claude
                | Self::Codex
                | Self::Grok
                | Self::Cursor
                | Self::Pi
                | Self::AntigravityHistory
        )
    }
}

/// One transcript or database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub harness: Harness,
    pub format: Format,
    pub path: PathBuf,
}

/// What one transcript held when it was last read.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Entry {
    pub mtime: i64,
    pub size: u64,
    pub offset: u64,
    pub print: u64,
    pub tally: Tally,
    pub pending: Pending,
}

/// What a scan found, by harness.
#[derive(Debug, Default)]
pub struct Scanned {
    pub tallies: BTreeMap<Harness, Tally>,
    pub sources: BTreeMap<Harness, u64>,
    pub reread: BTreeMap<Harness, u64>,
    pub notes: Vec<Note>,
}

fn source(harness: Harness, format: Format, path: PathBuf) -> Source {
    Source {
        harness,
        format,
        path,
    }
}

fn ends(name: &str, suffix: &str) -> bool {
    sessions::util::ends_with(name, suffix)
}

fn found(root: &Path, depth: usize, wanted: impl Fn(&str) -> bool) -> Vec<PathBuf> {
    sessions::util::walk_files(root, depth, MAX_SOURCES, wanted)
}

/// Every transcript of every harness under the context's home.
#[must_use]
pub fn sources(context: &reclaim::Context) -> Vec<Source> {
    let home = &context.home;
    let jsonl = |name: &str| ends(name, ".jsonl");
    let mut out = Vec::new();
    let mut add = |harness, format, paths: Vec<PathBuf>| {
        out.extend(paths.into_iter().map(|path| source(harness, format, path)));
    };
    add(
        Harness::Claude,
        Format::Claude,
        found(&home.join(".claude/projects"), 4, jsonl),
    );
    add(
        Harness::Codex,
        Format::Codex,
        found(&home.join(".codex/sessions"), 4, jsonl),
    );
    let archive = home.join(".codex/archived_sessions");
    add(Harness::Codex, Format::Codex, found(&archive, 1, jsonl));
    add(
        Harness::Codex,
        Format::CodexArchive,
        found(&archive, 1, |n| ends(n, ".jsonl.zst")),
    );
    let db = context.data_home.join("opencode/opencode.db");
    if db.is_file() {
        add(Harness::Opencode, Format::Opencode, vec![db]);
    }
    let cursor = found(&home.join(".cursor/projects"), 4, jsonl);
    let transcripts = cursor
        .into_iter()
        .filter(|p| p.to_string_lossy().contains("/agent-transcripts/"));
    add(Harness::Cursor, Format::Cursor, transcripts.collect());
    out.extend(more_sources(home));
    out
}

/// Grok's, Pi's, Qwen Code's and Antigravity's transcripts.
fn more_sources(home: &Path) -> Vec<Source> {
    let jsonl = |name: &str| ends(name, ".jsonl");
    let mut out = Vec::new();
    let mut add = |harness, format, paths: Vec<PathBuf>| {
        out.extend(paths.into_iter().map(|path| source(harness, format, path)));
    };
    add(
        Harness::Grok,
        Format::Grok,
        found(&home.join(".grok/sessions"), 3, |n| {
            n == "chat_history.jsonl"
        }),
    );
    add(
        Harness::Pi,
        Format::Pi,
        found(&home.join(".pi/agent/sessions"), 3, jsonl),
    );
    let qwen = |n: &str| ends(n, ".json") || ends(n, ".jsonl");
    let chats: Vec<PathBuf> = found(&home.join(".qwen/tmp"), 3, qwen)
        .into_iter()
        .filter(|p| p.parent().is_some_and(|dir| dir.ends_with("chats")))
        .collect();
    add(Harness::Qwen, Format::Qwen, chats);
    for root in [".gemini/antigravity-cli", ".gemini/antigravity"] {
        let root = home.join(root);
        let dbs = found(&root.join("conversations"), 0, |n| ends(n, ".db"));
        add(Harness::Antigravity, Format::AntigravityDb, dbs);
        let history = root.join("history.jsonl");
        if history.is_file() {
            add(
                Harness::Antigravity,
                Format::AntigravityHistory,
                vec![history],
            );
        }
    }
    out
}

/// The modification time and length a source is keyed on: for a database,
/// its write-ahead log's too.
fn stamp(source: &Source) -> Option<(i64, u64)> {
    let meta = std::fs::metadata(&source.path).ok()?;
    let mut stamp = (meta.mtime(), meta.len());
    if matches!(source.format, Format::Opencode | Format::AntigravityDb) {
        let mut wal = source.path.clone().into_os_string();
        wal.push("-wal");
        if let Ok(log) = std::fs::metadata(&wal) {
            stamp = (stamp.0.max(log.mtime()), stamp.1.saturating_add(log.len()));
        }
    }
    Some(stamp)
}

/// Reads one source, from where `old` stopped where it can: the new entry,
/// whether anything was read, and what went wrong.
fn process(source: &Source, old: Option<&Entry>) -> (Entry, bool, Option<String>) {
    let Some((mtime, size)) = stamp(source) else {
        return (
            Entry::default(),
            false,
            Some("could not be looked at".into()),
        );
    };
    if let Some(old) = old.filter(|old| old.mtime == mtime && old.size == size) {
        return (old.clone(), false, None);
    }
    let resume = old.filter(|old| {
        source.format.appends()
            && size >= old.size
            && lines::continues(
                &source.path,
                Stop {
                    offset: old.offset,
                    print: old.print,
                    partial: false,
                },
            )
    });
    let mut sink = Sink {
        tally: resume.map(|old| old.tally.clone()).unwrap_or_default(),
        pending: resume.map(|old| old.pending.clone()).unwrap_or_default(),
    };
    let from = resume.map_or(0, |old| old.offset);
    let read = read(source, &mut sink, from, mtime);
    let (stop, error) = match read {
        Ok(stop) => (stop, None),
        Err(why) => (Stop::default(), Some(why)),
    };
    let entry = Entry {
        mtime,
        size,
        offset: stop.offset,
        print: stop.print,
        tally: sink.tally,
        pending: sink.pending,
    };
    (entry, true, error)
}

/// Reads one source into `sink` from byte `from`, dating undated events at
/// `at`.
fn read(source: &Source, sink: &mut Sink, from: u64, at: i64) -> Result<Stop, String> {
    let path = &source.path;
    let io = |error: std::io::Error| error.to_string();
    match source.format {
        Format::Claude => lines::read_from(path, from, |l| claude::line(sink, l, at)).map_err(io),
        Format::Codex => lines::read_from(path, from, |l| codex::line(sink, l, at)).map_err(io),
        Format::Grok => lines::read_from(path, from, |l| grok::line(sink, l, at)).map_err(io),
        Format::Cursor => lines::read_from(path, from, |l| cursor::line(sink, l, at)).map_err(io),
        Format::Pi => lines::read_from(path, from, |l| pi::line(sink, l, at)).map_err(io),
        Format::AntigravityHistory => {
            lines::read_from(path, from, |l| antigravity::history(sink, l, at)).map_err(io)
        }
        Format::CodexArchive => {
            let file = std::fs::File::open(path).map_err(io)?;
            let decoder =
                ruzstd::decoding::StreamingDecoder::new(file).map_err(|e| e.to_string())?;
            lines::read_stream(decoder, |l| codex::line(sink, l, at)).map_err(io)?;
            Ok(Stop::default())
        }
        Format::Qwen => {
            let text = sessions::util::read_capped(path, MAX_OBJECT).map_err(io)?;
            qwen::file(sink, &text, at);
            Ok(Stop::default())
        }
        Format::Opencode => opencode::read(path, sink)
            .map(|()| Stop::default())
            .map_err(|e| e.to_string()),
        Format::AntigravityDb => antigravity::read(path, sink, at)
            .map(|()| Stop::default())
            .map_err(|e| e.to_string()),
    }
}

/// The cache in `state_dir`.
fn load(state_dir: Option<&Path>) -> BTreeMap<String, Entry> {
    state_dir
        .map(|dir| dir.join(CACHE_FILE))
        .and_then(|path| sessions::util::read_capped(&path, MAX_CACHE).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Writes the cache, beside it first and then renamed over it.
fn save(state_dir: &Path, entries: &BTreeMap<String, Entry>) -> std::io::Result<()> {
    std::fs::create_dir_all(state_dir)?;
    let file = state_dir.join(CACHE_FILE);
    let partial = file.with_extension("json.partial");
    let text = serde_json::to_string(entries).map_err(std::io::Error::other)?;
    std::fs::write(&partial, text)?;
    std::fs::rename(&partial, &file)
}

/// Reads every source, `workers` at once, with the cache in `state_dir`.
#[must_use]
pub fn scan(sources: &[Source], state_dir: Option<&Path>, workers: usize) -> Scanned {
    let old = load(state_dir);
    let next = AtomicUsize::new(0);
    let (send, receive) = mpsc::channel();
    std::thread::scope(|scope| {
        for _ in 0..workers.clamp(1, 16) {
            let send = send.clone();
            let (next, old) = (&next, &old);
            scope.spawn(move || {
                for _ in 0..sources.len() {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(source) = sources.get(index) else {
                        break;
                    };
                    let key = source.path.to_string_lossy().into_owned();
                    let done = process(source, old.get(&key));
                    if send.send((index, key, done)).is_err() {
                        break;
                    }
                }
            });
        }
    });
    drop(send);
    let mut scanned = Scanned::default();
    let mut entries: BTreeMap<String, Entry> = BTreeMap::new();
    let mut changed = false;
    for (index, key, (entry, reread, error)) in receive.iter().take(sources.len()) {
        let Some(source) = sources.get(index) else {
            continue;
        };
        tally_one(&mut scanned, source, &entry, reread, error);
        changed |= reread;
        entries.insert(key, entry);
    }
    if let Some(dir) = state_dir
        && (changed || entries.len() != old.len())
        && let Err(error) = save(dir, &entries)
    {
        scanned.notes.push(Note {
            what: dir.join(CACHE_FILE).display().to_string(),
            detail: format!("not saved: {error}"),
        });
    }
    scanned
}

fn tally_one(
    scanned: &mut Scanned,
    source: &Source,
    entry: &Entry,
    reread: bool,
    error: Option<String>,
) {
    let count = scanned.sources.entry(source.harness).or_default();
    *count = count.saturating_add(1);
    if reread {
        let count = scanned.reread.entry(source.harness).or_default();
        *count = count.saturating_add(1);
    }
    if let Some(detail) = error {
        scanned.notes.push(Note {
            what: source.path.display().to_string(),
            detail,
        });
    }
    if entry.tally.dropped {
        scanned.notes.push(Note {
            what: source.path.display().to_string(),
            detail: "more events than are kept; the rest were not counted".into(),
        });
    }
    scanned
        .tallies
        .entry(source.harness)
        .or_default()
        .merge(&entry.tally);
}

/// What each harness's format does not record, so is not counted.
#[must_use]
pub fn gaps(harness: Harness) -> Vec<String> {
    let text: &[&str] = match harness {
        Harness::Claude => &[],
        Harness::Codex => {
            &["a Code Mode script's result is shared evenly among the tools it called"]
        }
        Harness::Opencode => &["tool definitions are not recorded"],
        Harness::Cursor => &[
            "results are not recorded",
            "lines carry no time: calls are dated by the transcript's last change",
            "tool definitions are not recorded",
        ],
        Harness::Grok => &[
            "lines carry no time: calls are dated by the transcript's last change",
            "tool definitions are not recorded",
        ],
        Harness::Pi | Harness::Qwen => &[
            "read by the documented shape: no transcript of it was on this machine to check against",
        ],
        Harness::Antigravity => &[
            "steps are protocol buffers: calls are found by their fields, results are not measured",
            "calls are dated by the conversation's last change",
            "tool definitions are not recorded",
        ],
        Harness::T3 | Harness::Freebuff => {
            &["keeps no transcripts of its own: the harnesses it runs write theirs"]
        }
    };
    text.iter().map(|line| (*line).to_owned()).collect()
}
