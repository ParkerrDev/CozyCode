//! Files with the same content: `disk.duplicates`.
//!
//! Files of at least a minimum size are grouped by length, then by a hash of
//! their first and last 64 KiB, then by a hash of the whole file (BLAKE3).
//! Hashes are kept in a cache keyed by device, inode, length and change time,
//! so a second scan reads only what changed. Hard links to one inode are one
//! file, not copies. Each set of copies is one candidate: every copy but the
//! one kept goes to the Trash.

use crate::walk::{self, Skips, Step};
use reclaim::{
    Action, Candidate, Confidence, Context, Evidence, Findings, Item, Kind, Refused, Risk, Scanner,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The scanner's name, and the first part of its candidates' ids.
pub const NAME: &str = "disk.duplicates";
/// Bytes hashed at each end of a file for the first pass.
const EDGE: u64 = 64 * 1024;
/// The cache file, in the state folder the integrator gives.
pub const CACHE_FILE: &str = "duplicate-hashes.json";
/// The most entries the hash cache keeps.
const MAX_CACHE_ENTRIES: usize = 500_000;
/// The largest cache file read back.
const MAX_CACHE_BYTES: u64 = 128 * 1024 * 1024;
/// The most reads one hash makes (of the read buffer's size).
const MAX_READS: u64 = 1 << 32;
/// The most copies listed in one set.
const MAX_COPIES: usize = 1_000;

/// What the integrator says about where to look and how far to go.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuplicatesConfig {
    /// Where to look. Empty means the home folder.
    pub roots: Vec<PathBuf>,
    /// The smallest file considered, in bytes.
    pub min_bytes: u64,
    /// Where the hash cache is kept (`duplicate-hashes.json`); none, no cache.
    pub state_dir: Option<PathBuf>,
    /// Copies the person chose to keep: in a set holding one, it is the one
    /// kept, whatever the usual order says.
    pub keep: Vec<PathBuf>,
    /// More folders to leave out.
    pub skip: Vec<PathBuf>,
    /// The most entries the walk visits.
    pub max_entries: usize,
    /// The most files considered (at least `min_bytes` long).
    pub max_files: usize,
    /// The most bytes read for hashing in one scan; what the cache already
    /// holds is not read again and does not count.
    pub max_hash_bytes: u64,
}

impl Default for DuplicatesConfig {
    /// The home folder, files of 1 MiB or more, no cache, two million
    /// entries, 200,000 files and 16 GiB read at most.
    fn default() -> Self {
        Self {
            roots: Vec::new(),
            min_bytes: 1024 * 1024,
            state_dir: None,
            keep: Vec::new(),
            skip: Vec::new(),
            max_entries: 2_000_000,
            max_files: 200_000,
            max_hash_bytes: 16 * 1024 * 1024 * 1024,
        }
    }
}

/// Finds files with the same content.
#[derive(Debug, Clone, Default)]
pub struct Duplicates {
    config: DuplicatesConfig,
}

impl Duplicates {
    #[must_use]
    pub fn new(config: DuplicatesConfig) -> Self {
        Self { config }
    }
}

impl Scanner for Duplicates {
    fn name(&self) -> &'static str {
        NAME
    }

    fn scan(&self, context: &Context) -> Findings {
        let mut findings = Findings::default();
        let files = gather(&self.config, context, &mut findings.notes);
        let cache_path = self
            .config
            .state_dir
            .as_ref()
            .map(|dir| dir.join(CACHE_FILE));
        let mut hasher = Hasher {
            old: cache_path.as_deref().map(load_cache).unwrap_or_default(),
            new: HashMap::new(),
            budget: self.config.max_hash_bytes,
            exhausted: false,
            too_large: 0,
            limit: self.config.max_hash_bytes,
        };
        let sets = find_sets(files, &mut hasher);
        if hasher.exhausted {
            findings.notes.push(format!(
                "Some files were not hashed: this scan reads at most {}, and the next goes on from the cache.",
                walk::human(self.config.max_hash_bytes)
            ));
        }
        if hasher.too_large > 0 {
            findings.notes.push(format!(
                "{} files longer than the {} a scan may read were not compared.",
                hasher.too_large,
                walk::human(self.config.max_hash_bytes)
            ));
        }
        if let Some(path) = cache_path
            && let Err(error) = save_cache(&path, &hasher.new)
        {
            findings
                .notes
                .push(format!("The hash cache could not be saved: {error}"));
        }
        for (hash, copies) in sets {
            if let Some(candidate) = candidate(
                &hash,
                copies,
                &self.config.keep,
                context,
                &mut findings.refused,
            ) {
                findings.candidates.push(candidate);
            }
        }
        findings
            .candidates
            .sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.id.cmp(&b.id)));
        findings
    }
}

