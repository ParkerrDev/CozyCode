//! disktree's report of a folder: the tree to a depth, the largest children
//! at each level, what each is, the free space, and how fresh it is.
//!
//! The scan is disktree's own (`disktree-scanner`), through the cache the
//! disktree app and `disktree-cli` share (`~/.cache/disktree/scan-cache.redb`
//! by default), so what the person last saw in the app is what an agent sees.
//! A fresh cached scan is answered at once; a stale one is answered at once
//! too when [`ReportOptions::accept_stale`] says so, and otherwise the folder
//! is walked again, which writes the new scan back into the same cache.

use crate::classify::{Category, Reclaim, category_of_name, reclaim_of};
use disktree_scanner as dt;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The version of [`DiskReport`]'s shape; disktree-cli's JSON output is at 1 too.
pub const SCHEMA_VERSION: u32 = 1;
/// The deepest a report goes below its root.
pub const MAX_DEPTH: usize = 8;
/// The most children a report lists for one folder.
pub const MAX_TOP: usize = 100;
/// The most nodes in one report, all levels together.
pub const MAX_NODES: usize = 20_000;
/// The most children of one folder that are counted for `omitted`.
const MAX_COUNTED: usize = 10_000_000;
/// The most scanner events one report waits through.
const MAX_EVENTS: usize = 50_000_000;
/// How long past the deadline a finished walk is given to reach the cache.
const PERSIST_GRACE: Duration = Duration::from_secs(60);
/// The most names down the largest children an unknown folder is judged by.
const DOMINANT_LEVELS: usize = 3;

/// Which cache the scan reads and writes.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "cache", content = "path", rename_all = "kebab-case")]
pub enum Cache {
    /// disktree's own, where the app keeps it: `$XDG_CACHE_HOME/disktree`.
    #[default]
    Disktree,
    /// A cache file of its own, for tests and for a separate store.
    At(PathBuf),
    /// No cache: every report walks the folder.
    None,
}

/// What to report on, and how much of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportOptions {
    /// The folder, absolute.
    pub root: PathBuf,
    /// Levels below the root to list (at most [`MAX_DEPTH`]).
    pub depth: usize,
    /// Children listed per folder, largest first (at most [`MAX_TOP`]).
    pub top: usize,
    /// Which cache to use.
    pub cache: Cache,
    /// Answer from a complete cached scan even when it is older than
    /// disktree's 15 minutes, instead of walking again.
    pub accept_stale: bool,
    /// List hidden entries too.
    pub include_hidden: bool,
    /// How long to wait for a walk before answering with what there is.
    pub timeout_seconds: u64,
}

impl ReportOptions {
    /// Two levels, ten children each, disktree's cache, stale answers
    /// accepted, hidden entries listed, five minutes at most.
    #[must_use]
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            depth: 2,
            top: 10,
            cache: Cache::Disktree,
            accept_stale: true,
            include_hidden: true,
            timeout_seconds: 300,
        }
    }
}

/// Why there is no report.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0} is not an absolute path to a folder: {1}")]
    Root(PathBuf, String),
    #[error("disktree's scanner could not start: {0}")]
    Scanner(std::io::Error),
    #[error("the scan of {0} failed: {1}")]
    Scan(PathBuf, String),
    #[error("the scan of {0} gave nothing in {1} seconds")]
    Timeout(PathBuf, u64),
}

/// How fresh the numbers are, as disktree-cli says it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Freshness {
    /// `fresh` (cached, within 15 minutes), `stale` (cached, older), `partial`
    /// (only some folders cached) or `live` (walked just now).
    pub status: String,
    /// When the newest part was scanned, in seconds since the epoch.
    pub scanned_at: Option<u64>,
    /// How long ago that was, in seconds.
    pub age_seconds: Option<u64>,
    /// Folders older than the cache's 15 minutes (or missing, when partial).
    pub stale_dirs: Option<u32>,
}

