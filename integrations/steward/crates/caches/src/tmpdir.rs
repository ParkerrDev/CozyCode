//! The `tmpdir` rule: entries directly in the temporary directory that, with
//! everything in them, last changed at least `tmpdir_age_hours` ago.
//!
//! An entry is refused when it is a link, is or holds another user's file, a
//! socket, a pipe, a device or a mount point, is on another filesystem, holds
//! anything recent or a Git repository, or a running process uses it. Names
//! the system manages (`systemd-private-*`, `.X11-unix` and the like) are
//! left alone without a look. What this cannot see: a program that will use
//! a path later without holding it open now.

use crate::procs::{self, ProcsError, Snapshot};
use crate::rules::{Rules, TMPDIR_RULE_ID};
use crate::tree;
use reclaim::{
    Action, Candidate, Confidence, Context, Evidence, Findings, Item, Kind, Refused, Risk,
};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};

/// Names the system manages, left alone.
const MANAGED: [&str; 9] = [
    ".X11-unix",
    ".ICE-unix",
    ".XIM-unix",
    ".font-unix",
    ".Test-unix",
    ".X*-lock",
    "systemd-private-*",
    "snap-private-tmp",
    "tmux-*",
];
/// The most entries of the temporary directory looked at.
const MAX_ENTRIES: usize = 100_000;
/// The most entries looked at inside one entry.
const MAX_INSIDE: usize = 200_000;
/// The deepest a look inside one entry goes.
const MAX_DEPTH: usize = 64;
/// The most mount points read.
const MAX_MOUNTS: usize = 100_000;

/// What every entry is held to.
struct Policy {
    uid: u32,
    dev: u64,
    cutoff: i64,
    mounts: Vec<PathBuf>,
}

/// Adds the `tmpdir` candidate, or why not, to `findings`.
pub(crate) fn scan(
    tmp: &Path,
    rules: &Rules,
    context: &Context,
    snapshot: Result<Snapshot, ProcsError>,
    findings: &mut Findings,
) {
    let refuse_rule = |findings: &mut Findings, why: String| {
        findings.refused.push(Refused {
            what: format!("rule {TMPDIR_RULE_ID}"),
            why,
        });
    };
    let real = match prepare(tmp, context) {
        Ok(real) => real,
        Err(why) => return refuse_rule(findings, why),
    };
    if let Err(refusal) = context.guard.allows_name(&real.join("probe")) {
        findings.notes.push(format!(
            "rule {TMPDIR_RULE_ID} skipped: the guard does not allow the temporary directory ({refusal})"
        ));
        return;
    }
    let snapshot = match snapshot {
        Ok(snapshot) => snapshot,
        Err(error) => return refuse_rule(findings, format!("cannot list processes: {error}")),
    };
    let policy = match policy(&real, rules, context) {
        Ok(policy) => policy,
        Err(why) => return refuse_rule(findings, why),
    };
    let (old, recent, managed) = match old_entries(&real, &policy) {
        Ok(found) => found,
        Err(why) => return refuse_rule(findings, why),
    };
    let in_use = snapshot.find(&old);
    let mut items = Vec::new();
    for path in old {
        let why = match in_use.get(&path) {
            Some(uses) => Some(procs::reason(&path, uses)),
            None => entry_refusal(&path, &policy, context),
        };
        match why {
            Some(why) => findings.refused.push(Refused {
                what: path.display().to_string(),
                why,
            }),
            None => items.extend(item(&path)),
        }
    }
    let hours = rules.tmpdir_age_hours;
    findings.notes.push(format!(
        "rule {TMPDIR_RULE_ID} kept without checks: {recent} changed in the last {hours} hours, {managed} managed by the system"
    ));
    if !items.is_empty() {
        findings.candidates.push(candidate(&real, items, hours));
    }
}

/// The temporary directory, resolved, after Plonge's refusals.
fn prepare(tmp: &Path, context: &Context) -> Result<PathBuf, String> {
    if !tmp.is_absolute() {
        return Err(format!(
            "the temporary directory {} is not an absolute path",
            tmp.display()
        ));
    }
    let real = std::fs::canonicalize(tmp)
        .map_err(|error| format!("cannot resolve the temporary directory: {error}"))?;
    crate::global::delete_refusal(&real, &context.home)
        .map_err(|why| format!("temporary directory {}: {why}", real.display()))?;
    Ok(real)
}

