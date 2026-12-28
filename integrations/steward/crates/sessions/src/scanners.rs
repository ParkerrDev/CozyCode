//! The three scanners: stale conversations, similar conversations, and agent
//! workspaces. They look and change nothing.

use crate::model::{Conversation, Options, Removal};
use crate::similar::Cluster;
use crate::workspaces::{Workspace, WorkspaceKind};
use reclaim::{Action, Candidate, Confidence, Evidence, Findings, Item, Kind, Refused, Risk};
use std::collections::BTreeMap;

/// The program and arguments of a "remove these rows" item, before the tool
/// and id: the integrator maps an item with this `argv` to [`crate::forget()`].
pub const FORGET_ARGV: [&str; 3] = ["steward", "sessions", "forget"];

/// A plain folder at least this big is deleted, not moved to the Trash.
pub const TRASH_LIMIT: u64 = 1024 * 1024 * 1024;

/// Stale conversations: no activity for `stale_days`.
#[derive(Debug, Clone, Default)]
pub struct Conversations {
    pub options: Options,
}

/// Clusters of similar conversations, offered as merge-then-delete.
#[derive(Debug, Clone, Default)]
pub struct Similar {
    pub options: Options,
}

/// Agents' worktrees and scratch folders that hold nothing that would be
/// lost.
#[derive(Debug, Clone, Default)]
pub struct Workspaces {
    pub options: Options,
}

impl reclaim::Scanner for Conversations {
    fn name(&self) -> &'static str {
        "sessions.conversations"
    }

    fn scan(&self, context: &reclaim::Context) -> Findings {
        let listing = crate::conversations(context, &self.options);
        let mut findings = Findings {
            notes: listing.notes,
            ..Findings::default()
        };
        for conversation in &listing.conversations {
            let Some(idle) = conversation.idle_days(context.now) else {
                continue;
            };
            if idle < self.options.stale_days {
                continue;
            }
            match items(conversation, context) {
                Ok(items) => {
                    findings
                        .candidates
                        .push(stale(self.name(), conversation, idle, items));
                }
                Err(why) => findings.refused.push(Refused {
                    what: label(conversation),
                    why,
                }),
            }
        }
        findings
    }
}

fn label(conversation: &Conversation) -> String {
    format!("{}: {}", conversation.tool.label(), conversation.title)
}

/// The items that take a conversation away, or why it is not offered.
fn items(conversation: &Conversation, context: &reclaim::Context) -> Result<Vec<Item>, String> {
    if let Removal::ReportOnly { why } = &conversation.removal {
        return Err(format!("report-only: {why}"));
    }
    let mut out = Vec::new();
    for path in &conversation.files {
        context
            .guard
            .allows_name(path)
            .map_err(|refusal| refusal.to_string())?;
        out.push(Item {
            key: path.to_string_lossy().into_owned(),
            label: crate::util::name_of(path),
            bytes: crate::util::bytes_of(std::slice::from_ref(path)),
            modified: crate::util::modified(path),
            action: Action::Trash { path: path.clone() },
        });
    }
    if conversation.removal == Removal::Forget {
        let files = out
            .iter()
            .fold(0_u64, |sum, item| sum.saturating_add(item.bytes));
        let database = conversation
            .database
            .as_deref()
            .map(crate::util::name_of)
            .unwrap_or_default();
        let mut argv: Vec<String> = FORGET_ARGV.iter().map(|part| (*part).to_owned()).collect();
        argv.extend([
            conversation.tool.as_str().to_owned(),
            conversation.id.clone(),
        ]);
        out.push(Item {
            key: format!("rows:{}", conversation.key()),
            label: format!("its rows in {database}"),
            bytes: conversation.bytes.saturating_sub(files),
            modified: conversation.last_activity,
            action: Action::Run { argv },
        });
    }
    if out.is_empty() {
        return Err("it has no files of its own".to_owned());
    }
    Ok(out)
}