/// Where the scan was kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Storage {
    /// `persistent`, `temp-db`, `in-memory` or `streaming`.
    pub mode: String,
    /// Why the scanner did not use the cache file, if it did not: another
    /// program holding it, a full disk.
    pub fallback: Option<String>,
}

/// The filesystem's size and free space, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Space {
    pub total: u64,
    pub free: u64,
    /// What an ordinary user may still write.
    pub available: u64,
}

/// What the scan covered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stats {
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
    pub apparent_bytes: u64,
    /// Entries that could not be read.
    pub errors: u64,
    pub duration_ms: u64,
}

/// What a node is on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NodeKind {
    Directory,
    File,
    Symlink,
    Other,
}

/// One file or folder, with its largest children.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Node {
    pub name: String,
    pub path: PathBuf,
    pub kind: NodeKind,
    /// Bytes allocated on disk, which is what removing it frees (hard links
    /// counted once).
    pub bytes: u64,
    /// The files' lengths added up.
    pub apparent_bytes: u64,
    /// Files at or below it.
    pub files: u64,
    /// Folders below it.
    pub dirs: u32,
    /// When it last changed, in seconds since the epoch.
    pub modified: i64,
    /// Whether something in it could not be read, so the numbers are a floor.
    pub read_error: bool,
    pub hidden: bool,
    /// What disktree would colour it.
    pub category: Category,
    /// Why its space can be had back, when disktree would hatch it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reclaim: Option<Reclaim>,
    /// Children not listed: past the top N, or past the depth.
    pub omitted: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Node>,
}

/// disktree's report of a folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskReport {
    pub schema_version: u32,
    pub root: PathBuf,
    pub freshness: Freshness,
    pub storage: Storage,
    pub space: Option<Space>,
    pub stats: Stats,
    /// False when the walk ran out of time and this is what it had so far.
    pub complete: bool,
    pub tree: Node,
}

/// Reports on `options.root`.
///
/// # Errors
/// When the root is not a folder, the scanner cannot start, or the scan
/// fails or gives nothing in time.
pub fn report(options: &ReportOptions) -> Result<DiskReport, Error> {
    let root = checked_root(&options.root)?;
    let scanner = dt::Scanner::new(storage_mode(&options.cache), dt::CachePolicy::default())
        .map_err(Error::Scanner)?;
    let scan = dt::ScanOptions {
        include_hidden: options.include_hidden,
        ..dt::ScanOptions::default()
    };
    let session = scanner
        .open_with(
            dt::HostKey::Local,
            root.clone(),
            scan,
            dt::CachePolicy::default(),
        )
        .map_err(|error| Error::Scan(root.clone(), error.to_string()))?;
    let deadline = Duration::from_secs(options.timeout_seconds.max(1));
    let (snapshot, complete) = wait(&session, &root, options.accept_stale, deadline)?;
    let shape = Shape {
        depth: options.depth.min(MAX_DEPTH),
        top: options.top.clamp(1, MAX_TOP),
        include_hidden: options.include_hidden,
    };
    Ok(DiskReport {
        schema_version: SCHEMA_VERSION,
        root: snapshot.arena.root_path().to_path_buf(),
        freshness: freshness(&snapshot.freshness, dt::unix_now()),
        storage: Storage {
            mode: mode_name(snapshot.storage_mode).to_owned(),
            fallback: snapshot.fallback_reason.as_ref().map(fallback_text),
        },
        space: dt::space_info(&root).ok().map(|space| Space {
            total: space.total,
            free: space.free,
            available: space.available,
        }),
        stats: Stats {
            files: snapshot.stats.files,
            dirs: snapshot.stats.dirs,
            bytes: snapshot.stats.allocated_bytes,
            apparent_bytes: snapshot.stats.apparent_bytes,
            errors: snapshot.stats.errors,
            duration_ms: snapshot.stats.duration_ms,
        },
        complete,
        tree: tree(&snapshot.arena, shape),
    })
}

