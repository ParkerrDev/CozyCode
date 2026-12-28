//! What the person's decisions teach: per source and kind, how far the bar
//! moves.
//!
//! The last [`WINDOW`] approvals and denials (an undo counts as a denial)
//! are read oldest first, starting from 1. Each denial multiplies the factor
//! by 1.5, up to [`MAX_FACTOR`]; each approval by 0.9, down to
//! [`MIN_FACTOR`]. A usage suggester's days (and, for large files, size)
//! are its base times the factor; any other source offers only candidates
//! of at least [`BASE_MIN_BYTES`] times the factor once the factor is above
//! one. Keeping is a hard rule, not a lesson, and is not counted. The factor
//! is kept in thousandths so no float is ever rounded into a threshold.

use super::config::MAX_DAYS;
use super::db::{Db, DbError, Decision};
use super::usage::Bar;
use serde::Serialize;

/// How many recent decisions count.
pub const WINDOW: usize = 20;
/// The factor, in thousandths, before any decision.
pub const ONE: u64 = 1_000;
/// The highest factor, in thousandths.
pub const MAX_FACTOR: u64 = 4_000;
/// The lowest factor, in thousandths.
pub const MIN_FACTOR: u64 = 500;
/// The size bar of a source without days of its own, at a factor of 1.
pub const BASE_MIN_BYTES: u64 = 1024 * 1024;

/// What was learned for one source and kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Learned {
    pub source: String,
    pub kind: String,
    /// In thousandths: 1500 is 1.5.
    pub factor_permille: u64,
    pub approvals: u32,
    pub denials: u32,
    /// Decisions counted, at most [`WINDOW`].
    pub decisions: u32,
    /// Decisions before this moment are not counted.
    pub reset_at: Option<i64>,
}

/// The factor from `decisions`, newest first: (permille, approvals, denials).
#[must_use]
pub fn factor(decisions: &[Decision]) -> (u64, u32, u32) {
    let mut permille = ONE;
    let (mut approvals, mut denials) = (0_u32, 0_u32);
    for decision in decisions.iter().take(WINDOW).rev() {
        match decision.decision.as_str() {
            "approve" => {
                permille = (permille.saturating_mul(9) / 10).max(MIN_FACTOR);
                approvals = approvals.saturating_add(1);
            }
            "deny" | "undo" => {
                permille = (permille.saturating_mul(3) / 2).min(MAX_FACTOR);
                denials = denials.saturating_add(1);
            }
            _ => {}
        }
    }
    (permille, approvals, denials)
}

/// `base` times `permille` thousandths, saturating.
#[must_use]
pub fn scaled(base: u64, permille: u64) -> u64 {
    let value = u128::from(base).saturating_mul(u128::from(permille)) / 1_000_u128;
    u64::try_from(value).unwrap_or(u64::MAX)
}

/// What the decisions on `(source, kind)` teach.
///
/// # Errors
/// When the database cannot be read.
pub fn learned(db: &Db, source: &str, kind: &str) -> Result<Learned, DbError> {
    let reset_at = db
        .setting(source, "reset_at")?
        .and_then(|text| text.parse::<i64>().ok());
    let decisions: Vec<Decision> = db
        .decisions_for(
            source,
            kind,
            reset_at.unwrap_or(0),
            WINDOW.saturating_mul(4),
        )?
        .into_iter()
        .filter(|d| matches!(d.decision.as_str(), "approve" | "deny" | "undo"))
        .take(WINDOW)
        .collect();
    let (factor_permille, approvals, denials) = factor(&decisions);
    Ok(Learned {
        source: source.to_owned(),
        kind: kind.to_owned(),
        factor_permille,
        approvals,
        denials,
        decisions: u32::try_from(decisions.len()).unwrap_or(u32::MAX),
        reset_at,
    })
}

impl Learned {
    /// Whether anything was learned: the factor moved.
    #[must_use]
    pub fn moved(&self) -> bool {
        self.factor_permille != ONE
    }

    /// The sentence that says why the bar is where it is, ending in
    /// `offered`: "only shots older than 68 days are offered".
    #[must_use]
    pub fn sentence(&self, label: &str, offered: &str) -> String {
        let (verb, count) = if self.factor_permille > ONE {
            ("denied", self.denials)
        } else {
            ("approved", self.approvals)
        };
        format!(
            "You {verb} {count} of the last {} {label} suggestions, so {offered} are offered",
            self.decisions
        )
    }

