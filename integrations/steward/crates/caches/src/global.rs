//! The `caches.global` scanner: package managers' shared caches, one
//! candidate per rule, and old entries of the temporary directory.
//!
//! A `prune` or `clear` rule becomes [`Action::Run`] with the tool's own
//! command, run from the home folder without a shell (through `mise exec`
//! when mise provides the tool). A `delete_contents` rule becomes
//! [`Action::EmptyDir`], or one [`Action::Delete`] per entry when the rule
//! keeps some names, after Plonge's path refusals. A tool that is not
//! installed is a note.

use crate::procs::Snapshot;
use crate::rules::{Global, GlobalKind, Rules};
use crate::tools::{self, Env, Tool};
use crate::tree;
use reclaim::{
    Action, Candidate, Confidence, Context, Evidence, Findings, Item, Kind, Refused, Risk,
};
use std::path::{Path, PathBuf};

/// The scanner's name, the `source` of its candidates and their id prefix.
pub const NAME: &str = "caches.global";
/// The most entries one `keep_names` rule offers one by one.
const MAX_KEEP_ITEMS: usize = 10_000;
/// The most names of what a prune would remove that the evidence lists.
const MAX_NAMES_SHOWN: usize = 12;
/// The most ancestors of the home folder compared with a path.
const MAX_ANCESTORS: usize = 256;

/// Finds shared caches. See the module documentation.
#[derive(Debug, Clone)]
pub struct GlobalScanner {
    /// The rules in force.
    pub rules: Rules,
    /// The temporary directory for the `tmpdir` rule, or `None` to leave the
    /// rule out. Steward adds it to the guard as a root.
    pub tmp_dir: Option<PathBuf>,
    /// Where the processes are read from: `/proc`.
    pub proc_root: PathBuf,
    /// The environment read for `PATH` and the rules' variables; `None` is
    /// the process's own.
    pub env: Option<Vec<(String, String)>>,
}

impl GlobalScanner {
    /// A scanner over the rules' global caches and `$TMPDIR` (or `/tmp`).
    #[must_use]
    pub fn new(rules: Rules) -> Self {
        Self {
            rules,
            tmp_dir: Some(std::env::temp_dir()),
            proc_root: PathBuf::from("/proc"),
            env: None,
        }
    }
}

impl reclaim::Scanner for GlobalScanner {
    fn name(&self) -> &'static str {
        NAME
    }

    fn scan(&self, context: &Context) -> Findings {
        let mut findings = Findings::default();
        let env = Env {
            vars: self.env.clone(),
        };
        let mut tools: Vec<(String, Option<Tool>)> = Vec::new();
        for rule in self.rules.global.iter().filter(|rule| rule.on_linux()) {
            let known = tools.iter().find(|(name, _)| *name == rule.tool);
            let tool = if let Some((_, tool)) = known {
                tool.clone()
            } else {
                let tool = tools::resolve(&rule.tool, &context.home, &env);
                tools.push((rule.tool.clone(), tool.clone()));
                tool
            };
            let Some(tool) = tool else {
                findings.notes.push(format!(
                    "{} is not installed, so rule {} was skipped",
                    rule.tool, rule.id
                ));
                continue;
            };
            match evaluate(rule, &tool, context, &env) {
                Outcome::Offer(candidate) => findings.candidates.push(*candidate),
                Outcome::Refuse(why) => findings.refused.push(Refused {
                    what: format!("rule {}", rule.id),
                    why,
                }),
                Outcome::Note(note) => findings.notes.push(note),
            }
        }
        if let Some(tmp) = &self.tmp_dir {
            let snapshot = Snapshot::read(&self.proc_root, std::process::id());
            crate::tmpdir::scan(tmp, &self.rules, context, snapshot, &mut findings);
        }
        findings
    }
}

/// What one rule came to.
enum Outcome {
    Offer(Box<Candidate>),
    Refuse(String),
    Note(String),
}

/// What a rule found, before it becomes a candidate.
struct Found {
    path: PathBuf,
    items: Vec<Item>,
    evidence: Vec<Evidence>,
}

