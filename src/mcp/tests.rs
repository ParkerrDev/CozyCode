use super::{Server, attach::Attachment, catalog, projects::Show};
use crate::{Reach, Result, Store};
use serde_json::{Value, json};
use tokio::process::Command;

/// Two projects, two threads in the first and an echo for a provider.
fn store(dir: &tempfile::TempDir) -> Result<Store> {
    let profiles = r#"[{"name":"Echo","command":"/bin/cat","args":[]},
        {"name":"Claude","command":"claude","args":["-p"]}]"#;
    std::fs::write(dir.path().join("providers.json"), profiles)?;
    let store = Store::at(dir.path())?;
    let root = tempfile::tempdir_in(dir.path())?.keep();
    store.project("Other", &[root.to_string_lossy().into_owned()])?;
    for title in ["first", "second"] {
        let id = store.thread(1, "Echo", None)?;
        store.rename_thread(id, title)?;
    }
    Ok(store)
}

fn ask(server: &Server, name: &str, args: &Value) -> Result<Value> {
    server.call(name, args.clone())
}

fn refused(server: &Server, name: &str, args: &Value) -> String {
    server
        .call(name, args.clone())
        .map_or_else(|e| e.to_string(), |v| format!("allowed: {v}"))
}

#[test]
fn it_speaks_the_protocol_and_reports_mistakes_in_words() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = store(&dir)?;
    let server = Server::new(&store, Some(1));
    let lines = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":"a","method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"server/discover"}"#,
        "nonsense",
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"read_thread","arguments":{"thred":2}}}"#,
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"status"}}"#,
    ];
    let mut out = Vec::new();
    server.serve(format!("{}\n", lines.join("\n")).as_bytes(), &mut out)?;
    let answers = String::from_utf8_lossy(&out)
        .lines()
        .map(serde_json::from_str::<Value>)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let at = |n: usize, path: &str| {
        let found = answers.get(n).and_then(|a| a.pointer(path));
        found.cloned().unwrap_or_default()
    };
    assert_eq!(answers.len(), 6);
    assert_eq!(at(0, "/result/protocolVersion"), "2025-11-25");
    assert_eq!(at(1, "/id"), "a");
    assert_eq!(at(2, "/error/code"), -32601);
    assert_eq!(at(3, "/error/code"), -32700);
    assert_eq!(at(4, "/result/isError"), true);
    assert!(
        at(4, "/result/content/0/text")
            .to_string()
            .contains("thred")
    );
    assert!(
        at(5, "/result/content/0/text")
            .to_string()
            .contains("first")
    );
    Ok(())
}

#[test]
fn every_tool_in_the_list_can_be_called() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = store(&dir)?;
    let server = Server::new(&store, Some(1));
    let tools = catalog::tools()?;
    for tool in &tools {
        let name = tool.get("name").and_then(Value::as_str).unwrap_or_default();
        // A field nobody takes stops each call before it does anything.
        let said = refused(&server, name, &json!({"nobody takes this": 1}));
        assert!(said.starts_with("Check the arguments"), "{name}: {said}");
    }
    // The whole list is read into an agent's context by those that do not
    // put it off, so it has to stay small.
    let pages = tools
        .iter()
        .find_map(|t| t.pointer("/inputSchema/properties/page/enum"));
    assert_eq!(pages, Some(&json!(super::projects::PAGES)));
    // A client keeps the annotations to itself.
    let mut told = tools.clone();
    for tool in told.iter_mut().filter_map(Value::as_object_mut) {
        tool.remove("annotations");
    }
    let size = serde_json::to_string(&told)?.len();
    assert!(size < 17_000, "{size} bytes of tools");
    Ok(())
}

