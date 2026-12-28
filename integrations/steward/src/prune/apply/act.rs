//! Taking the checked items: paths, programs, and the one root call.

use super::{Checked, Env, ItemOutcome, action_name, action_target};
use crate::prune::PruneError;
use crate::prune::db::{Db, Proposal};
use reclaim::journal::{Journal, Record};
use reclaim::remove::{self, Removed};
use reclaim::{Action, Item};
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// What has been done so far.
#[derive(Debug, Default)]
pub struct Done {
    pub items: Vec<ItemOutcome>,
    pub freed: u64,
}

impl Done {
    fn push(&mut self, item: &Item, result: &str, bytes: u64, message: String) {
        self.freed = self.freed.saturating_add(bytes);
        self.items.push(ItemOutcome {
            key: item.key.clone(),
            label: item.label.clone(),
            action: action_name(&item.action).to_owned(),
            target: action_target(&item.action),
            result: result.to_owned(),
            bytes,
            message,
        });
    }
}

/// The free bytes of the filesystem holding `path`.
fn free_space(path: &Path) -> u64 {
    rustix::fs::statvfs(path).map_or(0, |stat| stat.f_bavail.saturating_mul(stat.f_frsize))
}

fn journal(env: &Env<'_>, id: &str, item: &Item, bytes: u64, removed: Option<&Removed>) -> String {
    let record = Record {
        at: env.now,
        candidate: id.to_owned(),
        item: item.key.clone(),
        action: action_name(&item.action).to_owned(),
        target: action_target(&item.action),
        bytes,
        trashed: removed.and_then(|removed| removed.trashed.clone()),
        restored: false,
    };
    match Journal::at(&env.places.journal()).append(&record) {
        Ok(()) => String::new(),
        Err(why) => format!("; not journaled: {why}"),
    }
}

/// Before similar conversations go, their digest is written; when it
/// cannot be, nothing of them goes.
pub fn merge_first(
    proposal: &Proposal,
    checked: &mut Checked,
    env: &Env<'_>,
    done: &mut Done,
) -> Option<PathBuf> {
    let newest = proposal.id.strip_prefix("sessions.similar:")?;
    if proposal.source != "sessions.similar" || checked.items.is_empty() {
        return None;
    }
    let cluster = sessions::clusters(env.context, &env.sessions)
        .into_iter()
        .find(|cluster| cluster.newest().is_some_and(|member| member.key == newest));
    let members: Vec<sessions::Conversation> = cluster
        .map(|cluster| cluster.members)
        .unwrap_or_default()
        .iter()
        .filter_map(|member| sessions::find(env.context, &env.sessions, &member.key))
        .collect();
    match sessions::merge(&members, &env.places.conversations()) {
        Ok(path) => Some(path),
        Err(why) => {
            for item in std::mem::take(&mut checked.items) {
                let message = format!("the digest could not be written first: {why}");
                done.push(&item, "refused", 0, message);
            }
            None
        }
    }
}

fn remove_path(action: &Action, env: &Env<'_>) -> Option<Result<Removed, String>> {
    let guard = &env.context.guard;
    let result = match action {
        Action::Trash { path } => remove::to_trash(path, guard, &env.context.trash()),
        Action::EmptyDir { path } => remove::empty_dir(path, guard),
        Action::Delete { path } => remove::delete(path, guard),
        Action::Run { .. } | Action::Root { .. } => return None,
    };
    Some(result.map_err(|why| why.to_string()))
}

/// Trash, empty or delete each path item, through the guard.
pub fn paths(id: &str, checked: &Checked, env: &Env<'_>, done: &mut Done) {
    for item in &checked.items {
        let Some(result) = remove_path(&item.action, env) else {
            continue;
        };
        match result {
            Err(why) => done.push(item, "failed", 0, why),
            Ok(removed) if removed.entries == 0 && removed.trashed.is_none() => {
                let why = removed.failed.first().map_or_else(
                    || "nothing could be taken: the guard shelters it".to_owned(),
                    |(path, why)| format!("{}: {why}", path.display()),
                );
                done.push(item, "failed", 0, why);
            }
            Ok(removed) => {
                let mut message = format!("{} entries", removed.entries);
                if !removed.kept.is_empty() || !removed.failed.is_empty() {
                    message = format!(
                        "{message}; {} kept by the guard, {} could not be taken",
                        removed.kept.len(),
                        removed.failed.len()
                    );
                }
                message.push_str(&journal(env, id, item, removed.bytes, Some(&removed)));
                done.push(item, "done", removed.bytes, message);
            }
        }
    }
}

