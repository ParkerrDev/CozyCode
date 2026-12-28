//! The JSON a panel, the CLI and the MCP server show: one shape for a
//! proposal everywhere, and the panel's whole picture from `prune.db` alone.
//!
//! Every size is in bytes and every time in seconds since the epoch.

use super::PruneError;
use super::db::{Count, Db, Filter, Note, Proposal, ScanRecord, Status};
use reclaim::{Action, Confidence, Evidence, Item, Risk};
use serde::Serialize;

/// An item bigger than this is never ticked for the person beforehand.
pub const PRESELECT_MAX_ITEM: u64 = 10 * 1024 * 1024 * 1024;
/// Items shown per proposal in the panel.
pub const PANEL_ITEMS: usize = 50;
/// Open proposals in the panel.
pub const PANEL_PROPOSALS: usize = 200;

/// One item of a proposal.
#[derive(Debug, Clone, Serialize)]
pub struct ItemView {
    pub key: String,
    pub label: String,
    pub bytes: u64,
    pub modified: Option<i64>,
    pub action: Action,
    /// Whether the person left it out.
    pub excluded: bool,
    /// Whether a panel ticks it before the person looks.
    pub preselected: bool,
}

/// A proposal as everything shows it.
#[derive(Debug, Clone, Serialize)]
pub struct ProposalView {
    pub id: String,
    pub source: String,
    pub kind: String,
    pub status: Status,
    pub title: String,
    pub detail: String,
    /// Bytes at the last scan.
    pub bytes: u64,
    /// Bytes when first offered, or when last decided.
    pub bytes_then: u64,
    pub risk: Risk,
    pub confidence: Confidence,
    pub preselected: bool,
    /// Whether any item needs root (polkit will ask).
    pub needs_root: bool,
    /// Whether every item goes to the Trash and can be put back.
    pub undoable: bool,
    pub first_seen: i64,
    pub last_seen: i64,
    pub decided_by: Option<String>,
    pub decided_at: Option<i64>,
    pub returned: Option<String>,
    pub priority: Option<u8>,
    pub evidence: Vec<Evidence>,
    pub items_total: usize,
    /// The bytes of the items not left out.
    pub items_bytes: u64,
    pub items: Vec<ItemView>,
    pub excluded: Vec<String>,
    pub notes: Vec<Note>,
    pub outcome: Option<serde_json::Value>,
}

/// Whether a candidate may be ticked beforehand at all.
#[must_use]
pub fn preselectable(risk: Risk, confidence: Confidence) -> bool {
    risk != Risk::High && confidence != Confidence::Low
}

fn item_view(item: &Item, excluded: bool, candidate_ticked: bool) -> ItemView {
    ItemView {
        key: item.key.clone(),
        label: item.label.clone(),
        bytes: item.bytes,
        modified: item.modified,
        action: item.action.clone(),
        excluded,
        preselected: candidate_ticked && !excluded && item.bytes <= PRESELECT_MAX_ITEM,
    }
}

/// The view of `proposal` with its `notes`, its items capped at `max_items`.
#[must_use]
pub fn proposal(proposal: &Proposal, notes: Vec<Note>, max_items: usize) -> ProposalView {
    let c = &proposal.candidate;
    let ticked = preselectable(c.risk, c.confidence);
    let is_out = |item: &Item| proposal.excluded.contains(&item.key);
    let items_bytes = c
        .items
        .iter()
        .filter(|item| !is_out(item))
        .fold(0_u64, |sum, item| sum.saturating_add(item.bytes));
    ProposalView {
        id: proposal.id.clone(),
        source: proposal.source.clone(),
        kind: proposal.kind.clone(),
        status: proposal.status,
        title: c.title.clone(),
        detail: c.detail.clone(),
        bytes: proposal.bytes_now,
        bytes_then: proposal.bytes_then,
        risk: c.risk,
        confidence: c.confidence,
        preselected: ticked,
        needs_root: c.needs_root(),
        undoable: c.items.iter().all(|item| item.action.undoable()),
        first_seen: proposal.first_seen,
        last_seen: proposal.last_seen,
        decided_by: proposal.decided_by.clone(),
        decided_at: proposal.decided_at,
        returned: proposal.returned.clone(),
        priority: proposal.priority,
        evidence: c.evidence.clone(),
        items_total: c.items.len(),
        items_bytes,
        items: c
            .items
            .iter()
            .take(max_items)
            .map(|item| item_view(item, is_out(item), ticked))
            .collect(),
        excluded: proposal.excluded.clone(),
        notes,
        outcome: proposal.outcome.clone(),
    }
}

/// The view of the proposal `id`, its items capped at `max_items`.
///
/// # Errors
/// When there is no such proposal or the database cannot be read.
pub fn one(db: &Db, id: &str, max_items: usize) -> Result<ProposalView, PruneError> {
    let stored = db.get(id)?;
    Ok(proposal(&stored, db.notes(id)?, max_items))
}

/// A page of proposals.
#[derive(Debug, Clone, Serialize)]
pub struct Page {
    pub total: u64,
    pub offset: usize,
    pub proposals: Vec<ProposalView>,
}