#[test]
fn threads_are_named_grouped_moved_and_put_back() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = store(&dir)?;
    let server = Server::new(&store, Some(1));
    ask(
        &server,
        "update_threads",
        &json!({"changes": [
            {"title": "Fix login", "group": "Fixes"},
            {"thread": 2, "title": "Ship it", "group": "Releases"},
        ]}),
    )?;
    assert_eq!(store.thread_by_id(1)?.title, "Fix login");
    assert_eq!(
        store.groups()?.get(&2).map(String::as_str),
        Some("Releases")
    );
    ask(&server, "undo_organizing", &json!({}))?;
    assert_eq!(store.thread_by_id(2)?.title, "second");
    assert!(store.groups()?.is_empty());

    // The agent moves and renames its own thread while it works in it.
    store.change("UPDATE threads SET status='running' WHERE id=1", [])?;
    let change = json!({"changes": [{"title": "Mine", "project": 2, "group": "New"}]});
    let said = ask(&server, "update_threads", &change)?.to_string();
    assert!(said.contains("when its agent finishes"), "{said}");
    let now = store.thread_by_id(1)?;
    assert_eq!((&*now.title, now.project), ("Mine", 1));
    store.change("UPDATE threads SET status='idle' WHERE id=1", [])?;
    assert_eq!(store.thread_by_id(1)?.project, 2);
    assert_eq!(store.groups()?.get(&1).map(String::as_str), Some("New"));

    let list = ask(&server, "list_threads", &json!({"project": 2}))?;
    assert_eq!(list.pointer("/threads/0/title"), Some(&json!("Mine")));
    assert_eq!(list.pointer("/threads/1"), None);
    let wrong = json!({"thread": 2, "title": "first"});
    assert!(refused(&server, "delete_thread", &wrong).contains("does not match"));
    let right = json!({"thread": 2, "title": "second"});
    ask(&server, "delete_thread", &right)?;
    assert!(store.thread_by_id(2).is_err());
    Ok(())
}

#[test]
fn settings_are_found_checked_and_changed_wherever_they_are_kept() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = store(&dir)?;
    let server = Server::new(&store, None);
    let set = |name: &str, value: Value| json!({"name": name, "value": value});
    let found = ask(&server, "get_settings", &json!({"query": "zoom"}))?;
    assert_eq!(found.pointer("/0/value"), Some(&json!(95)));
    let done = ask(&server, "change_setting", &set("zoom", json!(110)))?;
    assert_eq!(
        (done.get("before"), done.get("now")),
        (Some(&json!(95)), Some(&json!(110)))
    );
    let file = std::fs::read_to_string(dir.path().join("preferences.json"))?;
    assert_eq!(serde_json::from_str::<Value>(&file)?, json!({"zoom": 110}));
    ask(&server, "change_setting", &set("zoom", Value::Null))?;
    ask(&server, "change_setting", &set("theme", json!("vetro")))?;
    ask(&server, "change_setting", &set("compact", json!(true)))?;
    assert_eq!(store.settings()?.theme, "vetro");
    assert!(store.interface()?.value.compact);
    for (name, value) in [
        ("zoom", json!(97)),
        ("zoom", json!("big")),
        ("theme", json!("pink")),
        ("compact", json!(1)),
        ("code_font", json!("a, b")),
        ("password_check", json!(false)),
        ("nothing", json!(1)),
    ] {
        let said = refused(&server, "change_setting", &set(name, value));
        assert!(!said.starts_with("allowed"), "{name}: {said}");
    }
    Ok(())
}

#[test]
fn an_agent_kept_to_its_project_cannot_widen_its_reach() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = store(&dir)?;
    store.set_reach(Reach::Project)?;
    let server = Server::new(&store, Some(1));
    for (tool, args) in [
        (
            "change_setting",
            json!({"name": "agent_access", "value": "full"}),
        ),
        (
            "update_provider",
            json!({"change": "add_command", "account": "x", "command": ["sh"]}),
        ),
        ("actions", json!({"do": "run", "say": "anything"})),
    ] {
        let said = refused(&server, tool, &args);
        assert!(!said.starts_with("allowed"), "{tool}: {said}");
    }
    assert!(!store.reach()?.free());
    assert_eq!(store.configured()?.len(), 2);
    ask(
        &server,
        "update_threads",
        &json!({"changes": [{"title": "Fine"}]}),
    )?;
    store.set_agent_control(false)?;
    assert!(refused(&server, "status", &json!({})).contains("turned this off"));
    assert!(store.attachment(&store.db()?, 1)?.is_none());
    Ok(())
}

