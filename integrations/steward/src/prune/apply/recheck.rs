//! The check before anything is taken: the approval against a fresh scan.

use super::{Env, ItemOutcome, action_name, action_target};
use crate::prune::PruneError;
use crate::prune::db::{Db, Proposal};
use reclaim::{Action, Item};

/// How far a size may move, in tenths of the size offered, before the item
/// is refused.
const SIZE_TENTHS: u128 = 1;

/// What survived the check, and what did not.
#[derive(Debug, Default)]
pub struct Checked {
    /// The items to take, as the fresh scan sees them.
    pub items: Vec<Item>,
    /// Items left out or refused, with why.
    pub skipped: Vec<ItemOutcome>,
}

fn skipped(item: &Item, result: &str, message: String) -> ItemOutcome {
    ItemOutcome {
        key: item.key.clone(),
        label: item.label.clone(),
        action: action_name(&item.action).to_owned(),
        target: action_target(&item.action),
        result: result.to_owned(),
        bytes: 0,
        message,
    }
}

/// Whether `now` is more than a tenth away from `then`.
fn moved(then: u64, now: u64) -> bool {
    let difference = u128::from(then.abs_diff(now)).saturating_mul(10);
    difference > u128::from(then).saturating_mul(SIZE_TENTHS)
}

/// The fresh item for `stored`, or why it is refused.
fn judge(stored: &Item, fresh: Option<&Item>) -> Result<Item, String> {
    let fresh = fresh.ok_or("a fresh scan no longer offers it")?;
    if fresh.action != stored.action {
        return Err("what taking it would do has changed".to_owned());
    }
    if let Some(path) = fresh.action.path()
        && std::fs::symlink_metadata(path).is_err()
    {
        return Err(format!("{} is gone", path.display()));
    }
    if moved(stored.bytes, fresh.bytes) {
        return Err(format!(
            "its size moved from {} to {} bytes, more than a tenth",
            stored.bytes, fresh.bytes
        ));
    }
    if let (Some(then), Some(now)) = (stored.modified, fresh.modified)
        && then != now
    {
        return Err(format!(
            "it changed at {now}, after it was offered at {then}"
        ));
    }
    Ok(fresh.clone())
}

/// An agent's suggestion has no scanner: each path is measured again.
fn measured(stored: &[Item]) -> Vec<Item> {
    stored
        .iter()
        .filter_map(|item| {
            let Action::Trash { path } = &item.action else {
                return None;
            };
            let measure = reclaim::size::measure(path).ok()?;
            Some(Item {
                bytes: measure.bytes,
                modified: Some(measure.newest_change),
                ..item.clone()
            })
        })
        .collect()
}

/// Checks `proposal` against what its source finds now.
///
/// # Errors
/// When the source cannot be scanned again.
pub fn recheck(db: &Db, proposal: &Proposal, env: &mut Env<'_>) -> Result<Checked, PruneError> {
    let stored = &proposal.candidate.items;
    let fresh: Vec<Item> = if proposal.source.starts_with("agent:") {
        measured(stored)
    } else {
        let findings = (env.rescan)(db, &proposal.source)?;
        findings
            .candidates
            .into_iter()
            .find(|candidate| candidate.id == proposal.id)
            .map(|candidate| candidate.items)
            .unwrap_or_default()
    };
    let mut checked = Checked::default();
    for item in stored {
        if proposal.excluded.contains(&item.key) {
            checked.skipped.push(skipped(
                item,
                "excluded",
                "left out by the person".to_owned(),
            ));
            continue;
        }
        let found = fresh.iter().find(|f| f.key == item.key);
        match judge(item, found) {
            Ok(fresh) => checked.items.push(fresh),
            Err(why) => checked.skipped.push(skipped(item, "refused", why)),
        }
    }
    Ok(checked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tenth_is_the_most_a_size_may_move() {
        assert!(!moved(100, 110));
        assert!(moved(100, 111));
        assert!(!moved(100, 90));
        assert!(moved(100, 89));
        assert!(!moved(0, 0));
        assert!(moved(0, 1));
    }
}
