//! The scanner `skills.duplicates`: one skill installed in several roots.
//!
//! Copies are the same skill when they share a name, the fingerprint of
//! their folder, or a description that is the same once case, punctuation
//! and spacing are set aside. Every agent that reads two copies pays for both
//! on every turn. A copy that is a link to another, or reached through a root
//! that is a link to another root, is the same folder and so is never a copy.
//!
//! The copy kept is the one that reaches the most agents. Another copy is
//! offered for the Trash only when every agent that reads it also reads a
//! copy that stays, so no agent loses the skill. Copies that agent-sync
//! manages, that a Claude Code plugin brought, that an agent shipped, or that
//! are reached only through links are never offered, and say why.

use crate::inventory;
use crate::model::{Agent, Attention, Skill};
use crate::roots::Options;
use crate::sync::{MANAGED, SyncState};
use reclaim::{
    Action, Candidate, Confidence, Context, Evidence, Findings, Item, Kind, Refused, Risk, Scanner,
};
use std::collections::BTreeMap;
use std::path::Path;

/// The scanner's name, the `source` of its candidates and the start of their
/// ids.
pub const NAME: &str = "skills.duplicates";

/// The shortest description that may make two skills the same on its own.
const MIN_DESCRIPTION: usize = 40;

/// The duplicates scanner, with the options its inventory is taken with.
#[derive(Debug, Clone)]
pub struct Duplicates {
    pub options: Options,
}

impl Default for Duplicates {
    fn default() -> Self {
        Self {
            options: Options::from_process(),
        }
    }
}

impl Scanner for Duplicates {
    fn name(&self) -> &'static str {
        NAME
    }

    fn scan(&self, context: &Context) -> Findings {
        let (inventory, sync) = inventory::collect(context, &self.options);
        let mut findings = plan(context, &inventory.skills, &sync);
        findings.notes.extend(
            inventory
                .notes
                .iter()
                .take(64)
                .map(|note| format!("{}: {}", note.what, note.detail)),
        );
        findings
    }
}

/// A description with case, punctuation and runs of space set aside.
fn normal(description: &str) -> String {
    let lowered: String = description
        .to_lowercase()
        .chars()
        .map(|ch| if ch.is_alphanumeric() { ch } else { ' ' })
        .collect();
    lowered.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The root of `index` in a union-find forest, in at most `parent.len()`
/// steps.
fn find(parent: &[usize], index: usize) -> usize {
    let mut at = index;
    for _ in 0..parent.len() {
        match parent.get(at) {
            Some(&up) if up != at => at = up,
            _ => break,
        }
    }
    at
}

/// The groups of skills that are copies of one another, each in order of
/// index, groups of one left out.
#[must_use]
pub fn groups(skills: &[Skill]) -> Vec<Vec<usize>> {
    let mut parent: Vec<usize> = (0..skills.len()).collect();
    let mut keys: BTreeMap<(u8, String), usize> = BTreeMap::new();
    for (index, skill) in skills.iter().enumerate() {
        let description = normal(&skill.description);
        let mut own = vec![
            (0_u8, skill.dir_name.clone()),
            (1, skill.content_hash.clone()),
        ];
        if description.chars().count() >= MIN_DESCRIPTION {
            own.push((2, description));
        }
        for key in own {
            let first = *keys.entry(key).or_insert(index);
            let (a, b) = (find(&parent, first), find(&parent, index));
            if let Some(slot) = parent.get_mut(a.max(b)) {
                *slot = a.min(b);
            }
        }
    }
    let mut by_root: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for index in 0..skills.len() {
        by_root.entry(find(&parent, index)).or_default().push(index);
    }
    by_root
        .into_values()
        .filter(|group| group.len() > 1)
        .collect()
}

/// Marks every skill that has a copy elsewhere.
pub fn mark(skills: &mut [Skill]) {
    for group in groups(skills) {
        for index in group {
            if let Some(skill) = skills.get_mut(index)
                && !skill.attention.contains(&Attention::Duplicate)
            {
                skill.attention.push(Attention::Duplicate);
            }
        }
    }
}

/// Why a copy may not be offered, if it may not.
fn kept_back(skill: &Skill, context: &Context, sync: &SyncState) -> Option<String> {
    if skill.builtin {
        return Some("shipped with the agent, which puts it back".into());
    }
    if let Some(origin) = &skill.origin {
        return Some(format!(
            "part of the Claude Code plugin {}: disable or uninstall the plugin instead",
            origin.plugin
        ));
    }
    if skill
        .mounts
        .iter()
        .any(|mount| sync.manages(&skill.dir_name, &mount.path, &skill.real_path))
    {
        return Some(MANAGED.into());
    }
    if !skill
        .mounts
        .iter()
        .any(|mount| mount.path == skill.real_path)
    {
        return Some(format!(
            "reached only through links; the folder they point at, {}, is not in an agent's skills folder",
            skill.real_path.display()
        ));
    }
    context
        .guard
        .allows_name(&skill.real_path)
        .err()
        .map(|refusal| refusal.to_string())
}

fn labels(agents: &[Agent]) -> String {
    agents
        .iter()
        .map(|agent| agent.label())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The candidates and refusals for every group of copies.
#[must_use]
pub fn plan(context: &Context, skills: &[Skill], sync: &SyncState) -> Findings {
    let mut findings = Findings::default();
    for group in groups(skills) {
        let members: Vec<&Skill> = group
            .iter()
            .filter_map(|index| skills.get(*index))
            .collect();
        if let Some(candidate) = group_plan(context, &members, sync, &mut findings.refused) {
            findings.candidates.push(candidate);
        }
    }
    findings.candidates.sort_by(|a, b| a.id.cmp(&b.id));
    findings
}

/// What one group's plan is made of while it is worked out.
struct Plan<'a> {
    kept: &'a Skill,
    staying: Vec<&'a Skill>,
    going: Vec<&'a Skill>,
    evidence: Vec<Evidence>,
}

fn reads(count: usize) -> &'static str {
    if count == 1 { "s" } else { "" }
}