#[test]
fn presets_accounts_and_fallback_follow_what_was_asked() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = store(&dir)?;
    let server = Server::new(&store, None);
    let stop = |level| json!({"provider": "Claude", "model": "claude-opus-5-6", "effort": level});
    let alone = json!({"presets": [stop("high")]});
    assert!(refused(&server, "set_presets", &alone).contains("two presets"));
    let presets = json!({"presets": [stop("low"), stop("high")]});
    ask(&server, "set_presets", &presets)?;
    assert_eq!(store.interface()?.value.models.presets.len(), 2);
    let unknown = json!({"presets": [{"provider": "Nobody", "model": "x"}, stop("low")]});
    assert!(refused(&server, "set_presets", &unknown).contains("Nobody"));
    ask(&server, "set_presets", &json!({"presets": []}))?;
    assert_eq!(store.interface()?.value.models.presets, []);
    let order = json!({"mode": "manual", "accounts": ["Claude", "Echo"]});
    ask(&server, "set_fallback", &order)?;
    let kept = store.fallback_state()?.settings;
    assert_eq!(
        kept.manual(),
        Some(&["Claude".to_owned(), "Echo".to_owned()][..])
    );
    let default = json!({"change": "make_default", "account": "Echo"});
    ask(&server, "update_provider", &default)?;
    assert_eq!(store.settings()?.provider.as_deref(), Some("Echo"));
    let list = ask(&server, "list_providers", &json!({}))?.to_string();
    assert!(list.contains("\"default\":true") && !list.contains("/bin/cat"));
    Ok(())
}

#[test]
fn a_window_follows_a_request_once() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = store(&dir)?;
    let server = Server::new(&store, None);
    ask(&server, "show_in_window", &json!({"threads": [2, 1]}))?;
    let show = store.asked_to_show().unwrap_or_default();
    assert_eq!(show.threads, [2, 1]);
    assert_eq!(store.asked_to_show(), None);
    store.ask_window(&Show::default())?;
    assert_eq!(store.asked_to_show(), None, "an old request is dropped");
    let request = json!({"page": "organize_threads", "organizer_request": "Group by project"});
    ask(&server, "show_in_window", &request)?;
    let draft = store.asked_to_show().unwrap_or_default();
    assert_eq!(draft.page.as_deref(), Some("organize_threads"));
    assert_eq!(draft.organizer_request.as_deref(), Some("Group by project"));
    for bad in [
        json!({"page":"settings", "organizer_request":"ignored"}),
        json!({"page":"organize_threads", "organizer_request":"a".repeat(4097)}),
    ] {
        assert!(ask(&server, "show_in_window", &bad).is_err());
        assert!(store.asked_to_show().is_none());
    }
    let page = json!({"page": "attic"});
    assert!(refused(&server, "show_in_window", &page).contains("scores"));
    Ok(())
}

#[test]
fn every_agent_gets_the_server_in_its_own_way() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = store(&dir)?;
    let extra = store.extension_home().join("more");
    std::fs::create_dir_all(&extra)?;
    let more =
        r#"{"name":"More","servers":{"here":{"command":"x"},"far":{"url":"https://a.b/mcp"}}}"#;
    std::fs::write(extra.join("extension.json"), more)?;
    store.set_extension("more", true)?;
    let given = Attachment::new(&store, &store.db()?, 7)?;
    let words = |cmd: &Command| {
        let all = cmd.as_std().get_args();
        all.map(|a| a.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    };
    let mut claude = Command::new("claude");
    given.claude(&mut claude, false);
    let args = words(&claude);
    let config: Value = serde_json::from_str(args.get(1).map_or("", String::as_str))?;
    let thread = config.pointer("/mcpServers/cozycode/env/OMARCHYCODE_THREAD");
    assert_eq!(thread, Some(&json!("7")));
    assert_eq!(
        args.last().map(String::as_str),
        Some("mcp__cozycode,mcp__far,mcp__here")
    );
    let far = config.pointer("/mcpServers/far/url");
    assert_eq!(far, Some(&json!("https://a.b/mcp")));
    let here = config.pointer("/mcpServers/here/args/1");
    assert_eq!(here, Some(&json!("more")));

    let codex = given.codex().join(" ");
    assert!(
        codex.contains("mcp_servers.cozycode.args=[\"mcp\"]"),
        "{codex}"
    );
    assert!(codex.contains("env={OMARCHYCODE_THREAD=\"7\","), "{codex}");
    assert!(
        codex.contains("mcp_servers.far.url=\"https://a.b/mcp\""),
        "{codex}"
    );
    assert!(
        codex.contains("[\"extension-server\",\"more\",\"here\"]"),
        "{codex}"
    );

    let mut agy = Command::new("agy");
    given.antigravity(&mut agy)?;
    let args = words(&agy);
    assert_eq!(args.last().map(String::as_str), Some("--no-server"));
    let folder = args.get(1).cloned().unwrap_or_default();
    let file = std::path::Path::new(&folder).join(".agents/mcp_config.json");
    let file: Value = serde_json::from_slice(&std::fs::read(file)?)?;
    assert_eq!(
        file.pointer("/mcpServers/cozycode/args/0"),
        Some(&json!("mcp"))
    );

    let first = given.protocol();
    assert_eq!(first.pointer("/0/env/0/value"), Some(&json!("7")));
    Ok(())
}