fn evaluate(rule: &Global, tool: &Tool, context: &Context, env: &Env) -> Outcome {
    let home = &context.home;
    let (path, note) = match tools::cache_path(rule, tool, home, env) {
        Ok(found) => found,
        Err(why) => return Outcome::Refuse(why),
    };
    for spec in rule.check_specs() {
        if let Some((why, files)) = tools::check(&spec, tool, home) {
            let files = if files.is_empty() {
                String::new()
            } else {
                format!(" ({})", files.join(", "))
            };
            return Outcome::Refuse(format!("{why}{files}"));
        }
    }
    if rule.delete_contents && std::fs::symlink_metadata(&path).is_err() {
        return Outcome::Note(format!(
            "rule {}: {} is not there, so there is nothing to clean",
            rule.id,
            tools::tilde(&path, home)
        ));
    }
    let mut found = if rule.delete_contents {
        match contents(rule, &path, context) {
            Ok(found) => found,
            Err(why) => return Outcome::Refuse(why),
        }
    } else {
        match command_rule(rule, tool, &path, home) {
            Ok(found) => found,
            Err(why) => return Outcome::Refuse(why),
        }
    };
    if let Some(note) = note {
        found.evidence.push(Evidence::fact(note));
    }
    let bytes = found
        .items
        .iter()
        .fold(0_u64, |sum, item| sum.saturating_add(item.bytes));
    if bytes == 0 {
        return Outcome::Note(format!(
            "rule {}: nothing to clean in {}",
            rule.id,
            tools::tilde(&found.path, home)
        ));
    }
    Outcome::Offer(Box::new(candidate(rule, found, bytes, home)))
}

/// A rule cleaned by the tool's own command.
fn command_rule(rule: &Global, tool: &Tool, path: &Path, home: &Path) -> Result<Found, String> {
    let (argv, display) = tools::command(tool, &rule.clean);
    let mut evidence = Vec::new();
    let bytes = if rule.targets.is_empty() {
        let bytes = measure(path).map_or(0, |measure| measure.bytes);
        if rule.kind == GlobalKind::Prune {
            evidence.push(Evidence::fact(
                "The size is of the whole cache; the tool removes only the part its policy selects",
            ));
        }
        bytes
    } else {
        let (names, paths) = tools::targets(rule, tool, home)
            .map_err(|why| format!("cannot list what the rule would remove: {why}"))?;
        if !names.is_empty() {
            evidence.push(Evidence::fact(would_remove(&names)));
        }
        paths
            .iter()
            .filter(|target| std::fs::symlink_metadata(target).is_ok_and(|meta| meta.is_dir()))
            .filter_map(|target| reclaim::size::measure(target).ok())
            .fold(0_u64, |sum, measure| sum.saturating_add(measure.bytes))
    };
    Ok(Found {
        path: path.to_path_buf(),
        items: vec![Item {
            key: "run".to_owned(),
            label: display,
            bytes,
            modified: None,
            action: Action::Run { argv },
        }],
        evidence,
    })
}

/// "Would remove a, b and 3 more": the first names of what a prune lists.
fn would_remove(names: &[String]) -> String {
    let shown: Vec<&str> = names
        .iter()
        .take(MAX_NAMES_SHOWN)
        .map(String::as_str)
        .collect();
    let more = names.len().saturating_sub(shown.len());
    let tail = if more > 0 {
        format!(" and {more} more")
    } else {
        String::new()
    };
    format!("Would remove {}{tail}", shown.join(", "))
}

/// Measures a cache folder, which may be a link to it.
fn measure(path: &Path) -> Option<reclaim::size::Measure> {
    let real = std::fs::canonicalize(path).ok()?;
    reclaim::size::measure(&real).ok()
}

/// A rule whose folder is emptied: Plonge's refusals, then the items.
fn contents(rule: &Global, path: &Path, context: &Context) -> Result<Found, String> {
    delete_refusal(path, &context.home)?;
    let look = tree::Look {
        keep: &rule.keep_names,
        refuse_names: &rule.refuse_names,
    };
    if let Some(why) = tree::refusal(path, look) {
        return Err(why);
    }
    match context.guard.allows_name(path) {
        Ok(()) | Err(reclaim::Refusal::Pillar(_)) => {}
        Err(refusal) => return Err(refusal.to_string()),
    }
    let shown = tools::tilde(path, &context.home);
    let items = if rule.keep_names.is_empty() {
        let measure = reclaim::size::measure(path).map_err(|error| error.to_string())?;
        vec![Item {
            key: path.display().to_string(),
            label: format!("everything in {shown}"),
            bytes: measure.bytes.saturating_sub(folder_block(path)),
            modified: Some(measure.newest_change),
            action: Action::EmptyDir {
                path: path.to_path_buf(),
            },
        }]
    } else {
        kept_items(path, &rule.keep_names, context)?
    };
    let mut evidence = vec![Evidence::fact(
        "The folder is not a link, not the home folder or above it, not in a Git repository, and holds no Git repository",
    )];
    if !rule.keep_names.is_empty() {
        evidence.push(Evidence::fact(format!(
            "Keeps {} in {shown}",
            rule.keep_names.join(", ")
        )));
    }
    Ok(Found {
        path: path.to_path_buf(),
        items,
        evidence,
    })
}

/// The blocks of the folder itself, which emptying keeps.
fn folder_block(path: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(path).map_or(0, |meta| meta.blocks().saturating_mul(512))
}

