use crate::{Source, Store};
use anyhow::{Context, Result};
use rusqlite::Connection;
use serde_json::json;
use std::fs;

#[test]
fn jsonl_is_repeatable_scoped_and_excludes_tool_data() -> Result<()> {
    let dir = tempfile::tempdir()?;
    // macOS hands out /var temp paths that resolve to /private/var.
    let canonical = dir.path().canonicalize()?;
    let home = canonical.as_path();
    let store = Store::at(home.join("state"))?;
    let codex = home.join(".codex/sessions/2026/12/12");
    let claude = home.join(".claude/projects/chat");
    fs::create_dir_all(&codex)?;
    fs::create_dir_all(&claude)?;
    let rows = [
        json!({"type":"session_meta","payload":{"id":"same","cwd":home}}),
        json!({"type":"response_item","payload":{"type":"message","role":"developer","content":"hidden"}}),
        json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Fix the build"}]}}),
        json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Done"}]}}),
    ];
    fs::write(
        codex.join("chat.jsonl"),
        rows.map(|v| v.to_string()).join("\n"),
    )?;
    let row = json!({"type":"user","sessionId":"same","uuid":"id","cwd":home,"message":{"role":"user","content":[{"type":"tool_result","text":"hidden"},{"type":"text","text":"Design sidebar"}]}});
    fs::write(claude.join("chat.jsonl"), row.to_string())?;
    assert_eq!(store.import_local(home, Source::Codex)?.added, 2);
    assert_eq!(store.import_local(home, Source::Claude)?.added, 1);
    let threads = store.snapshot()?.threads;
    assert_eq!(threads.len(), 2);
    let a = threads.first().context("first")?;
    let b = threads.last().context("last")?;
    assert_eq!(a.project, b.project);
    let msg = store.messages(b.id)?.first().context("question")?.clone();
    assert_eq!(msg.body, "Fix the build");
    store.edit(msg.id, "Local edit")?;
    assert_eq!(store.import_local(home, Source::Codex)?.added, 0);
    assert_eq!(
        store.messages(b.id)?.first().context("edit")?.body,
        "Local edit"
    );
    assert_eq!(
        store.messages(a.id)?.first().context("Claude")?.body,
        "Design sidebar"
    );
    assert_eq!(store.prompts("hidden")?, Vec::<String>::new());
    let project = store
        .snapshot()?
        .projects
        .into_iter()
        .find(|p| p.id == a.project)
        .context("original checkout")?;
    let path = claude.to_str().context("clone")?;
    store.edit_project(&project, "Renamed", path)?;
    let report = store.import_local(home, Source::Claude)?;
    assert_eq!((report.added, report.skipped), (0, 0));
    let updated = store
        .snapshot()?
        .projects
        .into_iter()
        .find(|p| p.id == a.project)
        .context("moved checkout")?;
    assert_eq!(updated.name, "Renamed");
    assert_eq!(updated.roots, [path]);
    Ok(())
}

#[test]
fn merge_during_run_keeps_originals_and_skips_new_output() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::at(dir.path())?;
    let a = store.thread(1, "Codex", None)?;
    let b = store.thread(1, "Claude", None)?;
    let db = store.writer()?;
    db.execute(
        "INSERT INTO messages(thread,role,body) VALUES(?,'user','Alpha'),(?,'assistant','Beta')",
        [a, b],
    )?;
    db.execute("UPDATE threads SET status='running' WHERE id=?", [a])?;
    let branch = store.snapshot_branch(a, None)?;
    let merged = store.snapshot_branch(a, Some(b))?;
    assert!(store.snapshot_branch(a, Some(a)).is_err());
    db.execute(
        "INSERT INTO messages(thread,role,body) VALUES(?,'assistant','Late')",
        [a],
    )?;
    assert_eq!(store.messages(branch.thread)?.len(), 1);
    assert_eq!(
        store
            .messages(merged.thread)?
            .iter()
            .map(|m| m.body.as_str())
            .collect::<Vec<_>>(),
        ["Alpha", "Beta"]
    );
    assert_eq!(store.messages(a)?.len(), 2);
    assert_eq!(store.thread_by_id(a)?.status, "running");
    assert!(
        store
            .edit(store.messages(a)?.first().context("live")?.id, "bad")
            .is_err()
    );
    assert_eq!(store.messages(b)?.len(), 1);
    Ok(())
}