/// One file the walk found.
#[derive(Debug, Clone, PartialEq, Eq)]
struct File {
    path: PathBuf,
    dev: u64,
    ino: u64,
    nlink: u64,
    len: u64,
    bytes: u64,
    mtime: i64,
    mtime_nsec: i64,
}

impl File {
    fn key(&self) -> CacheKey {
        CacheKey {
            dev: self.dev,
            ino: self.ino,
            len: self.len,
            mtime: self.mtime,
            mtime_nsec: self.mtime_nsec,
        }
    }
}

/// Every regular file at least `min_bytes` long, one path per inode.
fn gather(config: &DuplicatesConfig, context: &Context, notes: &mut Vec<String>) -> Vec<File> {
    let roots = if config.roots.is_empty() {
        vec![context.home.clone()]
    } else {
        config.roots.clone()
    };
    let skips = Skips::new(context, &config.skip);
    let mut by_inode: BTreeMap<(u64, u64), File> = BTreeMap::new();
    let mut full = false;
    for root in &roots {
        let end = walk::walk(
            context,
            root,
            &skips,
            config.max_entries,
            |path, _, meta| {
                if meta.is_file() && meta.len() >= config.min_bytes.max(1) {
                    if by_inode.len() >= config.max_files {
                        full = true;
                    } else {
                        let file = file_of(path, meta);
                        let slot = by_inode
                            .entry((file.dev, file.ino))
                            .or_insert_with(|| file.clone());
                        if file.path < slot.path {
                            *slot = file;
                        }
                    }
                }
                Step::Enter
            },
        );
        if end.truncated {
            notes.push(format!(
                "The walk of {} stopped at its bound; some files were not seen.",
                root.display()
            ));
        }
    }
    if full {
        notes.push(format!(
            "Only the first {} files were compared.",
            config.max_files
        ));
    }
    by_inode.into_values().collect()
}

fn file_of(path: &Path, meta: &std::fs::Metadata) -> File {
    File {
        path: path.to_path_buf(),
        dev: meta.dev(),
        ino: meta.ino(),
        nlink: meta.nlink(),
        len: meta.len(),
        bytes: meta.blocks().saturating_mul(512),
        mtime: meta.mtime(),
        mtime_nsec: meta.mtime_nsec(),
    }
}

/// Groups by length, then the edges' hash, then the whole file's: what is
/// left are the sets of two or more files with one content, by its hash.
fn find_sets(files: Vec<File>, hasher: &mut Hasher) -> BTreeMap<String, Vec<File>> {
    let mut by_len: BTreeMap<u64, Vec<File>> = BTreeMap::new();
    for file in files {
        by_len.entry(file.len).or_default().push(file);
    }
    let mut by_edges: BTreeMap<(u64, String), Vec<File>> = BTreeMap::new();
    for (len, group) in by_len.into_iter().filter(|(_, group)| group.len() > 1) {
        for file in group {
            if let Some(edges) = hasher.edges(&file) {
                by_edges.entry((len, edges)).or_default().push(file);
            }
        }
    }
    let mut sets: BTreeMap<String, Vec<File>> = BTreeMap::new();
    for ((_, edges), group) in by_edges.into_iter().filter(|(_, group)| group.len() > 1) {
        for file in group {
            // A file no longer than both edges was hashed whole already.
            let whole = if file.len <= EDGE.saturating_mul(2) {
                Some(edges.clone())
            } else {
                hasher.whole(&file)
            };
            if let Some(whole) = whole {
                sets.entry(whole).or_default().push(file);
            }
        }
    }
    sets.retain(|_, group| group.len() > 1);
    sets
}

/// Why the copy kept was chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Why {
    Chosen,
    Outside,
    Oldest,
    Shortest,
}

