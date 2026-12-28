use super::*;

fn working(store: &Store, id: i64, asked: &str) -> crate::Result<()> {
    store.write(|db| {
        db.execute("UPDATE threads SET status='running' WHERE id=?", [id])?;
        db.execute(
            "INSERT INTO messages(thread,role,body) VALUES(?,'user',?)",
            params![id, asked],
        )?;
        db.execute("INSERT INTO live_turns(thread) VALUES(?)", [id])?;
        Ok(())
    })
}

#[test]
fn agents_see_each_other_and_hear_every_message_once() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::at(dir.path())?;
    let (one, two) = (
        store.thread(1, "Codex", None)?,
        store.thread(1, "Codex", None)?,
    );
    working(&store, one, "Measure the parser")?;
    working(&store, two, "Fix the lexer")?;
    let told = store.write(|db| brief(db, two, &[], true))?;
    assert!(told.contains("1 of them in this project") && told.contains("Measure the parser"));
    assert!(told.contains("$COZYCODE_SCRATCH") && !told.contains("Fix the lexer"));
    assert_eq!(store.hear(two)?, None);

    store.quiet(one, 500, "bench")?;
    let heard = store.hear(two)?.unwrap_or_default();
    assert!(heard.contains("up to 120 min (bench)"));
    assert_eq!(store.hear(two)?, None);
    assert_eq!(store.hear(one)?, None);
    assert!(store.around(Some(two))?.contains("MEASURES"));
    store.say(Room::Project(1), Some(two), "Holding my build")?;
    store.say(Room::Project(1), None, "Good")?;
    assert_eq!(store.hear(one)?.map(|h| h.lines().count()), Some(4));
    assert_eq!(store.chat(Room::Project(1), None, 50)?.len(), 2);
    assert_eq!(store.chat(Room::Everyone, None, 50)?.len(), 1);
    assert_eq!(store.rooms()?.len(), 2);
    assert!(store.say(Room::Everyone, None, " ").is_err());

    store.write(|db| settle(db, one))?;
    assert!(!store.around(Some(two))?.contains("MEASURES"));
    store.set_switch(Switch::Aware, 0)?;
    let told = store.write(|db| brief(db, two, &[], true))?;
    assert!(!told.contains("Other agents"));
    Ok(())
}

#[test]
fn no_echoes_or_expired_interruptions_but_people_can_repeat_themselves() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::at(dir.path())?;
    let one = store.thread(1, "Codex", None)?;
    let two = store.thread(1, "Codex", None)?;
    let room = Room::Project(1);
    let first = store.say(room, Some(one), "Please wait")?;
    assert_eq!(store.say(room, Some(one), "Please  wait")?, first);
    assert!(store.hear(two)?.is_some());
    assert!(store.hear(two)?.is_none());
    store.quiet(one, 2, "build")?;
    store.quiet(one, 0, "")?;
    assert!(store.hear(two)?.is_none());
    store.say(room, None, "Ready")?;
    store.say(room, None, "Ready")?;
    assert_eq!(store.chat(room, None, 10)?.len(), 3);
    Ok(())
}

#[test]
fn reports_active_builds_and_crashes_without_command_arguments() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::at(dir.path())?;
    let one = store.thread(1, "Codex", None)?;
    let two = store.thread(1, "Codex", None)?;
    working(&store, one, "Build the project")?;
    store.capture_crash(1888, "/private/bin/editor", "SIGBUS")?;
    store.write(|db|{
        db.execute("INSERT INTO activity(thread,source,kind,status,title,updated)
        SELECT thread,'local:'||turn||':1','tool_call','interrupted','Shell','' FROM live_turns WHERE thread=?",[one])?;
        db.execute("INSERT INTO tool_details(activity,detail,elapsed_ms,number) VALUES(?,?,1,1)",params![db.last_insert_rowid(),"cargo build --release --token private"])?;
        Ok(())
    })?;
    let text = store.around(Some(two))?;
    assert!(
        text.contains("active tools cargo build (release)"),
        "{text}"
    );
    assert!(text.contains("editor (pid 1888, SIGBUS") && text.contains("Working disk"));
    assert!(!text.contains("private"));
    store.set_thread_reach(two, Some(crate::Reach::Project))?;
    assert!(!store.around(Some(two))?.contains("SIGBUS"));
    Ok(())
}

#[test]
fn provider_inventory_respects_disabled_skills_servers_and_lean_mode() -> anyhow::Result<()> {
    use crate::tools::{Kind, Tool};
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("app");
    let skill = folder.join(".claude/skills/visible");
    std::fs::create_dir_all(&skill)?;
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: visible\ndescription: Private body\n---\n",
    )?;
    std::fs::write(
        folder.join(".mcp.json"),
        r#"{"mcpServers":{"active":{"command":"secret"},"disabled":{"command":"secret","enabled":false}}}"#,
    )?;
    let store = Store::at(dir.path())?;
    let project = store.project("Sample", &[folder.to_string_lossy().into_owned()])?;
    let id = store.thread(project, "Claude", None)?;
    let read = || store.capabilities(id);
    let full = read()?;
    let has = |info: &serde_json::Value, key: &str, name: &str| {
        info.get(key)
            .and_then(serde_json::Value::as_array)
            .is_some_and(|items| items.iter().any(|v| v == name))
    };
    assert!(has(&full, "local_skills", "visible") && has(&full, "configured_mcp", "active"));
    assert!(!has(&full, "configured_mcp", "disabled") && has(&full, "cozycode_tools", "around"));
    let off = |kind, name: &str| {
        (
            Tool {
                agent: "claude".into(),
                kind,
                name: name.into(),
            },
            false,
        )
    };
    store.set_tools(&[off(Kind::Server, "active"), off(Kind::Skill, "visible")])?;
    let filtered = read()?;
    assert!(
        !has(&filtered, "local_skills", "visible") && !has(&filtered, "configured_mcp", "active")
    );
    store.set_harness_lean("claude", true)?;
    let lean = read()?;
    assert_eq!(lean.get("local_skills"), Some(&serde_json::json!([])));
    Ok(())
}