#[test]
fn grouping_undo_and_project_edits_refuse_stale_writes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::at(dir.path())?;
    let a = store.thread(1, "Codex", None)?;
    let b = store.thread(1, "Claude", None)?;
    let db = store.writer()?;
    db.execute("INSERT INTO messages(thread,role,body) VALUES(?,'user','Design sidebar'),(?,'user','Fix search')",[a,b])?;
    let plan = store.organize_preview(false)?;
    let project = store
        .snapshot()?
        .projects
        .first()
        .context("project")?
        .clone();
    db.execute("UPDATE threads SET status='running' WHERE id=?", [a])?;
    assert!(store.organize_apply(&plan).is_err());
    assert!(store.groups()?.is_empty());
    db.execute("UPDATE threads SET status='idle' WHERE id=?", [a])?;
    store.organize_apply(&plan)?;
    assert_eq!(store.groups()?.get(&b).context("missing label")?, "Fixes");
    assert_eq!(store.thread_by_id(a)?.title, "Design sidebar");
    store.organize_undo()?;
    assert!(store.groups()?.is_empty());
    assert_eq!(store.thread_by_id(a)?.title, "New thread");
    let clone = tempfile::tempdir()?;
    let path = clone.path().to_str().context("folder")?;
    db.execute(
        "INSERT INTO bs_sessions VALUES(?,'old',1,'session',NULL)",
        [a],
    )?;
    store.edit_project(&project, "Renamed", path)?;
    assert_eq!(
        db.query_row("SELECT count(*) FROM bs_sessions", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    assert!(store.edit_project(&project, "Stale", path).is_err());
    assert_eq!(
        store.snapshot()?.projects.first().context("renamed")?.name,
        "Renamed"
    );
    Ok(())
}

#[test]
fn opencode_uses_text_parts_in_message_order() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join(".local/share/opencode");
    fs::create_dir_all(&root)?;
    let db = Connection::open(root.join("opencode.db"))?;
    db.execute_batch(
        r#"
    CREATE TABLE session(id,directory,title,time_created);
    CREATE TABLE message(id,session_id,time_created,data);
    CREATE TABLE part(id,session_id,message_id,time_created,data);
    INSERT INTO session VALUES('s','/repo','Trial',1);
    INSERT INTO message VALUES('m','s',1,'{"role":"user"}'),
    ('m2','s',2,'{"role":"assistant","providerID":"local","modelID":"test"}');
    INSERT INTO part VALUES('a','s','m',2,'{"type":"text","text":"Visible"}'),
    ('b','s','m',3,'{"type":"text","text":"Synthetic","synthetic":true}'),
    ('c','s','m',4,'{"type":"tool","text":"Hidden"}');
    "#,
    )?;
    let store = Store::at(dir.path().join("state"))?;
    assert_eq!(store.import_local(dir.path(), Source::OpenCode)?.added, 1);
    assert_eq!(store.import_local(dir.path(), Source::OpenCode)?.added, 0);
    assert_eq!(store.prompts("")?, ["Visible"]);
    let data = store.snapshot()?;
    let thread = data.threads.first().context("OpenCode")?;
    assert_eq!(thread.model.as_deref(), Some("local/test"));
    Ok(())
}

#[test]
fn labels_must_cover_each_thread_exactly_once() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::at(dir.path())?;
    let a = store.thread(1, "Codex", None)?;
    let b = store.thread(1, "Claude", None)?;
    store.writer()?.execute("INSERT INTO messages(thread,role,body) VALUES(?,'user','Design sidebar'),(?,'user','Fix search')",[a,b])?;
    let mut batch = store.organize_preview(false)?;
    let label = |id| json!({"id":id,"title":"Check sync","group":"Sync"});
    let response = |id| json!({"items":[label(a),label(id)]}).to_string();
    let original = batch.clone();
    assert!(super::decode(&mut batch, &response(a)).is_err());
    assert!(super::decode(&mut batch, &response(999)).is_err());
    assert_eq!(batch, original);
    super::decode(
        &mut batch,
        &format!("{}\n\nI grouped these together.", response(b)),
    )?;
    assert!(batch.iter().all(|p| p.group == "Sync"));
    Ok(())
}

