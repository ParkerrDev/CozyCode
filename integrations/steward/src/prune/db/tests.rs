use super::decide::By;
use super::*;
use reclaim::{Action, Confidence, Item, Kind, Risk};

const DAY: i64 = 86_400;

fn item(key: &str, bytes: u64) -> Item {
    Item {
        key: key.into(),
        label: key.into(),
        bytes,
        modified: Some(1),
        action: Action::Trash {
            path: format!("/home/me/{key}").into(),
        },
    }
}

fn candidate(id: &str, items: Vec<Item>) -> Candidate {
    let bytes = items.iter().map(|item| item.bytes).sum();
    Candidate {
        id: format!("s:{id}"),
        source: "s".into(),
        kind: Kind::Screenshot,
        title: id.into(),
        detail: String::new(),
        bytes,
        risk: Risk::Low,
        confidence: Confidence::High,
        evidence: vec![],
        items,
    }
}

fn by(now: i64) -> By<'static> {
    By { who: "cli", now }
}

#[test]
fn a_rescan_adds_updates_and_marks_what_it_no_longer_finds_gone() {
    let mut db = Db::in_memory().unwrap();
    let first = db
        .upsert(
            "s",
            vec![
                candidate("a", vec![item("a", 10)]),
                candidate("b", vec![item("b", 5)]),
            ],
            100,
        )
        .unwrap();
    assert_eq!(first.new, 2);
    let second = db
        .upsert("s", vec![candidate("a", vec![item("a", 12)])], 200)
        .unwrap();
    assert_eq!((second.updated, second.gone), (1, 1));
    let a = db.get("s:a").unwrap();
    assert_eq!(
        (
            a.status,
            a.bytes_then,
            a.bytes_now,
            a.first_seen,
            a.last_seen
        ),
        (Status::Open, 10, 12, 100, 200)
    );
    assert_eq!(db.get("s:b").unwrap().status, Status::Gone);
    let back = db
        .upsert("s", vec![candidate("b", vec![item("b", 5)])], 300)
        .unwrap();
    assert_eq!(back.new, 1);
    assert_eq!(db.get("s:b").unwrap().status, Status::Open);
    assert_eq!(db.get("s:a").unwrap().status, Status::Gone);
}

#[test]
fn a_denied_one_returns_only_when_it_grew_by_half_or_ninety_days_passed() {
    let mut db = Db::in_memory().unwrap();
    db.upsert("s", vec![candidate("a", vec![item("a", 100)])], 0)
        .unwrap();
    db.deny("s:a", Some("not yet"), by(10)).unwrap();
    let held = db
        .upsert("s", vec![candidate("a", vec![item("a", 140)])], 20)
        .unwrap();
    assert_eq!(held.held, 1);
    assert_eq!(db.get("s:a").unwrap().status, Status::Denied);
    let grew = db
        .upsert("s", vec![candidate("a", vec![item("a", 151)])], 30)
        .unwrap();
    assert_eq!(grew.returned, 1);
    let back = db.get("s:a").unwrap();
    assert_eq!(back.status, Status::Open);
    assert!(back.returned.as_deref().unwrap().contains("grew"));
    assert!(back.candidate.evidence[0].fact.starts_with("Offered again"));
    db.deny("s:a", None, by(40)).unwrap();
    db.upsert(
        "s",
        vec![candidate("a", vec![item("a", 151)])],
        40 + 89 * DAY,
    )
    .unwrap();
    assert_eq!(db.get("s:a").unwrap().status, Status::Denied);
    db.upsert(
        "s",
        vec![candidate("a", vec![item("a", 151)])],
        40 + 90 * DAY,
    )
    .unwrap();
    let aged = db.get("s:a").unwrap();
    assert!(aged.returned.unwrap().contains("90 days"), "aged");
    assert_eq!(db.notes("s:a").unwrap().len(), 1);
}