/// `steward sessions forget TOOL ID`, done here, never run.
fn forget(argv: &[String], env: &Env<'_>) -> Option<Result<String, String>> {
    let prefix = sessions::scanners::FORGET_ARGV;
    if argv.len() != prefix.len().saturating_add(2) || !argv.iter().zip(prefix).all(|(a, b)| a == b)
    {
        return None;
    }
    let key = format!("{}:{}", argv.get(3)?, argv.get(4)?);
    let Some(conversation) = sessions::find(env.context, &env.sessions, &key) else {
        return Some(Err(format!("conversation {key} is not found any more")));
    };
    Some(
        sessions::forget(&conversation, &env.places.backups())
            .map(|forgotten| {
                format!(
                    "{} rows removed; backups: {}",
                    forgotten.rows,
                    forgotten
                        .backups
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })
            .map_err(|why| why.to_string()),
    )
}

fn run_program(argv: &[String], env: &mut Env<'_>) -> Result<String, String> {
    if argv.first().is_none_or(String::is_empty) {
        return Err("there is no program to run".to_owned());
    }
    let ran = (env.run)(argv, &env.context.home)?;
    if ran.success {
        Ok(ran.stdout.trim().chars().take(500).collect())
    } else {
        Err(ran.stderr.trim().chars().take(500).collect())
    }
}

/// Runs each program item, without a shell, from the home folder.
pub fn programs(id: &str, checked: &Checked, env: &mut Env<'_>, done: &mut Done) {
    for item in &checked.items {
        let Action::Run { argv } = &item.action else {
            continue;
        };
        let before = free_space(&env.context.home);
        let result = match forget(argv, env) {
            Some(result) => result,
            None => run_program(argv, env),
        };
        let freed = free_space(&env.context.home).saturating_sub(before);
        match result {
            Ok(said) => {
                let message = format!("{said}{}", journal(env, id, item, freed, None));
                done.push(item, "done", freed, message);
            }
            Err(why) => done.push(item, "failed", 0, why),
        }
    }
}

/// One verb's outcome as `steward root` prints it.
#[derive(Debug, Deserialize)]
struct Reply {
    verb: String,
    ok: bool,
    message: String,
}

/// The argv of the one `pkexec` call for `verbs`, or why there is none.
///
/// # Errors
/// When a verb is not one of sweep's, or an argument would break the
/// batch apart.
pub fn root_argv(exe: &Path, verbs: &[(&str, &[String])]) -> Result<Vec<String>, String> {
    let mut argv = vec![
        "pkexec".to_owned(),
        exe.display().to_string(),
        "root".to_owned(),
    ];
    for (n, (verb, args)) in verbs.iter().enumerate() {
        if !sweep::root::ROOT_VERBS
            .iter()
            .any(|known| known.verb == *verb)
        {
            return Err(format!("{verb} is not a root verb"));
        }
        if args.iter().any(|arg| arg == "--" || arg.starts_with('-')) {
            return Err(format!("{verb}: an argument starts with a dash"));
        }
        if n > 0 {
            argv.push("--".to_owned());
        }
        argv.push((*verb).to_owned());
        argv.extend(args.iter().cloned());
    }
    Ok(argv)
}

fn root_replies(argv: &[String], count: usize, env: &mut Env<'_>) -> Result<Vec<Reply>, String> {
    let ran = (env.root)(argv)?;
    let replies: Vec<Reply> = serde_json::from_str(ran.stdout.trim()).map_err(|_| {
        let said = ran.stderr.trim();
        if said.is_empty() {
            "polkit was not answered, or the helper did not report".to_owned()
        } else {
            said.chars().take(500).collect()
        }
    })?;
    if replies.len() != count {
        return Err(format!(
            "the helper reported {} of {count} verbs",
            replies.len()
        ));
    }
    Ok(replies)
}

/// Every root item, in one `pkexec` call. Returns the packages removed.
pub fn root(id: &str, checked: &Checked, env: &mut Env<'_>, done: &mut Done) -> Vec<String> {
    let items: Vec<&Item> = checked
        .items
        .iter()
        .filter(|item| matches!(item.action, Action::Root { .. }))
        .collect();
    let verbs: Vec<(&str, &[String])> = items
        .iter()
        .filter_map(|item| match &item.action {
            Action::Root { verb, args } => Some((verb.as_str(), args.as_slice())),
            _ => None,
        })
        .collect();
    if verbs.is_empty() {
        return Vec::new();
    }
    let before = free_space(Path::new("/"));
    let replies =
        root_argv(&env.exe, &verbs).and_then(|argv| root_replies(&argv, verbs.len(), env));
    let freed = free_space(Path::new("/")).saturating_sub(before);
    let replies = match replies {
        Ok(replies) => replies,
        Err(why) => {
            for item in items {
                done.push(item, "failed", 0, why.clone());
            }
            return Vec::new();
        }
    };
    let mut removed = Vec::new();
    for ((item, (verb, args)), reply) in items.iter().zip(&verbs).zip(replies) {
        if !reply.ok || reply.verb != *verb {
            done.push(item, "failed", 0, reply.message);
            continue;
        }
        if *verb == "remove-packages" {
            removed.extend(args.iter().cloned());
        }
        let message = format!("{}{}", reply.message, journal(env, id, item, 0, None));
        done.push(item, "done", 0, message);
    }
    done.freed = done.freed.saturating_add(freed);
    removed
}

/// After packages are removed, what they left in the home folder is offered
/// as new proposals. Returns their ids.
///
/// # Errors
/// When the database cannot be written.
pub fn leftovers(
    db: &mut Db,
    packages: &[String],
    env: &Env<'_>,
) -> Result<Vec<String>, PruneError> {
    if packages.is_empty() {
        return Ok(Vec::new());
    }
    let findings = leftovers::after_removal(env.context, packages);
    let ids = findings.candidates.iter().map(|c| c.id.clone()).collect();
    db.add(findings.candidates, env.now)?;
    Ok(ids)
}
