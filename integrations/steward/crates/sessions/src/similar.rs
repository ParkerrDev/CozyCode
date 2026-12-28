//! Which conversations are about the same thing: the same project, and
//! prompts that share many runs of three words.
//!
//! Each conversation's prompts become a set of hashed word shingles (three
//! words each, or single words for a very short prompt). Two conversations
//! in one project are linked when the Jaccard similarity of their sets (what
//! they share over what either has) reaches the threshold, and a cluster is
//! everything linked, directly or through others. It is deterministic: no
//! model, no network, the same answer every time for the same input.

use crate::model::Conversation;
use serde::Serialize;
use std::collections::BTreeMap;

/// The most shingles kept per conversation.
const MAX_SHINGLES: usize = 2_000;
/// The most conversations compared within one project.
const MAX_PER_PROJECT: usize = 600;
/// Words in a shingle.
const SHINGLE: usize = 3;

/// One conversation in a cluster.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Member {
    /// `<tool>:<id>`.
    pub key: String,
    pub title: String,
    pub last_activity: Option<i64>,
    pub bytes: u64,
}

/// Conversations about one thing.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Cluster {
    /// The project they share.
    pub project: String,
    /// The mean similarity of the links that hold the cluster together, 0 to 1.
    pub score: f64,
    /// The members, newest first.
    pub members: Vec<Member>,
    /// Bytes on disk of all of them.
    pub bytes: u64,
}

impl Cluster {
    /// The newest member: the one kept when the rest go after a merge.
    #[must_use]
    pub fn newest(&self) -> Option<&Member> {
        self.members.first()
    }
}

/// FNV-1a, 64 bits: a stable hash for shingles and file names.
#[must_use]
pub fn hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |state, byte| {
        (state ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The hashed shingles of a text, sorted and without repeats.
#[must_use]
pub fn shingles(text: &str) -> Vec<u64> {
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.chars().count() >= 2)
        .take(MAX_SHINGLES.saturating_add(SHINGLE))
        .collect();
    let mut out: Vec<u64> = if words.len() < SHINGLE {
        words.iter().map(|word| hash(word)).collect()
    } else {
        words
            .windows(SHINGLE)
            .map(|window| hash(&window.join(" ")))
            .collect()
    };
    out.sort_unstable();
    out.dedup();
    out.truncate(MAX_SHINGLES);
    out
}

/// What two sorted sets share over what either has.
#[must_use]
pub fn jaccard(a: &[u64], b: &[u64]) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let (mut i, mut j, mut shared) = (0_usize, 0_usize, 0_u32);
    while let (Some(x), Some(y)) = (a.get(i), b.get(j)) {
        match x.cmp(y) {
            std::cmp::Ordering::Less => i = i.saturating_add(1),
            std::cmp::Ordering::Greater => j = j.saturating_add(1),
            std::cmp::Ordering::Equal => {
                shared = shared.saturating_add(1);
                i = i.saturating_add(1);
                j = j.saturating_add(1);
            }
        }
    }
    let total = u32::try_from(a.len().saturating_add(b.len())).unwrap_or(u32::MAX);
    f64::from(shared) / f64::from(total.saturating_sub(shared).max(1))
}

/// The clusters among `conversations`: groups of two or more in one project
/// whose prompts are at least `threshold` alike. Subagents' conversations are
/// left out, being parts of their parent's.
#[must_use]
pub fn clusters(conversations: &[Conversation], threshold: f64) -> Vec<Cluster> {
    let mut projects: BTreeMap<String, Vec<&Conversation>> = BTreeMap::new();
    for conversation in conversations {
        let Some(project) = &conversation.project else {
            continue;
        };
        if conversation.parent.is_some() || conversation.prompts.trim().is_empty() {
            continue;
        }
        let group = projects
            .entry(project.trim_end_matches('/').to_owned())
            .or_default();
        if group.len() < MAX_PER_PROJECT {
            group.push(conversation);
        }
    }
    let mut out = Vec::new();
    for (project, mut group) in projects {
        group.sort_by_key(|conversation| conversation.key());
        out.extend(project_clusters(&project, &group, threshold));
    }
    out.sort_by(|a, b| {
        b.bytes
            .cmp(&a.bytes)
            .then_with(|| a.project.cmp(&b.project))
    });
    out
}