fn policy(real: &Path, rules: &Rules, context: &Context) -> Result<Policy, String> {
    let tmp = std::fs::metadata(real).map_err(|error| error.to_string())?;
    let home = std::fs::metadata(&context.home).map_err(|error| error.to_string())?;
    let mounts =
        mounts_under(real).map_err(|error| format!("cannot list mount points: {error}"))?;
    Ok(Policy {
        uid: home.uid(),
        dev: tmp.dev(),
        cutoff: context.now.saturating_sub(rules.tmpdir_age_seconds()),
        mounts,
    })
}

/// The entries old enough to look at, and how many were recent or managed.
fn old_entries(real: &Path, policy: &Policy) -> Result<(Vec<PathBuf>, usize, usize), String> {
    let mut names: Vec<String> = std::fs::read_dir(real)
        .map_err(|error| format!("cannot read the temporary directory: {error}"))?
        .take(MAX_ENTRIES)
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    let (mut recent, mut managed) = (0_usize, 0_usize);
    let mut old = Vec::new();
    for name in names {
        if MANAGED
            .iter()
            .any(|pattern| reclaim::guard::glob(pattern, &name))
        {
            managed = managed.saturating_add(1);
            continue;
        }
        let path = real.join(&name);
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if changed(&meta) > policy.cutoff => recent = recent.saturating_add(1),
            Ok(_) => old.push(path),
            Err(_) => {}
        }
    }
    Ok((old, recent, managed))
}

fn changed(meta: &std::fs::Metadata) -> i64 {
    meta.mtime().max(meta.ctime())
}

/// Why one old entry is refused, or `None`.
fn entry_refusal(path: &Path, policy: &Policy, context: &Context) -> Option<String> {
    if let Err(refusal) = context.guard.allows_name(path) {
        return Some(refusal.to_string());
    }
    if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Some("is a symbolic link".to_owned());
    }
    inside_refusal(path, policy).or_else(|| tree::refusal(path, tree::Look::default()))
}

/// Walks one entry, holding everything in it to the policy.
fn inside_refusal(top: &Path, policy: &Policy) -> Option<String> {
    let mut pending: Vec<(PathBuf, usize)> = vec![(top.to_path_buf(), 0)];
    for _ in 0..MAX_INSIDE {
        let (path, depth) = pending.pop()?;
        let rel = path
            .strip_prefix(top)
            .ok()
            .map(|rel| rel.display().to_string())
            .unwrap_or_default();
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(error) => return Some(format!("cannot check {}: {error}", name(&rel))),
        };
        if let Some(why) = meta_refusal(&meta, &rel, policy) {
            return Some(why);
        }
        if policy.mounts.contains(&path) {
            return Some(format!("{} a mount point", is(&rel)));
        }
        if !meta.is_dir() {
            continue;
        }
        if depth >= MAX_DEPTH {
            return Some("is too deep to check".to_owned());
        }
        let entries = match std::fs::read_dir(&path) {
            Ok(entries) => entries,
            Err(error) => return Some(format!("cannot check {}: {error}", name(&rel))),
        };
        for entry in entries.take(MAX_INSIDE) {
            match entry {
                Ok(entry) => pending.push((entry.path(), depth.saturating_add(1))),
                Err(error) => return Some(format!("cannot check {}: {error}", name(&rel))),
            }
        }
    }
    Some("holds too many entries to check".to_owned())
}

fn meta_refusal(meta: &std::fs::Metadata, rel: &str, policy: &Policy) -> Option<String> {
    let kind = meta.file_type();
    let special = if kind.is_socket() {
        Some("a socket")
    } else if kind.is_fifo() {
        Some("a named pipe")
    } else if kind.is_block_device() || kind.is_char_device() {
        Some("a device")
    } else {
        None
    };
    if let Some(special) = special {
        return Some(format!("{} {special}", is(rel)));
    }
    if meta.uid() != policy.uid {
        return Some(format!("{} another user's", is(rel)));
    }
    if meta.dev() != policy.dev {
        return Some(format!("{} on another filesystem", is(rel)));
    }
    if changed(meta) > policy.cutoff {
        return Some(format!("{} changed too recently", is(rel)));
    }
    None
}

fn is(rel: &str) -> String {
    if rel.is_empty() {
        "is".to_owned()
    } else {
        format!("holds {rel}, which is")
    }
}

fn name(rel: &str) -> &str {
    if rel.is_empty() { "it" } else { rel }
}