#[test]
fn import_keeps_the_last_compatible_selection_and_respects_later_picks() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let store = Store::at(root.join("private"))?;
    let codex = root.join(".codex/sessions");
    let claude = root.join(".claude/projects");
    fs::create_dir_all(&codex)?;
    fs::create_dir_all(&claude)?;
    let records = [
        json!({"type":"session_meta","payload":{"id":"abc","cwd":root}}),
        json!({"type":"turn_context","payload":{"model":"older","effort":"low"}}),
        json!({"type":"response_item","payload":{"type":"message","role":"user","content":"Build"}}),
        json!({"type":"turn_context","payload":{"model":"latest","effort":"high"}}),
    ];
    fs::write(
        codex.join("a.jsonl"),
        records.map(|r| r.to_string()).join(
            "
",
        ),
    )?;
    fs::write(
        claude.join("a.jsonl"),
        json!({"type":"assistant","sessionId":"xyz","uuid":"answer",
        "cwd":root,"message":{"model":"claude-sonnet-4-6","role":"assistant","content":"Done"}})
        .to_string(),
    )?;
    store.import_local(root, Source::Codex)?;
    store.import_local(root, Source::Claude)?;
    let data = store.snapshot()?;
    let first = data
        .threads
        .iter()
        .find(|t| t.provider == "Codex")
        .context("Codex thread")?;
    assert_eq!(first.model.as_deref(), Some("latest"));
    assert_eq!(first.effort.as_deref(), Some("high"));
    let second = data
        .threads
        .iter()
        .find(|t| t.provider == "Claude")
        .context("Claude thread")?;
    assert_eq!(second.model.as_deref(), Some("claude-sonnet-4-6"));
    store.set_model(first.id, Some("my-local-edit"))?;
    store.import_local(root, Source::Codex)?;
    assert_eq!(
        store.thread_by_id(first.id)?.model.as_deref(),
        Some("my-local-edit")
    );
    Ok(())
}

#[test]
fn cancellation_and_bad_final_batch_leave_no_plan_or_partial_changes() -> Result<()> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let dir = tempfile::tempdir()?;
    let store = Store::at(dir.path())?;
    let log = dir.path().join("requests");
    let script = r"import sys, json
payload=json.loads(sys.stdin.read().splitlines()[-1])
items=payload['threads']
with open(sys.argv[1],'a') as f:
    print(len(items),file=f)
print(json.dumps({'items':[{'id': row['id'] if len(items)>1 else -1, 'group':'Done', 'title':'Label'} for row in items]}))";
    store.add_profile(crate::Profile {
        name: "Test".into(),
        command: "python3".into(),
        args: vec!["-c".into(), script.into(), log.display().to_string()],
        home: None,
        usage_account: None,
        usage_file: None,
    })?;
    let db = store.writer()?;
    for _ in 0..33 {
        let id = store.thread(1, "Codex", None)?;
        db.execute(
            "INSERT INTO messages(thread,role,body) VALUES(?,'user','One task')",
            [id],
        )?;
    }
    let thread = store.thread(1, "Test", None)?;
    let stop = AtomicBool::new(true);
    assert!(matches!(
        store.run_organizer(thread, super::DRAFT, &stop, |_| {}),
        Err(crate::Error::Stopped)
    ));
    assert!(!log.exists());
    assert_eq!(store.thread_by_id(thread)?.status, "stopped");
    stop.store(false, Ordering::Release);
    assert!(
        store
            .run_organizer(thread, super::DRAFT, &stop, |_| {})
            .is_err()
    );
    assert_eq!(fs::read_to_string(log)?, "32\n1\n");
    assert_eq!(store.thread_by_id(thread)?.status, "failed");
    assert_eq!(
        db.query_row("SELECT count(*) FROM organization_plans", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    assert_eq!(store.thread_by_id(1)?.title, "New thread");
    assert!(store.groups()?.is_empty());
    Ok(())
}

#[test]
fn legacy_plan_recovers_its_project_and_rejects_moves_before_apply() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::at(dir.path())?;
    let other = store.project("Other", &[dir.path().to_string_lossy().into_owned()])?;
    let thread = store.thread(1, "Codex", None)?;
    let organizer = store.thread(1, "Claude", None)?;
    let db = store.writer()?;
    db.execute(
        "INSERT INTO messages(thread,role,body) VALUES(?,'assistant','Review')",
        [organizer],
    )?;
    let message = db.last_insert_rowid();
    let prior =
        json!([{"id":thread,"before":"New thread","previous":"","title":"Links","group":"Review"}]);
    db.execute(
        "INSERT INTO organization_plans VALUES(?,?)",
        rusqlite::params![message, prior.to_string()],
    )?;
    let plan = store.organization_plan(organizer, message)?;
    assert_eq!(plan.first().context("missing suggestion")?.project, 1);
    store.organize_apply(&plan)?;
    assert_eq!(
        store.organization_review(organizer, message)?,
        Vec::<super::Proposal>::new()
    );
    store.organize_undo()?;
    assert_eq!(store.organization_review(organizer, message)?, plan);
    db.execute("UPDATE threads SET project=? WHERE id=?", [other, thread])?;
    assert!(store.organize_apply(&plan).is_err());
    assert_eq!(store.thread_by_id(thread)?.title, "New thread");
    assert!(store.groups()?.is_empty());
    Ok(())
}