fn project_clusters(project: &str, group: &[&Conversation], threshold: f64) -> Vec<Cluster> {
    let sets: Vec<Vec<u64>> = group.iter().map(|c| shingles(&c.prompts)).collect();
    let mut parent: Vec<usize> = (0..group.len()).collect();
    let mut links: Vec<(usize, f64)> = Vec::new();
    for (i, a) in sets.iter().enumerate() {
        for (j, b) in sets.iter().enumerate().skip(i.saturating_add(1)) {
            let score = jaccard(a, b);
            if score >= threshold {
                let root = find(&mut parent, i);
                let other = find(&mut parent, j);
                if let Some(slot) = parent.get_mut(other) {
                    *slot = root;
                }
                links.push((i, score));
            }
        }
    }
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for index in 0..group.len() {
        let root = find(&mut parent, index);
        groups.entry(root).or_default().push(index);
    }
    let mut scores: BTreeMap<usize, (f64, u32)> = BTreeMap::new();
    for (index, score) in links {
        let root = find(&mut parent, index);
        let entry = scores.entry(root).or_insert((0.0, 0));
        *entry = (entry.0 + score, entry.1.saturating_add(1));
    }
    groups
        .into_iter()
        .filter(|(_, indices)| indices.len() > 1)
        .map(|(root, indices)| {
            let (sum, count) = scores.get(&root).copied().unwrap_or((0.0, 1));
            cluster(project, group, &indices, sum / f64::from(count.max(1)))
        })
        .collect()
}

/// The root of `index`'s set, halving the path as it goes; bounded by the
/// number of sets.
fn find(parent: &mut [usize], index: usize) -> usize {
    let mut current = index;
    for _ in 0..parent.len() {
        let Some(&up) = parent.get(current) else {
            return current;
        };
        if up == current {
            return current;
        }
        let grand = parent.get(up).copied().unwrap_or(up);
        if let Some(slot) = parent.get_mut(current) {
            *slot = grand;
        }
        current = grand;
    }
    current
}

fn cluster(project: &str, group: &[&Conversation], indices: &[usize], score: f64) -> Cluster {
    let mut members: Vec<Member> = indices
        .iter()
        .filter_map(|&index| group.get(index))
        .map(|conversation| Member {
            key: conversation.key(),
            title: conversation.title.clone(),
            last_activity: conversation.last_activity,
            bytes: conversation.bytes,
        })
        .collect();
    members.sort_by(|a, b| {
        b.last_activity
            .cmp(&a.last_activity)
            .then_with(|| a.key.cmp(&b.key))
    });
    let bytes = members
        .iter()
        .fold(0_u64, |sum, member| sum.saturating_add(member.bytes));
    Cluster {
        project: project.to_owned(),
        score: (score * 1000.0).round() / 1000.0,
        members,
        bytes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ContextSize, Removal, Tool};

    fn conversation(id: &str, project: &str, prompts: &str, last: i64) -> Conversation {
        Conversation {
            tool: Tool::ClaudeCode,
            id: id.to_owned(),
            title: id.to_owned(),
            project: Some(project.to_owned()),
            created: None,
            last_activity: Some(last),
            messages: 1,
            partial: false,
            bytes: 10,
            context: ContextSize::default(),
            parent: None,
            files: Vec::new(),
            database: None,
            removal: Removal::Trash,
            prompts: prompts.to_owned(),
        }
    }

    #[test]
    fn alike_prompts_in_one_project_cluster_and_others_do_not() {
        let all = [
            conversation(
                "a",
                "/p",
                "fix the login page so the button works on mobile",
                1,
            ),
            conversation(
                "b",
                "/p/",
                "please fix the login page so the button works on mobile phones",
                3,
            ),
            conversation(
                "c",
                "/p",
                "write a poem about the sea and the moon tonight",
                2,
            ),
            conversation(
                "d",
                "/q",
                "fix the login page so the button works on mobile",
                4,
            ),
        ];
        let found = clusters(&all, 0.35);
        assert_eq!(found.len(), 1);
        let cluster = found.first().unwrap();
        assert_eq!(cluster.project, "/p");
        let keys: Vec<&str> = cluster.members.iter().map(|m| m.key.as_str()).collect();
        assert_eq!(keys, ["claude-code:b", "claude-code:a"]);
        assert!(cluster.score > 0.35 && cluster.score <= 1.0);
        assert_eq!(clusters(&all, 0.35), found);
    }

    #[test]
    fn jaccard_of_sets() {
        assert!((jaccard(&[1, 2, 3], &[2, 3, 4]) - 0.5).abs() < 1e-9);
        assert!(jaccard(&[], &[1]).abs() < 1e-9);
        assert_eq!(shingles("a b"), Vec::<u64>::new());
        assert_eq!(shingles("hello there").len(), 2);
    }
}