/// The mount points at or below `dir`, from `/proc/self/mountinfo`.
fn mounts_under(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let text = std::fs::read_to_string("/proc/self/mountinfo")?;
    Ok(text
        .lines()
        .take(MAX_MOUNTS)
        .filter_map(|line| line.split(' ').nth(4))
        .map(|field| PathBuf::from(unescape_octal(field)))
        .filter(|mount| mount.starts_with(dir) && mount != dir)
        .collect())
}

/// Undoes the `\040` escapes of a mount point.
fn unescape_octal(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0_usize;
    for _ in 0..bytes.len() {
        let Some(byte) = bytes.get(index) else {
            break;
        };
        let digits = bytes.get(index.saturating_add(1)..index.saturating_add(4));
        let value = digits
            .filter(|_| *byte == b'\\')
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 8).ok());
        if let Some(value) = value {
            out.push(value);
            index = index.saturating_add(4);
        } else {
            out.push(*byte);
            index = index.saturating_add(1);
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn item(path: &Path) -> Option<Item> {
    let measure = reclaim::size::measure(path).ok()?;
    let key = path.file_name()?.to_string_lossy().into_owned();
    Some(Item {
        label: path.display().to_string(),
        key,
        bytes: measure.bytes,
        modified: Some(measure.newest_change),
        action: Action::Delete {
            path: path.to_path_buf(),
        },
    })
}

fn candidate(tmp: &Path, items: Vec<Item>, hours: f64) -> Candidate {
    let bytes = items
        .iter()
        .fold(0_u64, |sum, item| sum.saturating_add(item.bytes));
    Candidate {
        id: format!("{}:{TMPDIR_RULE_ID}", crate::global::NAME),
        source: crate::global::NAME.to_owned(),
        kind: Kind::DevCache,
        title: "Old temporary files".to_owned(),
        detail: format!(
            "{} entries in {} unchanged for {hours} hours",
            items.len(),
            tmp.display()
        ),
        bytes,
        risk: Risk::Medium,
        confidence: Confidence::Medium,
        evidence: vec![
            Evidence::fact(format!(
                "Each entry, and everything in it, last changed over {hours} hours ago"
            )),
            Evidence::fact(
                "Each is this person's own, on this filesystem, holds no socket, mount point or Git repository, and no running process uses it",
            ),
            Evidence::fact(
                "A program that will use one later without holding it open now cannot be seen",
            ),
        ],
        items,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mount_points_are_unescaped() {
        assert_eq!(unescape_octal("/tmp/a\\040b"), "/tmp/a b");
        assert_eq!(unescape_octal("/plain"), "/plain");
    }

    #[test]
    fn old_entries_are_offered_and_recent_or_managed_ones_kept() {
        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap().join("home");
        let tmp = std::fs::canonicalize(dir.path()).unwrap().join("tmp");
        std::fs::create_dir_all(&home).unwrap();
        for name in ["old-build/x", "systemd-private-abc/y", "old-repo/.git/HEAD"] {
            let path = tmp.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, vec![1_u8; 3_000]).unwrap();
        }
        std::os::unix::fs::symlink("/etc", tmp.join("link")).unwrap();
        let now = 4_000_000_000_i64;
        let context = Context::under(&home, now).unwrap();
        let rules = Rules::defaults().unwrap();
        let mut findings = Findings::default();
        // Without the temporary directory as a guard root, nothing is offered.
        scan(
            &tmp,
            &rules,
            &context,
            Ok(Snapshot::default()),
            &mut findings,
        );
        assert_eq!(findings.candidates.len(), 0);
        assert_eq!(findings.notes.len(), 1);

        let mut context = context;
        context.guard = context.guard.with_root(&tmp);
        let mut findings = Findings::default();
        scan(
            &tmp,
            &rules,
            &context,
            Ok(Snapshot::default()),
            &mut findings,
        );
        assert_eq!(findings.candidates.len(), 1, "{findings:?}");
        let keys: Vec<&str> = findings.candidates[0]
            .items
            .iter()
            .map(|item| item.key.as_str())
            .collect();
        assert_eq!(keys, vec!["old-build"]);
        let refused: Vec<&str> = findings
            .refused
            .iter()
            .map(|refused| refused.why.as_str())
            .collect();
        assert!(refused.contains(&"is a symbolic link"), "{refused:?}");
        assert!(refused.iter().any(|why| why.contains("Git")), "{refused:?}");

        let recent = Context {
            now: 1_000,
            ..context
        };
        let mut findings = Findings::default();
        scan(
            &tmp,
            &rules,
            &recent,
            Ok(Snapshot::default()),
            &mut findings,
        );
        assert_eq!(findings.candidates.len(), 0);
    }
}