#[test]
fn accept_one_organization_proposal_with_a_separate_explanation() {
    let value = json!({"items":[{"id":7,"title":"Fix unexpected } in JSON","group":"Parsing"}]});
    let summary = "Both threads stay in one folder called `Parsing`. No files changed.";
    for text in [
        format!("{value}\n\n{summary}"),
        format!("```json\n{value}\n```\r\n\r\n{summary}"),
    ] {
        let result = super::proposal(&text);
        assert!(result.is_ok_and(|a| {
            a.items
                .first()
                .is_some_and(|p| p.id == 7 && p.title == "Fix unexpected } in JSON")
        }));
    }
    for text in [
        format!("The proposal follows.\n{value}"),
        format!("{value} ignored"),
        format!("```json\n{value}"),
        format!("{value}\n\n{value}"),
        format!("{value}\n\nCorrection follows\n{value}"),
        format!("{value}\n\nAlternative\n```\n[]\n```"),
        format!("{value}\n\n{}", "z".repeat(2048)),
    ] {
        assert!(super::proposal(&text).is_err());
    }
}

#[test]
fn unassigned_chats_move_only_on_a_unique_match_and_undo_with_the_project() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::at(dir.path())?;
    let loose = store.scratch()?;
    let project = renamed_project(&store, &dir)?;
    let add = |prompt: &str| -> Result<i64> {
        let thread = store.thread(loose, "Codex", None)?;
        store.writer()?.execute(
            "INSERT INTO messages(thread,role,body) VALUES(?,'user',?)",
            rusqlite::params![thread, prompt],
        )?;
        Ok(thread)
    };
    let one = add("Fix CurrentName")?;
    let two = add("Fix CurrentName")?;
    let ambiguous = add("Compare CurrentName and OtherTool")?;
    let imported = add("Restore CurrentName")?;
    let path = dir.path().join(".t3/scratch/old");
    fs::create_dir_all(&path)?;
    let folder = path.to_string_lossy();
    crate::scratch::bring(&store.writer()?, (imported, loose), &folder)?;
    let plan = store.organize_preview(false)?;
    store.organize_apply(&plan)?;
    assert_eq!(store.thread_by_id(one)?.project, project);
    assert_eq!(store.thread_by_id(ambiguous)?.project, loose);
    assert_eq!(store.thread_by_id(imported)?.project, project);
    assert!(store.thread_by_id(imported)?.folder.is_none());
    assert_ne!(
        store.thread_by_id(one)?.title,
        store.thread_by_id(two)?.title
    );
    let named = |name: &str| -> Result<bool> {
        Ok(store
            .snapshot()?
            .projects
            .iter()
            .any(|p| p.id == project && p.name == name))
    };
    assert!(named("CurrentName")?);
    store.organize_undo()?;
    assert!(named("OldName")?);
    assert_eq!(store.thread_by_id(one)?.project, loose);
    assert_eq!(
        store.thread_by_id(imported)?.folder.as_deref(),
        Some(folder.as_ref())
    );
    Ok(())
}

fn renamed_project(store: &Store, dir: &tempfile::TempDir) -> Result<i64> {
    let root = dir.path().join("OldName");
    fs::create_dir(&root)?;
    let git = std::process::Command::new("git")
        .current_dir(&root)
        .args(["init", "-q"])
        .status()?;
    assert!(git.success());
    assert!(
        std::process::Command::new("git")
            .current_dir(&root)
            .args([
                "remote",
                "add",
                "origin",
                "https://github.com/example/CurrentName.git"
            ])
            .status()?
            .success()
    );
    let project = store.project("OldName", &[root.to_string_lossy().into_owned()])?;
    let second = dir.path().join("OtherTool");
    fs::create_dir(&second)?;
    store.project("OtherTool", &[second.to_string_lossy().into_owned()])?;
    Ok(project)
}