fn group_plan(
    context: &Context,
    members: &[&Skill],
    sync: &SyncState,
    refused: &mut Vec<Refused>,
) -> Option<Candidate> {
    let mut ranked: Vec<(&Skill, Option<String>)> = members
        .iter()
        .map(|skill| (*skill, kept_back(skill, context, sync)))
        .collect();
    ranked.sort_by(|a, b| {
        b.0.agents
            .len()
            .cmp(&a.0.agents.len())
            .then(b.1.is_some().cmp(&a.1.is_some()))
            .then(a.0.real_path.cmp(&b.0.real_path))
    });
    let (kept, _) = *ranked.first()?;
    let mut plan = Plan {
        kept,
        staying: vec![kept],
        going: Vec::new(),
        evidence: vec![Evidence::fact(format!(
            "Keeps {}, which {} read{}",
            kept.real_path.display(),
            labels(&kept.agents),
            reads(kept.agents.len())
        ))],
    };
    let mut removable: Vec<&Skill> = Vec::new();
    for (skill, why) in ranked.iter().skip(1) {
        match why {
            Some(why) => {
                plan.staying.push(skill);
                refused.push(Refused {
                    what: skill.real_path.display().to_string(),
                    why: why.clone(),
                });
            }
            None => removable.push(skill),
        }
    }
    removable.sort_by(|a, b| {
        a.agents
            .len()
            .cmp(&b.agents.len())
            .then(a.real_path.cmp(&b.real_path))
    });
    for skill in removable {
        plan.consider(skill);
    }
    candidate(plan)
}

impl<'a> Plan<'a> {
    /// Lets `skill` go if every agent that reads it reads a copy that stays.
    fn consider(&mut self, skill: &'a Skill) {
        let covered: Vec<Agent> = self
            .staying
            .iter()
            .flat_map(|stay| stay.agents.iter().copied())
            .collect();
        let lost: Vec<Agent> = skill
            .agents
            .iter()
            .copied()
            .filter(|agent| !covered.contains(agent))
            .collect();
        if lost.is_empty() {
            self.going.push(skill);
            return;
        }
        self.evidence.push(Evidence::fact(format!(
            "{} stays: it is the only copy {} read{}",
            skill.real_path.display(),
            labels(&lost),
            reads(lost.len())
        )));
        self.staying.push(skill);
    }