/// One folder's children by size, `depth` levels down, from the same scan
/// and cache as [`report`].
///
/// # Errors
/// As [`report`].
pub fn inspect(path: &Path, depth: usize) -> Result<Node, Error> {
    let mut options = ReportOptions::new(path);
    options.depth = depth;
    options.top = 25;
    report(&options).map(|report| report.tree)
}

fn checked_root(root: &Path) -> Result<PathBuf, Error> {
    if !root.is_absolute() {
        return Err(Error::Root(root.to_path_buf(), "not absolute".to_owned()));
    }
    let real = root
        .canonicalize()
        .map_err(|error| Error::Root(root.to_path_buf(), error.to_string()))?;
    if !real.is_dir() {
        return Err(Error::Root(root.to_path_buf(), "not a folder".to_owned()));
    }
    Ok(real)
}

fn storage_mode(cache: &Cache) -> dt::StorageMode {
    match cache {
        Cache::Disktree => dt::StorageMode::Auto,
        Cache::At(path) => dt::StorageMode::Persistent {
            path: path.clone(),
            strict: false,
        },
        Cache::None => dt::StorageMode::InMemory,
    }
}

/// Waits for a snapshot good enough to answer with, or for the deadline,
/// and says whether what it has is complete.
///
/// A walk's live snapshot comes before the scanner writes it to the cache,
/// so after one the wait goes on until the scanner says it has finished
/// (with [`PERSIST_GRACE`] past the deadline for that): otherwise the next
/// report, or the disktree app, would find the cache without it.
fn wait(
    session: &dt::ScanSession,
    root: &Path,
    accept_stale: bool,
    limit: Duration,
) -> Result<(dt::ScanSnapshot, bool), Error> {
    let started = Instant::now();
    let mut latest: Option<dt::ScanSnapshot> = None;
    let mut live: Option<dt::ScanSnapshot> = None;
    let mut failure: Option<String> = None;
    for _ in 0..MAX_EVENTS {
        let until = if live.is_some() {
            limit.saturating_add(PERSIST_GRACE)
        } else {
            limit
        };
        let left = until.saturating_sub(started.elapsed());
        if left.is_zero() {
            break;
        }
        match session.recv_timeout(left) {
            Ok(dt::ScanEvent::Snapshot(snapshot)) => {
                if matches!(snapshot.freshness, dt::Freshness::Live { .. }) {
                    live = Some(snapshot);
                } else if good_enough(&snapshot.freshness, accept_stale) {
                    session.cancel();
                    return Ok((snapshot, true));
                } else {
                    latest = Some(snapshot);
                }
            }
            Ok(dt::ScanEvent::Error { message }) => failure = Some(message),
            Ok(dt::ScanEvent::Finished) | Err(_) => break,
            Ok(_) => {}
        }
    }
    session.cancel();
    match (live, latest, failure) {
        (Some(snapshot), _, _) => Ok((snapshot, true)),
        (None, Some(snapshot), _) => Ok((snapshot, false)),
        (None, None, Some(message)) => Err(Error::Scan(root.to_path_buf(), message)),
        (None, None, None) => Err(Error::Timeout(root.to_path_buf(), limit.as_secs())),
    }
}

/// Whether a cached snapshot answers the question as it stands.
fn good_enough(freshness: &dt::Freshness, accept_stale: bool) -> bool {
    match freshness {
        dt::Freshness::Fresh { .. } | dt::Freshness::Live { .. } => true,
        dt::Freshness::Stale { .. } => accept_stale,
        dt::Freshness::Partial { .. } => false,
    }
}