impl Why {
    fn text(self) -> &'static str {
        match self {
            Self::Chosen => "the person chose to keep it",
            Self::Outside => "it is the copy outside Downloads, the Trash and temporary folders",
            Self::Oldest => "it is the oldest copy",
            Self::Shortest => "it has the shortest path of the oldest copies",
        }
    }
}

/// The order copies are kept in: chosen by the person, outside a
/// throwaway folder, oldest, shortest path, then by name.
fn rank(file: &File, keep: &[PathBuf], home: &Path) -> (bool, bool, i64, usize, PathBuf) {
    (
        !keep.iter().any(|path| path == &file.path),
        throwaway(&file.path, home),
        file.mtime,
        file.path.as_os_str().len(),
        file.path.clone(),
    )
}

/// Picks the copy to keep, first in [`rank`]'s order, and says why.
fn keeper(mut copies: Vec<File>, keep: &[PathBuf], home: &Path) -> Option<(File, Why, Vec<File>)> {
    copies.sort_by_cached_key(|file| rank(file, keep, home));
    let mut rest = copies.into_iter();
    let kept = rest.next()?;
    let others: Vec<File> = rest.collect();
    let next = others.first()?;
    let (a, b) = (rank(&kept, keep, home), rank(next, keep, home));
    let why = if !a.0 && b.0 {
        Why::Chosen
    } else if !a.1 && b.1 {
        Why::Outside
    } else if a.2 < b.2 {
        Why::Oldest
    } else {
        Why::Shortest
    };
    Some((kept, why, others))
}

/// Whether a path is in Downloads, a Trash or a temporary folder. Inside
/// the home folder only the part below it is looked at.
fn throwaway(path: &Path, home: &Path) -> bool {
    let Ok(below) = path.strip_prefix(home) else {
        return path.starts_with("/tmp") || path.starts_with("/var/tmp");
    };
    below.components().any(|part| {
        let name = part.as_os_str().to_string_lossy().to_ascii_lowercase();
        matches!(
            name.as_str(),
            "downloads" | "trash" | ".trash" | "tmp" | "temp" | ".tmp"
        ) || name.starts_with(".trash-")
    })
}

fn candidate(
    hash: &str,
    copies: Vec<File>,
    keep: &[PathBuf],
    context: &Context,
    refused: &mut Vec<Refused>,
) -> Option<Candidate> {
    let count = copies.len().min(MAX_COPIES);
    let copies: Vec<File> = copies.into_iter().take(MAX_COPIES).collect();
    let (kept, why, others) = keeper(copies, keep, &context.home)?;
    let (items, linked) = offered(others, context, refused);
    if items.is_empty() {
        return None;
    }
    let bytes = items
        .iter()
        .fold(0_u64, |sum, item| sum.saturating_add(item.bytes));
    let name = kept
        .path
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    let mut evidence = vec![
        Evidence::fact(format!(
            "{count} files with the same content (BLAKE3 {})",
            hash.get(..16).unwrap_or(hash)
        )),
        Evidence::fact(format!(
            "{} wasted by {} copies beyond the one kept",
            walk::human(bytes),
            items.len()
        )),
        Evidence::at(
            format!("Keeps {}: {}", kept.path.display(), why.text()),
            kept.mtime,
        ),
    ];
    if linked > 0 {
        evidence.push(Evidence::fact(format!(
            "{linked} copies are hard links to other names, so moving them frees nothing: not offered"
        )));
    }
    Some(Candidate {
        id: format!("{NAME}:{hash}"),
        source: NAME.to_owned(),
        kind: Kind::Duplicate,
        title: format!("{count} copies of {name}"),
        detail: format!(
            "Keeps {}; the other copies go to the Trash.",
            kept.path.display()
        ),
        bytes,
        risk: Risk::Medium,
        confidence: Confidence::High,
        evidence,
        items,
    })
}

/// The copies that may go, as items sorted by path, and how many were left
/// out for being hard links.
fn offered(others: Vec<File>, context: &Context, refused: &mut Vec<Refused>) -> (Vec<Item>, usize) {
    let mut items = Vec::new();
    let mut linked = 0_usize;
    for file in others {
        if file.nlink > 1 {
            linked = linked.saturating_add(1);
            continue;
        }
        if let Err(refusal) = context.guard.allows_name(&file.path) {
            refused.push(Refused {
                what: file.path.display().to_string(),
                why: refusal.to_string(),
            });
            continue;
        }
        items.push(Item {
            key: file.path.display().to_string(),
            label: file.path.display().to_string(),
            bytes: file.bytes,
            modified: Some(file.mtime),
            action: Action::Trash { path: file.path },
        });
    }
    items.sort_by(|a, b| a.key.cmp(&b.key));
    (items, linked)
}

