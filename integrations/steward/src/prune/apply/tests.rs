use super::*;
use crate::prune::db::By;
use reclaim::{Candidate, Confidence, Evidence, Item, Kind, Risk};
use std::cell::RefCell;

const NOW: i64 = 1_800_000_000;

fn ran(stdout: &str) -> sweep::host::Ran {
    sweep::host::Ran {
        success: true,
        stdout: stdout.to_owned(),
        stderr: String::new(),
    }
}

fn file_item(home: &Path, name: &str) -> Item {
    let path = home.join("stuff").join(name);
    let bytes = reclaim::size::measure(&path).unwrap().bytes;
    Item {
        key: name.to_owned(),
        label: name.to_owned(),
        bytes,
        modified: None,
        action: Action::Trash { path },
    }
}

fn candidate(home: &Path) -> Candidate {
    let mut items = vec![
        file_item(home, "a.txt"),
        file_item(home, "b.txt"),
        file_item(home, "c.txt"),
    ];
    items.push(Item {
        key: "package:foo".into(),
        label: "foo".into(),
        bytes: 0,
        modified: None,
        action: Action::Root {
            verb: "remove-packages".into(),
            args: vec!["foo".into()],
        },
    });
    items.push(Item {
        key: "run".into(),
        label: "a cleanup".into(),
        bytes: 0,
        modified: None,
        action: Action::Run {
            argv: vec!["true".into()],
        },
    });
    Candidate {
        id: "fake:x".into(),
        source: "fake".into(),
        kind: Kind::File,
        title: "x".into(),
        detail: String::new(),
        bytes: items.iter().map(|item| item.bytes).sum(),
        risk: Risk::Low,
        confidence: Confidence::High,
        evidence: vec![Evidence::fact("unused")],
        items,
    }
}

fn home() -> (tempfile::TempDir, Places, Context) {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(home.join("stuff")).unwrap();
    for name in ["a.txt", "b.txt", "c.txt"] {
        std::fs::write(home.join("stuff").join(name), vec![b'x'; 40_000]).unwrap();
    }
    let places = Places::under(&home);
    let context = places.context(NOW, &[]).unwrap();
    (dir, places, context)
}

fn assert_partial(applied: &Applied, places: &Places) {
    assert_eq!(applied.status, Status::Partial);
    let result = |key: &str| {
        applied
            .items
            .iter()
            .find(|item| item.key == key)
            .map(|item| item.result.clone())
            .unwrap()
    };
    assert_eq!(result("a.txt"), "done");
    assert_eq!(result("b.txt"), "refused");
    assert_eq!(result("c.txt"), "excluded");
    assert_eq!(result("package:foo"), "done");
    assert_eq!(result("run"), "done");
    assert!(applied.freed_bytes >= 40_000);
    assert!(!places.home.join("stuff/a.txt").exists());
    assert!(places.home.join("stuff/b.txt").exists());
    let journal = reclaim::journal::Journal::at(&places.journal())
        .records()
        .unwrap();
    assert_eq!(journal.len(), 3);
}

#[test]
fn an_approval_is_checked_again_and_refused_where_things_changed() {
    let (_dir, places, context) = home();
    let mut db = Db::in_memory().unwrap();
    db.upsert("fake", vec![candidate(&places.home)], NOW)
        .unwrap();
    let by = By {
        who: "cli",
        now: NOW,
    };
    db.approve("fake:x", &["c.txt".to_owned()], by).unwrap();
    std::fs::write(places.home.join("stuff/b.txt"), vec![b'y'; 90_000]).unwrap();
    let home = places.home.clone();
    let argvs = RefCell::new(Vec::new());
    let mut rescan = |_: &Db, source: &str| {
        assert_eq!(source, "fake");
        Ok(Findings {
            candidates: vec![candidate(&home)],
            ..Findings::default()
        })
    };
    let mut run = |argv: &[String], _: &Path| {
        assert_eq!(argv, ["true"]);
        Ok(ran(""))
    };
    let mut root = |argv: &[String]| {
        argvs.borrow_mut().push(argv.to_vec());
        Ok(ran(
            r#"[{"verb":"remove-packages","ok":true,"message":"removed foo"}]"#,
        ))
    };
    let mut env = Env {
        places: &places,
        context: &context,
        who: "cli",
        now: NOW,
        sessions: sessions::Options::default(),
        rescan: &mut rescan,
        run: &mut run,
        root: &mut root,
        exe: PathBuf::from("/usr/bin/steward"),
    };
    let applied = apply(&mut db, "fake:x", &mut env).unwrap();
    assert_partial(&applied, &places);
    assert_eq!(
        argvs.borrow().as_slice(),
        [[
            "pkexec",
            "/usr/bin/steward",
            "root",
            "remove-packages",
            "foo"
        ]
        .map(String::from)
        .to_vec()]
    );
    assert_eq!(db.get("fake:x").unwrap().status, Status::Partial);

    let undone = undo(&db, "fake:x", &places, by).unwrap();
    assert_eq!(undone.restored, 1);
    assert!(places.home.join("stuff/a.txt").exists());
    assert_eq!(db.get("fake:x").unwrap().status, Status::Open);
}

#[test]
fn only_an_approved_proposal_is_applied_and_a_vanished_one_is_refused() {
    let (_dir, places, context) = home();
    let mut db = Db::in_memory().unwrap();
    db.upsert("fake", vec![candidate(&places.home)], NOW)
        .unwrap();
    let mut rescan = |_: &Db, _: &str| Ok(Findings::default());
    let mut run =
        |_: &[String], _: &Path| -> Result<sweep::host::Ran, String> { panic!("nothing may run") };
    let mut root =
        |_: &[String]| -> Result<sweep::host::Ran, String> { panic!("nothing may run as root") };
    let mut env = Env {
        places: &places,
        context: &context,
        who: "cli",
        now: NOW,
        sessions: sessions::Options::default(),
        rescan: &mut rescan,
        run: &mut run,
        root: &mut root,
        exe: PathBuf::from("/usr/bin/steward"),
    };
    assert!(apply(&mut db, "fake:x", &mut env).is_err());
    db.approve(
        "fake:x",
        &[],
        By {
            who: "panel",
            now: NOW,
        },
    )
    .unwrap();
    let applied = apply(&mut db, "fake:x", &mut env).unwrap();
    assert_eq!(applied.status, Status::Failed);
    assert_eq!(applied.refused, 5);
    assert!(places.home.join("stuff/a.txt").exists());
}

#[test]
fn root_verbs_go_in_one_call_and_dashes_are_refused() {
    let exe = Path::new("/x/steward");
    let one = ["3".to_owned()];
    let two = ["a".to_owned(), "b".to_owned()];
    let argv = act::root_argv(exe, &[("pacman-cache", &one), ("remove-packages", &two)]).unwrap();
    assert_eq!(
        argv,
        [
            "pkexec",
            "/x/steward",
            "root",
            "pacman-cache",
            "3",
            "--",
            "remove-packages",
            "a",
            "b"
        ]
    );
    let dash = ["--".to_owned()];
    assert!(act::root_argv(exe, &[("remove-packages", &dash)]).is_err());
    assert!(act::root_argv(exe, &[("rm", &one)]).is_err());
}