fn freshness(freshness: &dt::Freshness, now: u64) -> Freshness {
    let age = |at: u64| Some(now.saturating_sub(at));
    let (status, scanned_at, stale_dirs) = match freshness {
        dt::Freshness::Fresh { newest_at, .. } => ("fresh", Some(*newest_at), Some(0)),
        dt::Freshness::Stale {
            newest_at,
            stale_dirs,
            ..
        } => ("stale", Some(*newest_at), Some(*stale_dirs)),
        dt::Freshness::Partial {
            newest_at,
            missing_dirs,
            ..
        } => ("partial", *newest_at, Some(*missing_dirs)),
        dt::Freshness::Live { scanned_at } => ("live", Some(*scanned_at), Some(0)),
    };
    Freshness {
        status: status.to_owned(),
        scanned_at,
        age_seconds: scanned_at.and_then(age),
        stale_dirs,
    }
}

fn mode_name(mode: dt::ActiveStorageMode) -> &'static str {
    match mode {
        dt::ActiveStorageMode::Persistent => "persistent",
        dt::ActiveStorageMode::TempDb => "temp-db",
        dt::ActiveStorageMode::InMemory => "in-memory",
        dt::ActiveStorageMode::Streaming => "streaming",
    }
}

fn fallback_text(reason: &dt::FallbackReason) -> String {
    match reason {
        dt::FallbackReason::LowDiskSpace {
            available,
            required,
        } => format!("too little free space for the cache: {available} bytes of {required}"),
        dt::FallbackReason::DiskFull => "the disk is full".to_owned(),
        dt::FallbackReason::ReadOnlyFilesystem => {
            "the cache is on a read-only filesystem".to_owned()
        }
        dt::FallbackReason::PermissionDenied => {
            "the cache could not be opened: permission denied".to_owned()
        }
        dt::FallbackReason::DatabaseUnavailable { detail } => {
            format!("the cache could not be opened: {detail}")
        }
    }
}

/// How much of the tree a report lists.
#[derive(Debug, Clone, Copy)]
struct Shape {
    depth: usize,
    top: usize,
    include_hidden: bool,
}

/// A node waiting for its children, in the flat list a tree is built from.
struct Flat {
    id: dt::NodeId,
    depth: usize,
    parent: Option<usize>,
    node: Node,
}

/// Lists the arena breadth first into a flat list, then folds it into a
/// tree from the end, so neither half recurses.
fn tree(arena: &dt::TreeArena, shape: Shape) -> Node {
    let root = arena.root();
    let category = category_of_name(arena.name(root)).unwrap_or_default();
    let reclaim = reclaim_of(arena.name(root), Category::Other, |_| false);
    let mut flat = vec![Flat {
        id: root,
        depth: 0,
        parent: None,
        node: node(arena, root, category, reclaim),
    }];
    for index in 0..MAX_NODES {
        let Some(entry) = flat.get(index) else { break };
        let (id, depth) = (entry.id, entry.depth);
        let (category, reclaim) = (entry.node.category, entry.node.reclaim);
        let kids = visible_children(arena, id, shape.include_hidden);
        let space_left = MAX_NODES.saturating_sub(flat.len());
        let listed = if depth < shape.depth {
            shape.top.min(space_left)
        } else {
            0
        };
        let mut taken = 0_usize;
        for kid in kids.iter().copied().take(listed) {
            let (kid_category, kid_reclaim) = kind_of(arena, id, kid, (category, reclaim), depth);
            flat.push(Flat {
                id: kid,
                depth: depth.saturating_add(1),
                parent: Some(index),
                node: node(arena, kid, kid_category, kid_reclaim),
            });
            taken = taken.saturating_add(1);
        }
        if let Some(entry) = flat.get_mut(index) {
            let omitted = kids.len().saturating_sub(taken);
            entry.node.omitted = u64::try_from(omitted).unwrap_or(u64::MAX);
        }
    }
    fold(flat)
}

/// Moves every node into its parent, last first, so each parent has all its
/// children by the time it is moved itself.
fn fold(mut flat: Vec<Flat>) -> Node {
    for index in (1..flat.len()).rev() {
        let Some(entry) = flat.get_mut(index) else {
            continue;
        };
        let mut node = std::mem::replace(&mut entry.node, empty_node());
        node.children.reverse();
        let Some(parent) = entry.parent.and_then(|parent| flat.get_mut(parent)) else {
            continue;
        };
        parent.node.children.push(node);
    }
    let mut root = flat
        .into_iter()
        .next()
        .map_or_else(empty_node, |entry| entry.node);
    root.children.reverse();
    root
}