/// What identifies one version of one file in the cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
struct CacheKey {
    dev: u64,
    ino: u64,
    len: u64,
    mtime: i64,
    mtime_nsec: i64,
}

/// A file's hashes, as far as they were taken.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Hashes {
    edges: Option<String>,
    whole: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CacheEntry {
    #[serde(flatten)]
    key: CacheKey,
    #[serde(flatten)]
    hashes: Hashes,
}

/// Hashes files, from the cache when it can, within a budget of bytes read.
struct Hasher {
    old: HashMap<CacheKey, Hashes>,
    new: HashMap<CacheKey, Hashes>,
    budget: u64,
    /// Some file was left unhashed because the budget ran out.
    exhausted: bool,
    /// Files longer than the whole budget, which no scan can hash.
    too_large: usize,
    /// The budget a scan starts with.
    limit: u64,
}

/// Which hash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Which {
    Edges,
    Whole,
}

impl Hasher {
    fn edges(&mut self, file: &File) -> Option<String> {
        self.get(file, Which::Edges)
    }

    fn whole(&mut self, file: &File) -> Option<String> {
        self.get(file, Which::Whole)
    }

    fn get(&mut self, file: &File, which: Which) -> Option<String> {
        let key = file.key();
        let read = |hashes: &Hashes| match which {
            Which::Edges => hashes.edges.clone(),
            Which::Whole => hashes.whole.clone(),
        };
        let known = self
            .new
            .get(&key)
            .and_then(read)
            .or_else(|| self.old.get(&key).and_then(read));
        let value = if let Some(value) = known {
            value
        } else {
            let cost = match which {
                Which::Edges => file.len.min(EDGE.saturating_mul(2)),
                Which::Whole => file.len,
            };
            if cost > self.limit {
                self.too_large = self.too_large.saturating_add(1);
                return None;
            }
            if self.budget < cost {
                self.exhausted = true;
                return None;
            }
            let computed = match which {
                Which::Edges => hash_edges(&file.path, file.len),
                Which::Whole => hash_whole(&file.path, file.len),
            };
            let (value, read_bytes) = computed.ok()?;
            self.budget = self.budget.saturating_sub(read_bytes);
            value
        };
        if self.new.len() < MAX_CACHE_ENTRIES || self.new.contains_key(&key) {
            let old = self.old.get(&key).cloned().unwrap_or_default();
            let entry = self.new.entry(key).or_insert(old);
            match which {
                Which::Edges => entry.edges = Some(value.clone()),
                Which::Whole => entry.whole = Some(value.clone()),
            }
        }
        Some(value)
    }
}

/// Opens `path` to read without moving its access time, which is what tells
/// whether a file was ever opened. That needs the file to be the reader's
/// own; any other file is opened as usual.
fn open_quietly(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let noatime = i32::try_from(rustix::fs::OFlags::NOATIME.bits()).unwrap_or(0);
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(noatime)
        .open(path)
        .or_else(|_| std::fs::File::open(path))
}

/// The hash of the first and last [`EDGE`] bytes (all of a short file), and
/// how many bytes were read.
fn hash_edges(path: &Path, len: u64) -> std::io::Result<(String, u64)> {
    let mut file = open_quietly(path)?;
    let mut hasher = blake3::Hasher::new();
    if len <= EDGE.saturating_mul(2) {
        let read = feed(&mut file, &mut hasher, len)?;
        return Ok((hasher.finalize().to_hex().to_string(), read));
    }
    let head = feed(&mut file, &mut hasher, EDGE)?;
    file.seek(SeekFrom::Start(len.saturating_sub(EDGE)))?;
    let tail = feed(&mut file, &mut hasher, EDGE)?;
    hasher.update(&len.to_le_bytes());
    Ok((
        hasher.finalize().to_hex().to_string(),
        head.saturating_add(tail),
    ))
}