fn example_checkout(root: &std::path::Path, repo: &str) -> Result<()> {
    fs::create_dir_all(root)?;
    crate::git::git(root, &["init", "-q", "-b", "master"])?;
    crate::git::git(
        root,
        &[
            "remote",
            "add",
            "origin",
            &format!("https://github.com/{repo}.git"),
        ],
    )?;
    Ok(())
}

fn loose_thread(store: &Store, prompt: &str, reply: &str) -> Result<i64> {
    let thread = store.thread(store.scratch()?, "Codex", None)?;
    store.writer()?.execute(
        "INSERT INTO messages(thread,role,body) VALUES(?1,'user',?2),(?1,'assistant',?3)",
        rusqlite::params![thread, prompt, reply],
    )?;
    Ok(thread)
}

#[test]
fn new_local_project_is_only_added_once_on_apply_and_undo_keeps_files() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::at(dir.path().join("state"))?;
    let root = dir.path().join("legacy-name");
    example_checkout(&root, "owner/RedBird")?;
    store.project(
        "Work",
        &[dir.path().canonicalize()?.to_string_lossy().into_owned()],
    )?;
    let t = loose_thread(
        &store,
        "Build a bird viewer",
        "Published https://github.com/owner/RedBird",
    )?;
    let other = loose_thread(&store, "Fix Red Bird", "Changed the rendering")?;
    let count = store.snapshot()?.projects.len();
    let preview = store.organize_preview(false)?;
    assert_eq!(preview.len(), 2);
    let plan: Vec<super::Proposal> = serde_json::from_str(&serde_json::to_string(&preview)?)?;
    assert!(plan.iter().all(|p| {
        p.placement
            .as_ref()
            .is_some_and(|v| v.id == 0 && !v.needs_clone() && v.name == "RedBird")
    }));
    assert_eq!(store.snapshot()?.projects.len(), count);
    store.organize_apply(&plan)?;
    let project = store.thread_by_id(t)?.project;
    assert_eq!(store.github_repo(project, None)?, "owner/redbird");
    assert_eq!(store.thread_by_id(other)?.project, project);
    assert_eq!(store.snapshot()?.projects.len(), count.saturating_add(1));
    store.organize_undo()?;
    assert_eq!(store.thread_by_id(t)?.project, store.scratch()?);
    assert_eq!(store.snapshot()?.projects.len(), count);
    assert!(root.join(".git").is_dir());
    store.organize_apply(&plan)?;
    let id = store.thread_by_id(t)?.project;
    let added = store.thread(id, "Codex", None)?;
    store.organize_undo()?;
    assert_eq!(store.thread_by_id(added)?.project, id);
    Ok(())
}

#[test]
fn only_thread_specific_choices_can_be_selected_and_no_paths_go_to_the_model() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::at(dir.path())?;
    let t = loose_thread(
        &store,
        "Compare Red Bird and BlueBird",
        "See https://github.com/team/Red-Bird",
    )?;
    let mut plan = store.organize_preview(false)?;
    let options = super::discovery::discover(
        &store,
        &[],
        std::iter::empty(),
        &[
            "team/Red-Bird".into(),
            "team/BlueBird".into(),
            "team/UnrelatedPrivate".into(),
        ],
    );
    let p = plan.first_mut().context("proposal")?;
    p.context.choices = super::discovery::choices(
        &store.db()?,
        p,
        options.iter(),
        None,
        &std::collections::BTreeMap::new(),
    )?;
    let input = super::organizer_input(&plan, super::DRAFT, "");
    assert!(input.contains("team/Red-Bird") && input.contains("team/BlueBird"));
    assert!(!input.contains("UnrelatedPrivate") && !input.contains(&*dir.path().to_string_lossy()));
    let answer = |n| {
        json!({"items":[{"id":t,"title":"Compare birds","group":"Research","destination":n}]})
            .to_string()
    };
    let original = plan.clone();
    assert!(super::decode(&mut plan, &answer(3)).is_err());
    assert_eq!(plan, original);
    super::decode(&mut plan, &answer(1))?;
    let place = plan
        .first()
        .and_then(|p| p.placement.as_ref())
        .context("destination")?;
    assert!(place.needs_clone());
    assert_eq!(place.repo.as_deref(), Some("team/Red-Bird"));
    assert!(!dir.path().join("repositories").exists());
    super::decode(&mut plan, &answer(0))?;
    assert!(plan.iter().all(|p| p.placement.is_none()));
    Ok(())
}