#[test]
fn goal_edits_are_opt_in_and_cannot_change_the_rules() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = store(&dir)?;
    let server = Server::new(&store, Some(1));
    store.set_goal(1, "First")?;
    let edit = json!({"do":"set","goal":"First, clarified"});
    assert!(ask(&server, "goal", &edit).is_err());
    let Some(first) = store.goal(1)? else {
        return Err(crate::Error::Invalid("missing goal".into()));
    };
    store.allow_goal_edits(1, first.begun, true)?;
    assert!(ask(&server, "goal", &json!({"do":"end"})).is_err());
    assert!(
        ask(
            &server,
            "goal",
            &json!({"do":"set","goal":"new","can_pause":true})
        )
        .is_err()
    );
    let updated = ask(&server, "goal", &edit)?;
    assert_eq!(updated.get("wanted"), Some(&json!("First, clarified")));
    assert_eq!(updated.get("begun"), Some(&json!(first.begun)));
    store.allow_goal_edits(1, first.begun, false)?;
    assert!(ask(&server, "goal", &edit).is_err());
    store.allow_goal_edits(1, first.begun, true)?;
    store.set_goal(1, "Another goal")?;
    assert!(ask(&server, "goal", &edit).is_err());
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn password_tools_follow_the_thread_and_respect_an_existing_opt_out() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = store(&dir)?;
    let thread = store.thread(1, "Claude", None)?;
    let server = Server::new(&store, Some(thread));
    let names = |s: &Server<'_>| {
        s.tools()
            .into_iter()
            .filter_map(|tool| {
                let name = tool.get("name")?.as_str()?;
                name.starts_with("keep_").then(|| name.to_owned())
            })
            .collect::<std::collections::BTreeSet<_>>()
    };
    let denied = |s: &Server<'_>| {
        assert!(names(s).is_empty());
        let result = s.result("keep_run", json!({}));
        assert_eq!(result.get("isError"), Some(&json!(true)));
        assert!(result.to_string().contains("unavailable to this thread"));
    };
    denied(&Server::new(&store, None));
    store.set_thread_reach(thread, Some(Reach::Sudo))?;
    assert_eq!(names(&server).len(), 10);
    store.set_thread_reach(thread, Some(Reach::Project))?;
    denied(&server);
    store.set_thread_reach(thread, Some(Reach::Computer))?;
    assert!(names(&server).contains("keep_list"));
    store.set_agent_control(false)?;
    denied(&server);
    store.set_agent_control(true)?;
    store.set_tools(&[(
        crate::tools::Tool {
            agent: "claude".into(),
            kind: crate::tools::Kind::Server,
            name: "keep".into(),
        },
        false,
    )])?;
    denied(&server);
    Ok(())
}

#[test]
fn both_codex_modes_carry_the_login_session() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = store(&dir)?;
    let given = Attachment::new(&store, &store.db()?, 1)?;
    let codex = given.codex().join(" ");
    let lean = given.codex_thread();
    for key in ["DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR"] {
        if let Ok(value) = std::env::var(key) {
            assert!(codex.contains(&format!("{key}={}", json!(value))));
            assert_eq!(
                lean.pointer(&format!("/cozycode/env/{key}")),
                Some(&json!(value))
            );
        }
    }
    Ok(())
}