/// The hash of the whole file, and how many bytes were read.
fn hash_whole(path: &Path, len: u64) -> std::io::Result<(String, u64)> {
    let mut file = open_quietly(path)?;
    let mut hasher = blake3::Hasher::new();
    let read = feed(&mut file, &mut hasher, len)?;
    if read != len {
        return Err(std::io::Error::other(
            "the file changed length while it was read",
        ));
    }
    Ok((hasher.finalize().to_hex().to_string(), read))
}

/// Feeds up to `limit` bytes of `file` to `hasher`, and says how many.
fn feed(file: &mut std::fs::File, hasher: &mut blake3::Hasher, limit: u64) -> std::io::Result<u64> {
    let mut buffer = vec![0_u8; 256 * 1024];
    let mut done = 0_u64;
    for _ in 0..MAX_READS {
        let want = usize::try_from(limit.saturating_sub(done))
            .unwrap_or(usize::MAX)
            .min(buffer.len());
        if want == 0 {
            break;
        }
        let Some(slot) = buffer.get_mut(..want) else {
            break;
        };
        let got = file.read(slot)?;
        if got == 0 {
            break;
        }
        hasher.update(slot.get(..got).unwrap_or_default());
        done = done.saturating_add(u64::try_from(got).unwrap_or(u64::MAX));
    }
    Ok(done)
}

fn load_cache(path: &Path) -> HashMap<CacheKey, Hashes> {
    let fits = std::fs::metadata(path).is_ok_and(|meta| meta.len() <= MAX_CACHE_BYTES);
    if !fits {
        return HashMap::new();
    }
    let Ok(text) = std::fs::read(path) else {
        return HashMap::new();
    };
    let entries: Vec<CacheEntry> = serde_json::from_slice(&text).unwrap_or_default();
    entries
        .into_iter()
        .take(MAX_CACHE_ENTRIES)
        .map(|entry| (entry.key, entry.hashes))
        .collect()
}