/// The proposals `filter` lets through, each with at most `max_items` items.
///
/// # Errors
/// When the database cannot be read.
pub fn list(db: &Db, filter: &Filter, max_items: usize) -> Result<Page, PruneError> {
    let total = db.count(filter)?;
    let mut proposals = Vec::new();
    for stored in db.list(filter)? {
        let notes = db.notes(&stored.id)?;
        proposals.push(proposal(&stored, notes, max_items));
    }
    Ok(Page {
        total,
        offset: filter.offset,
        proposals,
    })
}

/// Counts and bytes per status, and of open proposals per kind and source.
#[derive(Debug, Clone, Serialize)]
pub struct PanelCounts {
    pub status: Vec<Count>,
    pub kind: Vec<Count>,
    pub source: Vec<Count>,
    pub open_bytes: u64,
}

/// Everything a panel shows, read from `prune.db` alone.
#[derive(Debug, Clone, Serialize)]
pub struct Panel {
    pub schema: u32,
    pub generated_at: i64,
    pub counts: PanelCounts,
    /// How many open proposals there are; at most [`PANEL_PROPOSALS`] are
    /// listed, biggest first.
    pub open_total: u64,
    pub open: Vec<ProposalView>,
    /// Approved and waiting to be applied.
    pub approved: Vec<ProposalView>,
    pub scans: Vec<ScanRecord>,
    pub summaries: serde_json::Map<String, serde_json::Value>,
}

fn by_status(db: &Db, status: Status, limit: usize) -> Result<Page, PruneError> {
    let filter = Filter {
        status: Some(status),
        limit: Some(limit),
        ..Filter::default()
    };
    list(db, &filter, PANEL_ITEMS)
}

/// The panel's picture.
///
/// # Errors
/// When the database cannot be read.
pub fn panel(db: &Db, now: i64) -> Result<Panel, PruneError> {
    let counts = db.counts()?;
    let open = by_status(db, Status::Open, PANEL_PROPOSALS)?;
    let approved = by_status(db, Status::Approved, PANEL_PROPOSALS)?;
    let mut summaries = serde_json::Map::new();
    for summary in db.summaries()? {
        summaries.insert(
            summary.name,
            serde_json::json!({ "at": summary.at, "data": summary.data }),
        );
    }
    Ok(Panel {
        schema: 1,
        generated_at: now,
        counts: PanelCounts {
            status: counts.status,
            kind: counts.kind,
            source: counts.source,
            open_bytes: db.open_bytes()?,
        },
        open_total: open.total,
        open: open.proposals,
        approved: approved.proposals,
        scans: db.scans()?,
        summaries,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use reclaim::{Candidate, Kind};
    use std::path::PathBuf;

    fn candidate(risk: Risk, sizes: &[u64]) -> Candidate {
        Candidate {
            id: "s:a".into(),
            source: "s".into(),
            kind: Kind::Cache,
            title: "A".into(),
            detail: String::new(),
            bytes: sizes.iter().sum(),
            risk,
            confidence: Confidence::High,
            evidence: vec![Evidence::fact("old")],
            items: sizes
                .iter()
                .enumerate()
                .map(|(n, bytes)| Item {
                    key: format!("k{n}"),
                    label: format!("item {n}"),
                    bytes: *bytes,
                    modified: None,
                    action: Action::Trash {
                        path: PathBuf::from(format!("/x/{n}")),
                    },
                })
                .collect(),
        }
    }

    #[test]
    fn big_items_and_risky_candidates_are_never_ticked() {
        let mut db = Db::in_memory().unwrap();
        let huge = PRESELECT_MAX_ITEM + 1;
        db.upsert("s", vec![candidate(Risk::Low, &[5, huge, 7])], 1)
            .unwrap();
        let by = super::super::db::By { who: "cli", now: 2 };
        db.set_excluded("s:a", "k2", true, by).unwrap();
        let view = one(&db, "s:a", 2).unwrap();
        assert!(view.preselected);
        assert_eq!((view.items_total, view.items.len()), (3, 2));
        assert_eq!(view.items_bytes, huge.saturating_add(5));
        assert!(view.items[0].preselected);
        assert!(!view.items[1].preselected);
        assert!(view.undoable);
        assert!(!preselectable(Risk::High, Confidence::High));
        assert!(!preselectable(Risk::Low, Confidence::Low));
    }

    #[test]
    fn the_panel_reads_only_the_database() {
        let mut db = Db::in_memory().unwrap();
        db.upsert("s", vec![candidate(Risk::Medium, &[3])], 1)
            .unwrap();
        db.set_summary("disk", &serde_json::json!({"bytes": 9}), 1)
            .unwrap();
        let panel = panel(&db, 5).unwrap();
        assert_eq!((panel.open_total, panel.counts.open_bytes), (1, 3));
        assert_eq!(panel.summaries["disk"]["data"]["bytes"], 9);
        let text = serde_json::to_value(&panel).unwrap();
        assert_eq!(text["open"][0]["items"][0]["action"]["do"], "trash");
    }
}