    /// The tokens a turn each agent stops paying, and the sentence that says so.
    fn savings(&self) -> Evidence {
        let mut saved: BTreeMap<Agent, u64> = BTreeMap::new();
        for skill in &self.going {
            for state in skill.state.iter().filter(|state| state.loaded()) {
                let slot = saved.entry(state.agent).or_insert(0);
                *slot = slot.saturating_add(skill.tokens.always_on);
            }
        }
        let total: u64 = saved
            .values()
            .fold(0, |sum, tokens| sum.saturating_add(*tokens));
        let per_agent: Vec<String> = saved
            .iter()
            .map(|(agent, tokens)| format!("{tokens} in {}", agent.label()))
            .collect();
        let split = if per_agent.is_empty() {
            "none, every copy is switched off".to_owned()
        } else {
            per_agent.join(", ")
        };
        Evidence::fact(format!(
            "Saves about {total} tokens a turn across agents: {split}"
        ))
    }
}

fn item(skill: &Skill) -> Item {
    Item {
        key: skill.real_path.display().to_string(),
        label: skill.real_path.display().to_string(),
        bytes: skill.bytes,
        modified: skill.modified,
        action: Action::Trash {
            path: skill.real_path.clone(),
        },
    }
}

fn candidate(mut plan: Plan<'_>) -> Option<Candidate> {
    if plan.going.is_empty() {
        return None;
    }
    let kept = plan.kept;
    for skill in &plan.going {
        plan.evidence.push(copy_evidence(skill, kept));
    }
    plan.evidence.push(plan.savings());
    let items: Vec<Item> = plan.going.iter().map(|skill| item(skill)).collect();
    let same = plan
        .going
        .iter()
        .all(|skill| skill.content_hash == kept.content_hash);
    let same_name = plan
        .going
        .iter()
        .all(|skill| skill.dir_name == kept.dir_name);
    let count = plan.going.len();
    Some(Candidate {
        id: format!("{NAME}:{}", kept.dir_name),
        source: NAME.to_owned(),
        kind: Kind::Skill,
        title: format!(
            "{}, installed {} times",
            kept.dir_name,
            count.saturating_add(1)
        ),
        detail: format!(
            "{count} extra cop{} of the skill {}, read on top of the one kept",
            if count == 1 { "y" } else { "ies" },
            kept.dir_name
        ),
        bytes: items
            .iter()
            .fold(0, |sum: u64, item| sum.saturating_add(item.bytes)),
        risk: if same { Risk::Low } else { Risk::Medium },
        confidence: match (same, same_name) {
            (true, _) => Confidence::High,
            (false, true) => Confidence::Medium,
            (false, false) => Confidence::Low,
        },
        evidence: plan.evidence,
        items,
    })
}

fn copy_evidence(skill: &Skill, kept: &Skill) -> Evidence {
    let content = if skill.content_hash == kept.content_hash {
        "the same files".to_owned()
    } else {
        format!(
            "different content ({} against {})",
            skill.content_hash, kept.content_hash
        )
    };
    let name = if skill.dir_name == kept.dir_name {
        String::new()
    } else {
        format!(" under the name {}", skill.dir_name)
    };
    let links = skill
        .mounts
        .iter()
        .filter(|mount| mount.link)
        .map(|mount| mount.path.as_path())
        .collect::<std::collections::BTreeSet<&Path>>()
        .len();
    let dangling = if links == 0 {
        String::new()
    } else {
        format!(
            "; {links} link{} to it would be left dangling",
            if links == 1 { "" } else { "s" }
        )
    };
    Evidence::fact(format!(
        "{}{name} holds {content}, and {} read{} the kept copy too{dangling}",
        skill.real_path.display(),
        labels(&skill.agents),
        reads(skill.agents.len())
    ))
}