fn empty_node() -> Node {
    Node {
        name: String::new(),
        path: PathBuf::new(),
        kind: NodeKind::Other,
        bytes: 0,
        apparent_bytes: 0,
        files: 0,
        dirs: 0,
        modified: 0,
        read_error: false,
        hidden: false,
        category: Category::Other,
        reclaim: None,
        omitted: 0,
        children: Vec::new(),
    }
}

/// The children of `id` the report may list, largest first as the scanner
/// sorted them.
fn visible_children(
    arena: &dt::TreeArena,
    id: dt::NodeId,
    include_hidden: bool,
) -> Vec<dt::NodeId> {
    if !arena.node(id).is_dir() {
        return Vec::new();
    }
    arena
        .children(id)
        .take(MAX_COUNTED)
        .filter(|&kid| include_hidden || !arena.node(kid).hidden())
        .collect()
}

/// What a child is, given its parent: its own name wins, then the shape of
/// a git store, then (just below the root) what fills it; otherwise it takes
/// its parent's. A file always takes its parent's.
fn kind_of(
    arena: &dt::TreeArena,
    parent: dt::NodeId,
    kid: dt::NodeId,
    inherited: (Category, Option<Reclaim>),
    depth: usize,
) -> (Category, Option<Reclaim>) {
    let (category, reclaim) = inherited;
    if !arena.node(kid).is_dir() {
        return (category, reclaim);
    }
    let name = arena.name(kid);
    let has_sibling = |wanted: &str| has_child(arena, parent, wanted);
    let own = category_of_name(name)
        .or_else(|| is_git_store(arena, kid).then_some(Category::Git))
        .or_else(|| {
            if depth == 0 {
                dominant_category(arena, kid)
            } else {
                None
            }
        })
        .unwrap_or(category);
    (
        own,
        reclaim.or_else(|| reclaim_of(name, category, has_sibling)),
    )
}

fn has_child(arena: &dt::TreeArena, id: dt::NodeId, wanted: &str) -> bool {
    arena
        .children(id)
        .take(MAX_COUNTED)
        .any(|kid| arena.name(kid) == wanted)
}

/// A git object store by its shape: `objects`, `refs` and `HEAD`.
fn is_git_store(arena: &dt::TreeArena, id: dt::NodeId) -> bool {
    ["objects", "refs", "HEAD"]
        .iter()
        .all(|wanted| has_child(arena, id, wanted))
}

/// The first recognisable folder name down the largest children.
fn dominant_category(arena: &dt::TreeArena, id: dt::NodeId) -> Option<Category> {
    let mut current = id;
    for _ in 0..DOMINANT_LEVELS {
        let mut folders = arena
            .children(current)
            .take(MAX_COUNTED)
            .filter(|&kid| arena.node(kid).is_dir());
        let found = folders.clone().find_map(|kid| {
            category_of_name(arena.name(kid))
                .or_else(|| is_git_store(arena, kid).then_some(Category::Git))
        });
        if found.is_some() {
            return found;
        }
        current = folders.next()?;
    }
    None
}