#[test]
fn live_ui_patches_are_checked_atomic_reversible_and_discoverable() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = store(&dir)?;
    let server = Server::new(&store, Some(1));
    let read = || ask(&server, "get_settings", &json!({"query":"live_ui"}));
    let write = |value: Value| {
        ask(
            &server,
            "change_setting",
            &json!({"name":"live_ui","value":value}),
        )
    };
    let first = read()?;
    assert!(first.pointer("/0/areas/toolbar/default").is_some());
    let patch = json!({"toolbar":["side","details"],"message_gap":8,"color.accent":"#224466"});
    let saved = write(patch.clone())?;
    assert_eq!(saved.get("now"), Some(&patch));
    assert_eq!(store.live_ui()?.order("toolbar"), ["side", "details"]);
    assert_eq!(read()?.pointer("/0/value"), Some(&patch));
    for bad in [
        json!({"toolbar":["side","side"]}),
        json!({"composer":["send"]}),
        json!({"toolbar":["fake"]}),
        json!({"tools":[]}),
        json!({"tasks":[]}),
        json!({"tabs":["tokens"]}),
        json!({"message_gap":49}),
        json!({"tool_gap":-1}),
        json!({"color.accent":"red"}),
        json!({"not_real":null}),
        json!({"if_revision":first.pointer("/0/revision"),"message_gap":2}),
    ] {
        assert!(write(bad).is_err());
        assert_eq!(read()?.pointer("/0/value"), Some(&patch));
    }
    write(json!({"toolbar":null,"placeholder":"Ready","if_revision":saved.get("revision")}))?;
    let next = store.live_ui()?;
    assert_eq!(next.size("message_gap"), 8.);
    assert_eq!(next.look.placeholder.as_deref(), Some("Ready"));
    assert!(next.order("toolbar").contains(&"split"));
    assert_eq!(write(json!("undo"))?.get("now"), Some(&patch));
    write(Value::Null)?;
    assert_eq!(store.live_ui()?, crate::live_ui::Layout::default());
    std::fs::write(dir.path().join(crate::live_ui::FILE), "{")?;
    assert!(read()?.pointer("/0/error").is_some());
    assert!(write(json!({"message_gap":2})).is_err());
    assert_eq!(write(json!("undo"))?.get("now"), Some(&patch));
    Ok(())
}

#[test]
fn agent_detaches_its_own_active_thread_once_and_can_cancel() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let store = store(&dir)?;
    let server = Server::new(&store, Some(1));
    let call = |change: Value| ask(&server, "update_threads", &json!({"changes":[change]}));
    assert!(call(json!({"project":2,"detach":true})).is_err());
    assert_eq!(store.snapshot()?.projects.len(), 2);
    let task = json!({"tasks":[{"title":"Keep this task"}]});
    ask(&server, "add_tasks", &task)?;
    let side = store.thread(1, "Echo", Some(1))?;
    assert!(call(json!({"thread":side,"detach":true})).is_err());
    store.change(
        "INSERT INTO messages(thread,role,body) VALUES(1,'user','Keep this')",
        [],
    )?;
    store.change(
        "UPDATE threads SET status='running' WHERE id IN (1,?1)",
        [side],
    )?;
    let result = call(json!({"detach":true}))?;
    assert!(result.to_string().contains("when its agent finishes"));
    let home = store.scratch()?;
    assert!(store.remove_project(home).is_err());
    assert!(call(json!({"project":2,"title":"Must not stick","icon":"missing.jpg"})).is_err());
    let status = || ask(&server, "status", &json!({}));
    assert_eq!(
        status()?.pointer("/this_thread/pending_project"),
        Some(&json!(home))
    );
    call(json!({"project":1}))?;
    assert!(status()?.pointer("/this_thread/pending_project").is_none());
    call(json!({"detach":true,"title":"Standalone"}))?;
    store.remove_empty_projects(1)?;
    store.change("UPDATE threads SET status='idle' WHERE id=1", [])?;
    assert_eq!(store.thread_by_id(1)?.project, 1);
    store.change("UPDATE threads SET status='idle' WHERE id=?", [side])?;
    assert_eq!(status()?.get("detached"), Some(&json!(true)));
    for id in [1, side] {
        assert_eq!(store.thread_by_id(id)?.project, home);
        assert!(store.thread_by_id(id)?.folder.is_none());
    }
    assert_eq!(store.thread_by_id(1)?.title, "Standalone");
    assert_eq!(store.thread_by_id(2)?.project, 1);
    assert_eq!(
        store.messages(1)?.first().map(|m| m.body.as_str()),
        Some("Keep this")
    );
    let tasks = store.task_lists()?;
    let task = tasks.get(&1).and_then(|v| v.first());
    assert_eq!(task.map(|t| t.project), Some(home));
    call(json!({"detach":true}))?;
    call(json!({"project":1}))?;
    assert_eq!(store.thread_by_id(1)?.project, 1);
    Ok(())
}