#[test]
fn a_checkout_that_appeared_after_review_is_verified_then_reused() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::at(dir.path())?;
    let t = loose_thread(&store, "Update YellowFin", "Done")?;
    let mut plan = store.organize_preview(false)?;
    let options =
        super::discovery::discover(&store, &[], std::iter::empty(), &["team/YellowFin".into()]);
    let p = plan.first_mut().context("proposal")?;
    p.placement = options.into_iter().find(|v| v.name == "YellowFin");
    let root = dir.path().join("repositories/team/YellowFin");
    example_checkout(&root, "other/YellowFin")?;
    assert!(store.organize_apply(&plan).is_err());
    assert_eq!(store.thread_by_id(t)?.project, store.scratch()?);
    crate::git::git(
        &root,
        &[
            "remote",
            "set-url",
            "origin",
            "git@github.com:team/YellowFin.git",
        ],
    )?;
    let project = store.project("YellowFin", &[root.to_string_lossy().into_owned()])?;
    store.organize_apply(&plan)?;
    assert_eq!(store.thread_by_id(t)?.project, project);
    store.organize_undo()?;
    assert_eq!(store.github_repo(project, None)?, "team/yellowfin");
    Ok(())
}

#[test]
fn links_beat_common_words_and_ambiguous_names_are_left_for_review() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::at(dir.path())?;
    let t = loose_thread(&store, "Resume failed threads", "Keep the notes")?;
    let plan = store.organize_preview(false)?;
    let p = plan.first().context("suggestion")?;
    let repos = [
        "owner/resume",
        "owner/notes",
        "owner/keep",
        "owner/owner",
        "a/OneTool",
        "b/OneTool",
    ]
    .map(str::to_owned);
    let options = super::discovery::discover(&store, &[], std::iter::empty(), &repos);
    let choices = || {
        super::discovery::choices(
            &store.db()?,
            p,
            options.iter(),
            None,
            &std::collections::BTreeMap::new(),
        )
    };
    assert_eq!(choices()?, Vec::<super::discovery::Choice>::new());
    store.writer()?.execute(
        "INSERT INTO messages(thread,role,body) VALUES(?,'user','One Tool')",
        [t],
    )?;
    assert!(super::discovery::automatic(&choices()?).is_none());
    store.writer()?.execute(
        "INSERT INTO github_links VALUES(?,'https://github.com/b/OneTool/pull/4','Patch')",
        [t],
    )?;
    let place = super::discovery::automatic(&choices()?).context("linked repository")?;
    assert_eq!(place.repo.as_deref(), Some("b/OneTool"));
    Ok(())
}

#[test]
fn active_move_can_be_undone_before_or_after_the_turn_finishes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::at(dir.path().join("state"))?;
    let home = store.scratch()?;
    let t = loose_thread(
        &store,
        "Build an app",
        "Published https://github.com/team/BlueFin",
    )?;
    let folder = dir.path().canonicalize()?.join(".t3/scratch/import");
    example_checkout(&folder.join("BlueFin"), "team/BlueFin")?;
    let path = folder.to_string_lossy();
    crate::scratch::bring(&store.writer()?, (t, home), &path)?;
    store.project(
        "Work",
        &[dir
            .path()
            .canonicalize()?
            .join(".t3/scratch")
            .to_string_lossy()
            .into_owned()],
    )?;
    let db = store.writer()?;
    db.execute("UPDATE threads SET status='running' WHERE id=?", [t])?;
    let preview = store.organize_preview(false)?;
    assert_eq!(preview.len(), 1);
    let plan: Vec<super::Proposal> = serde_json::from_str(&serde_json::to_string(&preview)?)?;
    assert!(plan.iter().all(super::Proposal::after_turn));
    for cancel in [true, false] {
        store.organize_apply(&plan)?;
        assert_eq!(store.thread_by_id(t)?.project, home);
        assert_eq!(
            store.thread_by_id(t)?.folder.as_deref(),
            Some(path.as_ref())
        );
        assert_eq!(store.organize_preview(false)?, []);
        if !cancel {
            db.execute("UPDATE threads SET status='idle' WHERE id=?", [t])?;
            let project = store.thread_by_id(t)?.project;
            assert_ne!(project, home);
            store.gather_loose()?;
            assert_eq!(store.thread_by_id(t)?.project, project);
            assert!(store.thread_by_id(t)?.folder.is_none());
        }
        store.organize_undo()?;
        assert_eq!(store.thread_by_id(t)?.project, home);
        assert_eq!(
            store.thread_by_id(t)?.folder.as_deref(),
            Some(path.as_ref())
        );
        assert!(!db.prepare("SELECT 1 FROM thread_moves")?.exists([])?);
    }
    Ok(())
}

