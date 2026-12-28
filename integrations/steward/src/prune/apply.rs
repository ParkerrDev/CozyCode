//! The executor: what an approved proposal becomes, item by item.
//!
//! Only an approval the person made is applied. The proposal's source is
//! scanned again first, and an item is refused rather than guessed at when
//! it is gone, its size moved by more than a tenth, or it changed since it
//! was offered. Paths go through reclaim's guard; a program is run without
//! a shell; every root item of a proposal goes in one `pkexec` call to
//! `steward root`, so polkit asks the person once. Every item is
//! journaled, and what went to the Trash can be put back with [`undo`].

mod act;
mod recheck;
#[cfg(test)]
mod tests;

use super::PruneError;
use super::db::{By, Db, Status};
use super::places::Places;
use reclaim::{Action, Context, Findings};
use serde::Serialize;
use std::path::{Path, PathBuf};

pub use recheck::{Checked, recheck};

/// How long a program an item runs may take.
pub const RUN_TIMEOUT_SECONDS: u64 = 600;
/// How long the person has to answer polkit and the root verbs to run.
pub const ROOT_TIMEOUT_SECONDS: u64 = 1_800;

/// What scans a source again: the database (for what was learned) and the
/// source's name.
pub type Rescan<'a> = dyn FnMut(&Db, &str) -> Result<Findings, PruneError> + 'a;
/// What runs a program: its argv and the folder to run it in.
pub type Runner<'a> = dyn FnMut(&[String], &Path) -> Result<sweep::host::Ran, String> + 'a;
/// What runs the one `pkexec` call: its whole argv.
pub type RootRunner<'a> = dyn FnMut(&[String]) -> Result<sweep::host::Ran, String> + 'a;

/// What the executor works with. Tests hand in fakes for the three hands.
pub struct Env<'a> {
    pub places: &'a Places,
    /// The guard and folders, with the person's keep rules.
    pub context: &'a Context,
    /// Who applies: `cli` or `panel`.
    pub who: &'a str,
    pub now: i64,
    /// How the agents' conversations are read, for merging and forgetting.
    pub sessions: sessions::Options,
    pub rescan: &'a mut Rescan<'a>,
    pub run: &'a mut Runner<'a>,
    pub root: &'a mut RootRunner<'a>,
    /// This program, for `pkexec <exe> root ...`.
    pub exe: PathBuf,
}

impl Env<'_> {
    fn by(&self) -> By<'_> {
        By {
            who: self.who,
            now: self.now,
        }
    }
}

/// What became of one item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ItemOutcome {
    pub key: String,
    pub label: String,
    /// `trash`, `empty-dir`, `delete`, `run` or `root`.
    pub action: String,
    /// The path, the command or the verb.
    pub target: String,
    /// `done`, `refused`, `failed` or `excluded`.
    pub result: String,
    /// Bytes it freed, measured; 0 where only the free space tells.
    pub bytes: u64,
    pub message: String,
}

/// What applying a proposal did.
#[derive(Debug, Clone, Serialize)]
pub struct Applied {
    pub id: String,
    pub status: Status,
    pub at: i64,
    /// Bytes freed: what the removals measured, plus the growth of free
    /// space around programs and root verbs.
    pub freed_bytes: u64,
    pub done: u64,
    pub refused: u64,
    pub failed: u64,
    pub items: Vec<ItemOutcome>,
    /// The digest written before similar conversations were taken away.
    pub merged: Option<PathBuf>,
    /// New proposals the removal led to: a removed package's leftovers.
    pub follow_ups: Vec<String>,
}

/// What putting a proposal back did.
#[derive(Debug, Clone, Serialize)]
pub struct Undone {
    pub id: String,
    pub restored: u64,
}

/// The JSON name of an action.
#[must_use]
pub fn action_name(action: &Action) -> &'static str {
    match action {
        Action::Trash { .. } => "trash",
        Action::EmptyDir { .. } => "empty-dir",
        Action::Delete { .. } => "delete",
        Action::Run { .. } => "run",
        Action::Root { .. } => "root",
    }
}

/// What an action works on, as text.
#[must_use]
pub fn action_target(action: &Action) -> String {
    match action {
        Action::Trash { path } | Action::EmptyDir { path } | Action::Delete { path } => {
            path.display().to_string()
        }
        Action::Run { argv } => argv.join(" "),
        Action::Root { verb, args } => format!("{verb} {}", args.join(" ")).trim().to_owned(),
    }
}

fn count(items: &[ItemOutcome], result: &str) -> u64 {
    let n = items.iter().filter(|item| item.result == result).count();
    u64::try_from(n).unwrap_or(u64::MAX)
}