fn node(
    arena: &dt::TreeArena,
    id: dt::NodeId,
    category: Category,
    reclaim: Option<Reclaim>,
) -> Node {
    let entry = arena.node(id);
    Node {
        name: arena.name(id).to_owned(),
        path: arena.path_of(id),
        kind: match entry.kind() {
            dt::NodeKind::Directory => NodeKind::Directory,
            dt::NodeKind::File => NodeKind::File,
            dt::NodeKind::Symlink => NodeKind::Symlink,
            dt::NodeKind::Other => NodeKind::Other,
        },
        bytes: entry.effective_allocated_bytes(),
        apparent_bytes: entry.effective_apparent_bytes(),
        files: entry.files,
        dirs: entry.dirs,
        modified: entry.modified,
        read_error: entry.read_error(),
        hidden: entry.hidden(),
        category,
        reclaim,
        omitted: 0,
        children: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree_on_disk() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("proj/target/debug")).unwrap();
        std::fs::write(root.join("proj/Cargo.toml"), b"[package]").unwrap();
        std::fs::write(root.join("proj/target/debug/big"), vec![7_u8; 300_000]).unwrap();
        std::fs::create_dir_all(root.join("Downloads")).unwrap();
        std::fs::write(root.join("Downloads/a.iso"), vec![1_u8; 200_000]).unwrap();
        for index in 0..5 {
            std::fs::write(root.join(format!("small{index}")), vec![2_u8; 5_000]).unwrap();
        }
        dir
    }

    fn options(root: &Path, cache: &Path) -> ReportOptions {
        let mut options = ReportOptions::new(root);
        options.cache = Cache::At(cache.join("scan-cache.redb"));
        options.depth = 3;
        options.top = 3;
        options.timeout_seconds = 60;
        options
    }

    #[test]
    fn a_report_lists_the_largest_children_and_classifies_them() {
        let dir = tree_on_disk();
        let cache = tempfile::tempdir().unwrap();
        let report = report(&options(dir.path(), cache.path())).unwrap();
        assert_eq!(report.schema_version, SCHEMA_VERSION);
        assert!(report.complete);
        let tree = &report.tree;
        assert_eq!(tree.children.len(), 3);
        assert_eq!(tree.omitted, 4);
        let first = &tree.children[0];
        assert_eq!(first.name, "proj");
        assert_eq!(first.category, Category::Other);
        let target = first
            .children
            .iter()
            .find(|kid| kid.name == "target")
            .unwrap();
        assert_eq!(target.reclaim, Some(Reclaim::BuildOutput));
        let downloads = &tree.children[1];
        assert_eq!(downloads.category, Category::Documents);
        assert!(tree.bytes >= first.bytes.saturating_add(downloads.bytes));
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["tree"]["children"][1]["category"], "documents");
    }

    #[test]
    fn a_second_report_comes_from_the_cache_and_depth_is_bounded() {
        let dir = tree_on_disk();
        let cache = tempfile::tempdir().unwrap();
        let mut options = options(dir.path(), cache.path());
        report(&options).unwrap();
        options.depth = 0;
        let again = report(&options).unwrap();
        assert_eq!(again.tree.children, []);
        assert!(again.tree.omitted >= 7);
        assert_eq!(again.freshness.status, "fresh");
        assert!(cache.path().join("scan-cache.redb").exists());
    }

    #[test]
    fn inspecting_a_file_or_a_relative_path_is_an_error() {
        let dir = tree_on_disk();
        let file = dir.path().join("small0");
        assert!(matches!(inspect(&file, 1), Err(Error::Root(..))));
        assert!(matches!(
            inspect(Path::new("relative"), 1),
            Err(Error::Root(..))
        ));
    }

    #[test]
    fn folding_keeps_children_in_order() {
        let mut flat = Vec::new();
        for (index, name) in ["root", "a", "b", "a1"].iter().enumerate() {
            let mut node = empty_node();
            node.name = (*name).to_owned();
            let parent = [None, Some(0), Some(0), Some(1)][index];
            flat.push((node, parent));
        }
        let arena = dt::TreeArena::new(PathBuf::from("/x"), "x");
        let root_id = arena.root();
        let flat = flat
            .into_iter()
            .map(|(node, parent)| Flat {
                id: root_id,
                depth: 0,
                parent,
                node,
            })
            .collect();
        let root = fold(flat);
        let names: Vec<_> = root.children.iter().map(|kid| kid.name.as_str()).collect();
        assert_eq!(names, ["a", "b"]);
        assert_eq!(root.children[0].children[0].name, "a1");
    }
}