#[test]
fn a_kept_one_never_returns_and_a_kept_path_is_taken_out_of_every_candidate() {
    let mut db = Db::in_memory().unwrap();
    db.upsert("s", vec![candidate("a", vec![item("a", 1)])], 0)
        .unwrap();
    db.keep("s:a", by(1)).unwrap();
    let again = db
        .upsert(
            "s",
            vec![candidate("a", vec![item("a", 1_000_000)])],
            400 * DAY,
        )
        .unwrap();
    assert_eq!(again.kept_out, 1);
    assert_eq!(db.get("s:a").unwrap().status, Status::Kept);
    db.keep_path("/home/me/x*", by(2)).unwrap();
    db.upsert(
        "s",
        vec![
            candidate("b", vec![item("x1", 1), item("y", 2)]),
            candidate("c", vec![item("x2", 3)]),
        ],
        3,
    )
    .unwrap();
    let b = db.get("s:b").unwrap();
    assert_eq!(b.candidate.items.len(), 1);
    assert_eq!(b.bytes_now, 2);
    assert!(db.proposal("s:c").unwrap().is_none());
    assert!(matches_keep(
        "/home/me/Pictures",
        Path::new("/home/me/Pictures/a.png")
    ));
    assert!(!matches_keep(
        "/home/me/Pic",
        Path::new("/home/me/Pictures/a.png")
    ));
}

#[test]
fn approval_takes_exclusions_records_who_and_keeps_the_approved_candidate() {
    let mut db = Db::in_memory().unwrap();
    db.upsert(
        "s",
        vec![candidate("a", vec![item("a", 1), item("b", 2)])],
        0,
    )
    .unwrap();
    assert!(db.approve("s:a", &["nope".into()], by(1)).is_err());
    assert!(db.approve("s:a", &["a".into(), "b".into()], by(1)).is_err());
    let approved = db
        .approve(
            "s:a",
            &["a".into()],
            By {
                who: "panel",
                now: 2,
            },
        )
        .unwrap();
    assert_eq!(approved.status, Status::Approved);
    assert_eq!(approved.decided_by.as_deref(), Some("panel"));
    assert_eq!(approved.excluded, ["a"]);
    db.upsert(
        "s",
        vec![candidate("a", vec![item("a", 1), item("b", 9)])],
        3,
    )
    .unwrap();
    let still = db.get("s:a").unwrap();
    assert_eq!(
        still.candidate.items[1].bytes, 2,
        "the approved candidate stays"
    );
    assert_eq!(still.bytes_now, 10);
    let history = db.decisions(0, 10).unwrap();
    assert_eq!(history[0].decision, "approve");
    assert_eq!(history[0].by, "panel");
    db.set_excluded("s:a", "a", false, by(4)).unwrap();
    assert_eq!(db.get("s:a").unwrap().excluded, Vec::<String>::new());
}

#[test]
fn notes_scans_summaries_and_counts_are_kept() {
    let mut db = Db::in_memory().unwrap();
    db.upsert("s", vec![candidate("a", vec![item("a", 7)])], 0)
        .unwrap();
    db.note(
        "s:a",
        "big and old",
        Some(4),
        By {
            who: "agent:claude",
            now: 1,
        },
    )
    .unwrap();
    assert!(db.note("s:a", "x", Some(9), by(1)).is_err());
    let note = &db.notes("s:a").unwrap()[0];
    assert!(note.agent);
    assert_eq!(db.get("s:a").unwrap().priority, Some(4));
    db.record_scan(&ScanRecord {
        source: "s".into(),
        at: 5,
        took_ms: 3,
        budget_ms: 10,
        over_budget: false,
        candidates: 1,
        bytes: 7,
        refused: 0,
        notes: vec!["n".into()],
        error: None,
    })
    .unwrap();
    assert_eq!(db.scans().unwrap()[0].notes, ["n"]);
    db.set_summary("memory", &serde_json::json!({"x": 1}), 6)
        .unwrap();
    assert_eq!(db.summaries().unwrap()[0].data["x"], 1);
    let counts = db.counts().unwrap();
    assert_eq!(counts.status[0].name, "open");
    assert_eq!(counts.kind[0].bytes, 7);
    assert_eq!(db.open_bytes().unwrap(), 7);
}

#[test]
fn old_tidy_rows_become_usage_rows_when_the_database_opens() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("prune.db");
    {
        let mut db = Db::open(&path).unwrap();
        let mut old = candidate("x", vec![item("x", 7)]);
        old.id = "tidy.games:steam:1".into();
        old.source = "tidy.games".into();
        db.upsert("tidy.games", vec![old], 100).unwrap();
        db.approve("tidy.games:steam:1", &[], by(150)).unwrap();
    }
    let db = Db::open(&path).unwrap();
    let moved = db.get("usage.games:steam:1").unwrap();
    assert_eq!(moved.source, "usage.games");
    assert_eq!(moved.status, Status::Approved);
    assert!(db.get("tidy.games:steam:1").is_err());
    let again = Db::open(&path).unwrap();
    assert_eq!(again.get("usage.games:steam:1").unwrap().bytes_now, 7);
}