fn status_of(items: &[ItemOutcome]) -> Status {
    let done = count(items, "done");
    let bad = count(items, "refused").saturating_add(count(items, "failed"));
    match (done, bad) {
        (0, _) => Status::Failed,
        (_, 0) => Status::Applied,
        _ => Status::Partial,
    }
}

/// Applies the approved proposal `id`.
///
/// # Errors
/// When it is not approved by the person, or the database cannot be used.
/// What happens to each item is in the result, not an error.
pub fn apply(db: &mut Db, id: &str, env: &mut Env<'_>) -> Result<Applied, PruneError> {
    let proposal = db.get(id)?;
    if proposal.status != Status::Approved {
        return Err(PruneError::Refused(format!(
            "{id} is {}: only an approved proposal is applied",
            proposal.status
        )));
    }
    if proposal
        .decided_by
        .as_deref()
        .is_none_or(|who| who.starts_with("agent:"))
    {
        return Err(PruneError::Refused(format!(
            "{id} has no approval by the person"
        )));
    }
    let mut checked = recheck(db, &proposal, env)?;
    let mut done = act::Done::default();
    let merged = act::merge_first(&proposal, &mut checked, env, &mut done);
    act::paths(&proposal.id, &checked, env, &mut done);
    act::programs(&proposal.id, &checked, env, &mut done);
    let removed = act::root(&proposal.id, &checked, env, &mut done);
    let follow_ups = act::leftovers(db, &removed, env)?;
    let mut items = checked.skipped;
    items.extend(done.items);
    let applied = Applied {
        id: proposal.id.clone(),
        status: status_of(&items),
        at: env.now,
        freed_bytes: done.freed,
        done: count(&items, "done"),
        refused: count(&items, "refused"),
        failed: count(&items, "failed"),
        items,
        merged,
        follow_ups,
    };
    db.finish(
        id,
        applied.status,
        &serde_json::to_value(&applied).map_err(super::db::DbError::from)?,
        env.by(),
    )?;
    Ok(applied)
}

/// Puts back from the Trash what applying `id` sent there, and offers it
/// again. Only Trash items come back; the rest is said in `restored`.
///
/// # Errors
/// When it was not applied, nothing of it went to the Trash, or nothing
/// came back.
pub fn undo(db: &Db, id: &str, places: &Places, by: By<'_>) -> Result<Undone, PruneError> {
    let proposal = db.get(id)?;
    if !matches!(proposal.status, Status::Applied | Status::Partial) {
        return Err(PruneError::Refused(format!(
            "{id} is {}: only an applied proposal can be undone",
            proposal.status
        )));
    }
    let journal = reclaim::journal::Journal::at(&places.journal());
    let restored = journal
        .undo(id)
        .map_err(|why| PruneError::Refused(why.to_string()))?;
    if restored == 0 {
        return Err(PruneError::Refused(format!(
            "nothing of {id} could be put back from the Trash"
        )));
    }
    let restored = u64::try_from(restored).unwrap_or(u64::MAX);
    let outcome = serde_json::json!({ "undone": restored, "at": by.now });
    db.finish(id, Status::Open, &outcome, by)?;
    Ok(Undone {
        id: id.to_owned(),
        restored,
    })
}

/// Runs `argv` for real, without a shell, in `dir`, for at most
/// [`RUN_TIMEOUT_SECONDS`].
///
/// # Errors
/// When there is no program or it cannot be started.
pub fn real_run(argv: &[String], dir: &Path) -> Result<sweep::host::Ran, String> {
    let (program, rest) = argv.split_first().ok_or("there is no program to run")?;
    let mut command = std::process::Command::new(program);
    command.args(rest).current_dir(dir);
    sweep::host::run_bounded(
        &mut command,
        std::time::Duration::from_secs(RUN_TIMEOUT_SECONDS),
    )
}

/// Runs the `pkexec` call for real: polkit asks the person.
///
/// # Errors
/// When pkexec is missing or cannot be started.
pub fn real_root(argv: &[String]) -> Result<sweep::host::Ran, String> {
    let (program, rest) = argv.split_first().ok_or("there is no program to run")?;
    if program != "pkexec" {
        return Err("root work goes through pkexec only".to_owned());
    }
    let dirs: Vec<PathBuf> = ["/usr/bin", "/bin"].iter().map(PathBuf::from).collect();
    let pkexec = sweep::host::find_in(&dirs, "pkexec").ok_or("pkexec is not installed")?;
    let mut command = std::process::Command::new(pkexec);
    command.args(rest).current_dir("/");
    sweep::host::run_bounded(
        &mut command,
        std::time::Duration::from_secs(ROOT_TIMEOUT_SECONDS),
    )
}