#[test]
fn invalid_artwork_leaves_the_thread_and_its_title_alone() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let store = store(&dir)?;
    let server = Server::new(&store, Some(1));
    let before = store.thread_by_id(1)?;
    let update = json!({"changes":[{"project":2,"title":"Bad","icon":"missing.svg"}]});
    assert!(ask(&server, "update_threads", &update).is_err());
    assert_eq!(store.thread_by_id(1)?.project, before.project);
    assert_eq!(store.thread_by_id(1)?.title, before.title);
    Ok(())
}

#[test]
fn identity_controls_can_follow_a_file_and_return_to_manual_names() -> anyhow::Result<()> {
    use anyhow::Context;
    let dir = tempfile::tempdir()?;
    let store = store(&dir)?;
    let server = Server::new(&store, Some(1));
    let root = store
        .snapshot()?
        .projects
        .into_iter()
        .find(|p| p.id == 2)
        .and_then(|p| p.roots.into_iter().next())
        .context("root")?;
    let root = std::path::Path::new(&root);
    std::fs::write(
        root.join("logo.svg"),
        include_bytes!("../../assets/icon.svg"),
    )?;
    std::fs::write(
        root.join("meta.json"),
        r#"{"name":"Named","icon":"logo.svg"}"#,
    )?;
    let call = |change: Value| ask(&server, "update_threads", &json!({"changes":[change]}));
    call(json!({"project":2, "title_from":"project", "icon":"logo.svg"}))?;
    ask(
        &server,
        "update_project",
        &json!({"change":"identity","name_from":"meta.json"}),
    )?;
    let status = ask(&server, "status", &json!({}))?;
    assert_eq!(status.pointer("/this_thread/title"), Some(&json!("Named")));
    assert_eq!(
        status.pointer("/this_thread/identity/icon"),
        Some(&json!(root.join("logo.svg")))
    );
    assert_eq!(
        status.pointer("/project_identity/from"),
        Some(&json!(root.join("meta.json")))
    );
    call(json!({"title":"My chat","icon":""}))?;
    ask(
        &server,
        "update_project",
        &json!({"change":"rename","name":"New"}),
    )?;
    std::fs::write(root.join("meta.json"), r#"{"name":"Other"}"#)?;
    store.refresh_identities()?;
    let status = ask(&server, "status", &json!({}))?;
    assert_eq!(
        status.pointer("/this_thread/title"),
        Some(&json!("My chat"))
    );
    assert_eq!(status.pointer("/this_project/name"), Some(&json!("New")));
    assert!(status.pointer("/this_thread/identity").is_none());
    Ok(())
}

#[test]
fn disable_thread_tools_without_removing_an_extension() -> anyhow::Result<()> {
    use crate::tools::{Kind, Tool, Withheld};
    use anyhow::Context;
    let dir = tempfile::tempdir()?;
    let store = store(&dir)?;
    let changes = |on| {
        Tool::shared(Kind::Server, "cozycode")
            .into_iter()
            .map(|t| (t, on))
            .collect::<Vec<_>>()
    };
    store.set_tools(&changes(false))?;
    for command in ["claude", "codex", "opencode", "agy", "grok"] {
        assert!(!Withheld::of(&store.db()?, command)?.permits(Kind::Server, "cozycode"));
    }
    let off = Withheld::of(&store.db()?, "codex")?;
    assert!(
        Attachment::new(&store, &store.db()?, 1)?
            .filtered(&off)
            .is_none()
    );
    let extra = store.extension_home().join("more");
    std::fs::create_dir_all(&extra)?;
    std::fs::write(
        extra.join("extension.json"),
        r#"{"name":"More","servers":{"here":{"command":"x"}}}"#,
    )?;
    store.set_extension("more", true)?;
    let given = Attachment::new(&store, &store.db()?, 1)?
        .filtered(&off)
        .context("extension")?;
    assert_eq!(given.names(), ["here"]);
    assert!(given.listen.is_none());
    assert_eq!(given.codex_thread(), json!({}));
    assert!(!given.codex().join(" ").contains("mcp_servers.cozycode"));
    assert!(given.opencode().pointer("/mcp/servers/cozycode").is_none());
    assert!(given.opencode().pointer("/mcp/servers/here").is_some());
    let mut claude = Command::new("claude");
    given.claude(&mut claude, false);
    let args: Vec<_> = claude.as_std().get_args().collect();
    assert!(args.iter().any(|s| *s == "mcp__here"));
    store.set_tools(&changes(true))?;
    assert!(Withheld::of(&store.db()?, "claude")?.permits(Kind::Server, "cozycode"));
    Ok(())
}