fn stale(source: &str, conversation: &Conversation, idle: i64, items: Vec<Item>) -> Candidate {
    let mut evidence = Vec::new();
    if let Some(last) = conversation.last_activity {
        evidence.push(Evidence::at(format!("No activity in {idle} days"), last));
    }
    if let Some(created) = conversation.created {
        evidence.push(Evidence::at("Started", created));
    }
    evidence.push(Evidence::fact(context_fact(conversation)));
    if conversation.removal == Removal::Forget {
        evidence.push(Evidence::fact(
            "Its rows are taken from the tool's database after a backup of it; that cannot be undone from the Trash",
        ));
    }
    let bytes = items
        .iter()
        .fold(0_u64, |sum, item| sum.saturating_add(item.bytes));
    Candidate {
        id: format!("{source}:{}", conversation.key()),
        source: source.to_owned(),
        kind: Kind::Conversation,
        title: label(conversation),
        detail: format!(
            "{} conversation in {}",
            conversation.tool.label(),
            conversation
                .project
                .as_deref()
                .unwrap_or("no recorded folder")
        ),
        bytes,
        risk: if conversation.removal == Removal::Forget {
            Risk::High
        } else {
            Risk::Medium
        },
        confidence: if idle >= 90 {
            Confidence::High
        } else {
            Confidence::Medium
        },
        evidence,
        items,
    }
}

fn context_fact(conversation: &Conversation) -> String {
    let estimate = if conversation.context.estimated {
        " (estimated from its text)"
    } else {
        ""
    };
    format!(
        "{} messages, {} tokens of context{estimate}",
        conversation.messages, conversation.context.tokens
    )
}

impl reclaim::Scanner for Similar {
    fn name(&self) -> &'static str {
        "sessions.similar"
    }

    fn scan(&self, context: &reclaim::Context) -> Findings {
        let listing = crate::conversations(context, &self.options);
        let clusters = crate::similar::clusters(&listing.conversations, self.options.similarity);
        let by_key: BTreeMap<String, &Conversation> =
            listing.conversations.iter().map(|c| (c.key(), c)).collect();
        let mut findings = Findings {
            notes: listing.notes.clone(),
            ..Findings::default()
        };
        for cluster in &clusters {
            match merge_then_delete(self.name(), cluster, &by_key, context) {
                Ok(candidate) => findings.candidates.push(candidate),
                Err(why) => findings.refused.push(Refused {
                    what: format!(
                        "{} similar conversations in {}",
                        cluster.members.len(),
                        cluster.project
                    ),
                    why,
                }),
            }
        }
        findings
    }
}

fn merge_then_delete(
    source: &str,
    cluster: &Cluster,
    by_key: &BTreeMap<String, &Conversation>,
    context: &reclaim::Context,
) -> Result<Candidate, String> {
    let newest = cluster.newest().ok_or("the cluster is empty")?;
    let mut items = Vec::new();
    let mut evidence = vec![Evidence::fact(format!(
        "{} conversations in {} share {:.0}% of their prompts' word runs",
        cluster.members.len(),
        cluster.project,
        cluster.score * 100.0
    ))];
    evidence.push(Evidence::fact(format!(
        "Kept: the newest, {}",
        newest.title
    )));
    for member in cluster.members.iter().skip(1) {
        let Some(conversation) = by_key.get(&member.key) else {
            continue;
        };
        match items_of_member(conversation, context) {
            Ok(found) => items.extend(found),
            Err(why) => evidence.push(Evidence::fact(format!(
                "Not offered: {} ({why})",
                member.title
            ))),
        }
    }
    if items.is_empty() {
        return Err("none of the older ones can be taken away here".to_owned());
    }
    let bytes = items
        .iter()
        .fold(0_u64, |sum, item: &Item| sum.saturating_add(item.bytes));
    let risky = items
        .iter()
        .any(|item| matches!(item.action, Action::Run { .. }));
    Ok(Candidate {
        id: format!("{source}:{}", newest.key),
        source: source.to_owned(),
        kind: Kind::Conversation,
        title: format!(
            "Merge, then delete: {} similar conversations in {}",
            cluster.members.len(),
            cluster.project
        ),
        detail: "Merge the cluster into one document first (sessions::merge); then all but the newest go".to_owned(),
        bytes,
        risk: if risky { Risk::High } else { Risk::Medium },
        confidence: if cluster.score >= 0.6 { Confidence::Medium } else { Confidence::Low },
        evidence,
        items,
    })
}

fn items_of_member(
    conversation: &Conversation,
    context: &reclaim::Context,
) -> Result<Vec<Item>, String> {
    let mut found = items(conversation, context)?;
    for item in &mut found {
        item.key = format!("{}:{}", conversation.key(), item.key);
        item.label = format!("{}: {}", conversation.title, item.label);
    }
    Ok(found)
}