/// One item per entry of `path` that the rule does not keep.
fn kept_items(path: &Path, keep: &[String], context: &Context) -> Result<Vec<Item>, String> {
    let mut entries: Vec<std::fs::DirEntry> = std::fs::read_dir(path)
        .map_err(|error| format!("cannot read it: {error}"))?
        .take(MAX_KEEP_ITEMS.saturating_add(1))
        .flatten()
        .filter(|entry| {
            !keep
                .iter()
                .any(|name| entry.file_name().to_string_lossy() == *name)
        })
        .collect();
    if entries.len() > MAX_KEEP_ITEMS {
        return Err(format!(
            "holds more than {MAX_KEEP_ITEMS} entries to offer one by one"
        ));
    }
    entries.sort_by_key(std::fs::DirEntry::file_name);
    let mut items = Vec::new();
    for entry in entries {
        let child = entry.path();
        context
            .guard
            .allows_name(&child)
            .map_err(|refusal| refusal.to_string())?;
        let measure = reclaim::size::measure(&child).map_err(|error| error.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        items.push(Item {
            label: tools::tilde(&child, &context.home),
            key: name,
            bytes: measure.bytes,
            modified: Some(measure.newest_change),
            action: Action::Delete { path: child },
        });
    }
    Ok(items)
}

/// Plonge's refusals for a folder whose contents go: it must be absolute,
/// not `/`, not the home folder or a folder above it, there, a real folder
/// reached through no link, and not in a Git repository.
pub(crate) fn delete_refusal(path: &Path, home: &Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("the path is not absolute".to_owned());
    }
    if path == Path::new("/") {
        return Err("the path is the root folder".to_owned());
    }
    let mut homes = vec![home.to_path_buf()];
    if let Ok(real) = std::fs::canonicalize(home)
        && real != home
    {
        homes.push(real);
    }
    for known in &homes {
        if path == known {
            return Err("the path is the home folder".to_owned());
        }
        if known.starts_with(path) {
            return Err("the path holds the home folder".to_owned());
        }
    }
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err("the path is not there".to_owned());
        }
        Err(error) => return Err(format!("cannot read the path: {error}")),
    };
    if meta.file_type().is_symlink() {
        return Err("the path is a symbolic link".to_owned());
    }
    if !meta.is_dir() {
        return Err("the path is not a folder".to_owned());
    }
    same_as_home_or_above(&meta, &homes)?;
    let real =
        std::fs::canonicalize(path).map_err(|error| format!("cannot resolve the path: {error}"))?;
    if real != path {
        return Err(format!(
            "the path resolves through a link to {}",
            real.display()
        ));
    }
    match crate::git::in_repository(path) {
        Ok(false) => Ok(()),
        Ok(true) => Err("the path is in a Git repository".to_owned()),
        Err(error) => Err(format!("cannot ask Git: {error}")),
    }
}

/// Whether the folder is the home folder, or one above it, by identity.
fn same_as_home_or_above(meta: &std::fs::Metadata, homes: &[PathBuf]) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    for home in homes {
        for (index, folder) in home.ancestors().take(MAX_ANCESTORS).enumerate() {
            let other = std::fs::metadata(folder)
                .map_err(|error| format!("cannot check the home folder: {error}"))?;
            if other.dev() == meta.dev() && other.ino() == meta.ino() {
                return Err(if index == 0 {
                    "the path is the home folder".to_owned()
                } else {
                    "the path holds the home folder".to_owned()
                });
            }
        }
    }
    Ok(())
}

fn candidate(rule: &Global, found: Found, bytes: u64, home: &Path) -> Candidate {
    let shown = tools::tilde(&found.path, home);
    let (risk, confidence, kind_fact) = match rule.kind {
        GlobalKind::Prune => (
            Risk::Low,
            Confidence::High,
            format!("A prune: {}'s own policy picks what is unused or stale", rule.tool),
        ),
        GlobalKind::Clear => (
            Risk::Medium,
            Confidence::Medium,
            "A clear: it takes cached data that may still be in use, which later commands download or build again".to_owned(),
        ),
    };
    let detail = match found.items.first().map(|item| &item.action) {
        Some(Action::Run { .. }) => format!(
            "{} cleans {shown}, run from the home folder without a shell",
            found
                .items
                .first()
                .map(|item| item.label.as_str())
                .unwrap_or_default()
        ),
        _ => format!(
            "Empties {shown}, which {} has no command to clean",
            rule.tool
        ),
    };
    let mut evidence = vec![Evidence::fact(kind_fact)];
    evidence.extend(found.evidence);
    Candidate {
        id: format!("{NAME}:{}", rule.id),
        source: NAME.to_owned(),
        kind: Kind::DevCache,
        title: format!("{} cache ({})", rule.tool, rule.id),
        detail,
        bytes,
        risk,
        confidence,
        evidence,
        items: found.items,
    }
}

#[cfg(test)]
mod tests;