/// Writes what this scan hashed or used, so what was not seen drops out.
fn save_cache(path: &Path, hashes: &HashMap<CacheKey, Hashes>) -> std::io::Result<()> {
    let mut entries: Vec<CacheEntry> = hashes
        .iter()
        .map(|(key, hashes)| CacheEntry {
            key: *key,
            hashes: hashes.clone(),
        })
        .collect();
    entries.sort_by_key(|entry| (entry.key.dev, entry.key.ino));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_vec(&entries).map_err(std::io::Error::other)?;
    let temporary = path.with_extension("json.new");
    std::fs::write(&temporary, text)?;
    std::fs::rename(&temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: usize = 1024 * 1024;

    #[test]
    fn hashing_leaves_the_access_time_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file");
        std::fs::write(&path, b"some bytes").unwrap();
        let long_ago = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        let times = std::fs::FileTimes::new().set_accessed(long_ago);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(times)
            .unwrap();
        hash_whole(&path, 10).unwrap();
        hash_edges(&path, 10).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().atime(), 1_000_000);
    }

    fn content(seed: u8, len: usize) -> Vec<u8> {
        (0..len)
            .map(|index| seed.wrapping_add(u8::try_from(index % 251).unwrap()))
            .collect()
    }

    fn setup() -> (tempfile::TempDir, Context) {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        for folder in ["Documents", "Downloads", "Pictures", ".cache", "code/.git"] {
            std::fs::create_dir_all(home.join(folder)).unwrap();
        }
        let context = Context::under(&home, 1_000_000).unwrap();
        (dir, context)
    }

    fn write(context: &Context, name: &str, data: &[u8]) -> PathBuf {
        let path = context.home.join(name);
        std::fs::write(&path, data).unwrap();
        path
    }

    fn config(context: &Context) -> DuplicatesConfig {
        DuplicatesConfig {
            state_dir: Some(context.state_home.join("disk")),
            ..DuplicatesConfig::default()
        }
    }

    #[test]
    fn copies_are_found_and_the_one_outside_downloads_is_kept() {
        let (_dir, context) = setup();
        let data = content(1, 3 * MIB);
        let kept = write(&context, "Documents/report.pdf", &data);
        let copy = write(&context, "Downloads/report.pdf", &data);
        write(&context, "Pictures/report-copy.pdf", &data);
        // Same length, same edges, different middle: not a copy.
        let mut other = data.clone();
        other[MIB] ^= 0xff;
        write(&context, "Pictures/almost.pdf", &other);
        // Ignored places and small files.
        write(&context, ".cache/report.pdf", &data);
        write(&context, "code/.git/report.pdf", &data);
        write(&context, "Documents/small", &content(1, 1000));
        write(&context, "Pictures/small", &content(1, 1000));

        let findings = Duplicates::new(config(&context)).scan(&context);
        assert_eq!(findings.candidates.len(), 1, "{findings:?}");
        let found = &findings.candidates[0];
        assert!(found.id.starts_with("disk.duplicates:"));
        assert_eq!(found.kind, Kind::Duplicate);
        assert_eq!(found.items.len(), 2);
        assert!(
            found.detail.contains(&kept.display().to_string()),
            "{}",
            found.detail
        );
        assert!(
            found
                .items
                .iter()
                .any(|item| item.action == Action::Trash { path: copy.clone() })
        );
        assert_eq!(found.bytes, found.item_bytes());
        assert!(
            found
                .evidence
                .iter()
                .any(|fact| fact.fact.contains("3 files"))
        );
    }

    #[test]
    fn hard_links_are_one_file_and_are_never_offered() {
        let (_dir, context) = setup();
        let data = content(2, 2 * MIB);
        let first = write(&context, "Documents/a.bin", &data);
        std::fs::hard_link(&first, context.home.join("Documents/a-link.bin")).unwrap();
        let findings = Duplicates::new(config(&context)).scan(&context);
        assert!(findings.candidates.is_empty(), "{findings:?}");
        // A real copy, kept by choice: the only other is a hard link, so
        // there is nothing to offer.
        let second = write(&context, "Pictures/a.bin", &data);
        let mut chosen = config(&context);
        chosen.keep = vec![second];
        assert_eq!(Duplicates::new(chosen).scan(&context).candidates, []);
    }

    #[test]
    fn a_copy_the_person_chose_is_kept() {
        let (_dir, context) = setup();
        let data = content(4, 2 * MIB);
        write(&context, "Documents/b.bin", &data);
        let chosen_path = write(&context, "Downloads/b.bin", &data);
        let mut chosen = config(&context);
        chosen.keep = vec![chosen_path.clone()];
        let findings = Duplicates::new(chosen).scan(&context);
        let found = &findings.candidates[0];
        assert!(found.detail.contains(&chosen_path.display().to_string()));
        assert!(
            found
                .evidence
                .iter()
                .any(|fact| fact.fact.contains("chose"))
        );
        assert_eq!(found.items.len(), 1);
    }

    #[test]
    fn a_second_scan_is_answered_from_the_cache() {
        let (_dir, context) = setup();
        let data = content(3, 2 * MIB);
        write(&context, "Documents/x.bin", &data);
        write(&context, "Pictures/x.bin", &data);
        let first = Duplicates::new(config(&context)).scan(&context);
        let cache = context.state_home.join("disk").join(CACHE_FILE);
        assert!(cache.exists());
        let mut starved = config(&context);
        starved.max_hash_bytes = 0;
        let second = Duplicates::new(starved).scan(&context);
        assert_eq!(first.candidates, second.candidates);
        assert!(second.notes.is_empty(), "{:?}", second.notes);
    }

    #[test]
    fn the_keeper_order_is_outside_then_oldest_then_shortest() {
        let file = |path: &str, mtime| File {
            path: path.into(),
            dev: 1,
            ino: 0,
            nlink: 1,
            len: 1,
            bytes: 1,
            mtime,
            mtime_nsec: 0,
        };
        let (kept, why, _) = keeper(
            vec![file("/h/Downloads/a", 1), file("/h/b/a", 5)],
            &[],
            Path::new("/h"),
        )
        .unwrap();
        assert_eq!((kept.path.to_str(), why), (Some("/h/b/a"), Why::Outside));
        let (kept, why, _) = keeper(
            vec![file("/h/x/a", 5), file("/h/longer/a", 1)],
            &[],
            Path::new("/h"),
        )
        .unwrap();
        assert_eq!(
            (kept.path.to_str(), why),
            (Some("/h/longer/a"), Why::Oldest)
        );
        let (kept, why, _) = keeper(
            vec![file("/h/longer/a", 1), file("/h/x/a", 1)],
            &[],
            Path::new("/h"),
        )
        .unwrap();
        assert_eq!((kept.path.to_str(), why), (Some("/h/x/a"), Why::Shortest));
    }
}