impl reclaim::Scanner for Workspaces {
    fn name(&self) -> &'static str {
        "sessions.workspaces"
    }

    fn scan(&self, context: &reclaim::Context) -> Findings {
        let mut findings = Findings::default();
        for workspace in crate::workspaces(context, &self.options) {
            let refusal = if workspace.removable() {
                context
                    .guard
                    .allows_name(&workspace.path)
                    .err()
                    .map(|refusal| refusal.to_string())
            } else {
                Some(workspace.reasons().join("; "))
            };
            match refusal {
                Some(why) => findings.refused.push(Refused {
                    what: workspace.path.to_string_lossy().into_owned(),
                    why,
                }),
                None => findings
                    .candidates
                    .push(workspace_candidate(self.name(), &workspace)),
            }
        }
        findings
    }
}

fn workspace_candidate(source: &str, workspace: &Workspace) -> Candidate {
    let path = workspace.path.clone();
    let (action, risk) = match (&workspace.kind, &workspace.git) {
        (WorkspaceKind::GitWorktree, Some(git)) => (
            Action::Run {
                argv: vec![
                    "git".to_owned(),
                    "-C".to_owned(),
                    git.main_repo.to_string_lossy().into_owned(),
                    "worktree".to_owned(),
                    "remove".to_owned(),
                    path.to_string_lossy().into_owned(),
                ],
            },
            Risk::Medium,
        ),
        _ if workspace.bytes < TRASH_LIMIT => (Action::Trash { path: path.clone() }, Risk::Medium),
        _ => (Action::Delete { path: path.clone() }, Risk::High),
    };
    Candidate {
        id: format!("{source}:{}", path.display()),
        source: source.to_owned(),
        kind: Kind::Workspace,
        title: format!(
            "{} workspace: {}",
            workspace.agent,
            crate::util::name_of(&path)
        ),
        detail: workspace_detail(workspace),
        bytes: workspace.bytes,
        risk,
        confidence: if workspace.conversations.is_empty() {
            Confidence::Medium
        } else {
            Confidence::High
        },
        evidence: workspace_evidence(workspace),
        items: vec![Item {
            key: path.to_string_lossy().into_owned(),
            label: path.to_string_lossy().into_owned(),
            bytes: workspace.bytes,
            modified: Some(workspace.last_change),
            action,
        }],
    }
}

fn workspace_detail(workspace: &Workspace) -> String {
    match workspace.kind {
        WorkspaceKind::GitWorktree => {
            "A linked git worktree; its branch stays in the main repository".to_owned()
        }
        WorkspaceKind::GitRepository => {
            "A git repository of its own, with every commit on a remote".to_owned()
        }
        WorkspaceKind::Folder => {
            "A folder git does not know; whatever is in it may be the only copy".to_owned()
        }
    }
}

fn workspace_evidence(workspace: &Workspace) -> Vec<Evidence> {
    let mut out = vec![Evidence::at(
        "Nothing in it changed since",
        workspace.last_change,
    )];
    if workspace.git.is_some() {
        out.push(Evidence::fact(
            "No changed or untracked files, no commits missing from a remote, no stash entries",
        ));
    }
    out.push(Evidence::fact(
        "No process has its folder in it or a file in it open",
    ));
    if !workspace.conversations.is_empty() {
        out.push(Evidence::fact(format!(
            "Worked in by {}",
            workspace.conversations.join(", ")
        )));
    }
    if workspace.partial {
        out.push(Evidence::fact(
            "It was too big to measure fully; the size is a floor",
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use reclaim::Scanner;

    #[test]
    fn a_stale_claude_session_is_one_trash_candidate() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let project = home.join(".claude/projects/-home-me-app");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            project.join("s1.jsonl"),
            "{\"type\":\"user\",\"cwd\":\"/home/me/app\",\"timestamp\":\"2026-01-01T00:00:00Z\",\"message\":{\"role\":\"user\",\"content\":\"hello\"}}\n",
        )
        .unwrap();
        let now = jiff::Timestamp::now()
            .as_second()
            .saturating_add(400 * 86_400);
        let context = reclaim::Context::under(&home, now).unwrap();
        let findings = Conversations::default().scan(&context);
        let candidate = findings.candidates.first().unwrap();
        assert_eq!(candidate.id, "sessions.conversations:claude-code:s1");
        assert_eq!(candidate.kind, Kind::Conversation);
        assert!(candidate.undoable());
        assert_eq!(candidate.items.len(), 1);

        let fresh = reclaim::Context::under(&home, jiff::Timestamp::now().as_second()).unwrap();
        assert_eq!(
            Conversations::default().scan(&fresh).candidates,
            [] as [reclaim::Candidate; 0]
        );
    }
}