    /// The bar of a usage suggester whose base is `days` and `min_bytes`,
    /// moved by what was learned. `label` names the suggestions
    /// ("screenshot") and `things` what is offered ("shots").
    #[must_use]
    pub fn bar(&self, (days, min_bytes): (u64, u64), label: &str, things: &str) -> Bar {
        if !self.moved() {
            return Bar::new(days, min_bytes);
        }
        let days = scaled(days, self.factor_permille).clamp(1, MAX_DAYS);
        let min_bytes = scaled(min_bytes, self.factor_permille);
        let mut offered = format!("only {things} unused for {days} days or more");
        if min_bytes > 0 {
            offered = format!("{offered} and of {} or more", sweep::human(min_bytes));
        }
        Bar {
            days,
            min_bytes,
            learned: Some(self.sentence(label, &offered)),
        }
    }

    /// The size bar of a source with no days of its own: none until the
    /// person has denied more than approved.
    #[must_use]
    pub fn min_bytes(&self) -> Option<(u64, String)> {
        if self.factor_permille <= ONE {
            return None;
        }
        let bytes = scaled(BASE_MIN_BYTES, self.factor_permille);
        let offered = format!("only ones of {} or more", sweep::human(bytes));
        Some((bytes, self.sentence(&self.source, &offered)))
    }
}

/// Every source and kind decided on, with what was learned.
///
/// # Errors
/// When the database cannot be read.
pub fn all(db: &Db) -> Result<Vec<Learned>, DbError> {
    db.decided_pairs()?
        .iter()
        .map(|(source, kind)| learned(db, source, kind))
        .collect()
}

/// Forgets what was learned for `source`, or for every source decided on:
/// decisions before `now` no longer count. The history itself is kept.
///
/// # Errors
/// When the database cannot be written.
pub fn reset(db: &Db, source: Option<&str>, now: i64) -> Result<usize, DbError> {
    let mut sources: Vec<String> = match source {
        Some(source) => vec![source.to_owned()],
        None => db.decided_pairs()?.into_iter().map(|(s, _)| s).collect(),
    };
    sources.sort();
    sources.dedup();
    for source in &sources {
        db.set_setting(source, "reset_at", &now.to_string())?;
    }
    Ok(sources.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prune::db::decide::By;

    fn decision(what: &str) -> Decision {
        Decision {
            id: 0,
            at: 0,
            proposal: String::new(),
            source: "usage.screenshots".into(),
            kind: "screenshot".into(),
            decision: what.into(),
            by: "cli".into(),
            bytes: 0,
            detail: String::new(),
        }
    }

    #[test]
    fn denials_raise_the_bar_approvals_lower_it_and_both_are_bounded() {
        assert_eq!(factor(&[]).0, ONE);
        let denied: Vec<Decision> = ["deny", "deny", "approve", "deny"].map(decision).to_vec();
        assert_eq!(factor(&denied), (3_037, 1, 3));
        let many = vec![decision("deny"); 30];
        assert_eq!(factor(&many).0, MAX_FACTOR);
        let liked = vec![decision("approve"); 30];
        assert_eq!(factor(&liked).0, MIN_FACTOR);
        assert_eq!(factor(&[decision("keep")]).0, ONE);
    }

    #[test]
    fn the_bar_says_which_threshold_applied_and_why() {
        let learned = Learned {
            source: "usage.screenshots".into(),
            kind: "screenshot".into(),
            factor_permille: 2_250,
            approvals: 1,
            denials: 3,
            decisions: 4,
            reset_at: None,
        };
        let bar = learned.bar((30, 0), "screenshot", "shots");
        assert_eq!(bar.days, 67);
        assert_eq!(
            bar.learned.as_deref(),
            Some(
                "You denied 3 of the last 4 screenshot suggestions, so only shots unused for 67 days or more are offered"
            )
        );
        assert!(learned.min_bytes().is_some());
        let none = Learned {
            factor_permille: ONE,
            ..learned
        };
        assert_eq!(none.bar((30, 0), "screenshot", "shots"), Bar::new(30, 0));
        assert!(none.min_bytes().is_none());
    }

    #[test]
    fn the_database_teaches_and_a_reset_forgets() {
        let mut db = Db::in_memory().unwrap();
        let candidate = |id: &str| reclaim::Candidate {
            id: id.into(),
            source: "s".into(),
            kind: reclaim::Kind::Screenshot,
            title: String::new(),
            detail: String::new(),
            bytes: 1,
            risk: reclaim::Risk::Low,
            confidence: reclaim::Confidence::High,
            evidence: vec![],
            items: vec![],
        };
        db.upsert("s", vec![candidate("a"), candidate("b")], 0)
            .unwrap();
        let by = By {
            who: "cli",
            now: 10,
        };
        db.deny("a", None, by).unwrap();
        db.deny("b", None, by).unwrap();
        let learned = learned(&db, "s", "screenshot").unwrap();
        assert_eq!((learned.denials, learned.factor_permille), (2, 2_250));
        assert_eq!(all(&db).unwrap().len(), 1);
        reset(&db, None, 11).unwrap();
        assert_eq!(
            super::learned(&db, "s", "screenshot")
                .unwrap()
                .factor_permille,
            ONE
        );
    }
}