#[test]
fn middle_of_long_chat_picks_the_actual_nested_checkout() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::at(dir.path().join("state"))?;
    let parent = dir.path().canonicalize()?;
    let actual = parent.join("tools/latest");
    example_checkout(&parent.join("archive"), "team/BlueFin")?;
    example_checkout(&actual, "team/BlueFin")?;
    store.project("Work", &[parent.to_string_lossy().into_owned()])?;
    let t = loose_thread(&store, "Build a viewer", "Starting")?;
    let db = store.writer()?;
    for i in 0..60 {
        let body = if i == 15 {
            format!("{} See {}/README.md", "x".repeat(4096), actual.display())
        } else {
            "Continue".into()
        };
        db.execute(
            "INSERT INTO messages(thread,role,body) VALUES(?,'assistant',?)",
            rusqlite::params![t, body],
        )?;
    }
    let plan = store.organize_preview(false)?;
    let place = plan
        .first()
        .and_then(|p| p.placement.as_ref())
        .context("checkout")?;
    assert_eq!(place.new_folder(), actual.to_str());
    Ok(())
}

#[test]
fn an_unnamed_project_can_match_a_private_description_without_sending_it() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::at(dir.path())?;
    loose_thread(&store, "Make a Bluetooth ring for iPhone", "Done")?;
    let mut plan = store.organize_preview(false)?;
    let p = plan.first_mut().context("thread")?;
    let options =
        super::discovery::discover(&store, &[], std::iter::empty(), &["a/BlueFin".into()]);
    let about = [(
        "a/bluefin".into(),
        "Bluetooth tracker for iPhone. Private details".into(),
    )]
    .into();
    p.context.choices = super::discovery::choices(&store.db()?, p, options.iter(), None, &about)?;
    assert!(super::discovery::automatic(&p.context.choices).is_none());
    let prompt = super::organizer_input(&plan, super::DRAFT, "");
    assert!(prompt.contains("a/BlueFin"));
    assert!(!prompt.contains("Private details"));
    Ok(())
}

#[test]
fn local_project_without_git_needs_its_manifest_at_apply() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let parent = dir.path().canonicalize()?;
    let root = parent.join("RadioDesk");
    let store = Store::at(parent.join("state"))?;
    fs::create_dir_all(&root)?;
    let manifest = root.join("pyproject.toml");
    fs::write(&manifest, "[project]\nname = 'radio'\n")?;
    store.project("Work", &[parent.to_string_lossy().into_owned()])?;
    let t = loose_thread(&store, "Fix RadioDesk", "Done")?;
    let plan = store.organize_preview(false)?;
    let place = plan
        .first()
        .and_then(|p| p.placement.as_ref())
        .context("local project")?;
    assert!(!place.needs_clone());
    assert_eq!(place.new_folder(), root.to_str());
    fs::remove_file(&manifest)?;
    assert!(store.organize_apply(&plan).is_err());
    fs::write(&manifest, "[project]\nname = 'radio'\n")?;
    store.organize_apply(&plan)?;
    assert_ne!(store.thread_by_id(t)?.project, store.scratch()?);
    store.organize_undo()?;
    assert!(manifest.is_file());
    Ok(())
}

#[test]
fn explicit_skill_and_slash_invocations_only() {
    for name in ["$organize-threads", "/organize-threads"] {
        assert!(super::triggered(&format!("  {name}\nBy topic")));
        assert!(!super::triggered(&format!("Discuss {name}")));
        assert!(!super::triggered(&format!("{name}-other")));
    }
}
