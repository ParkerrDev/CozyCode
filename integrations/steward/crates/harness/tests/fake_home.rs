//! Every transcript format over a made-up home: one small transcript a
//! harness, each calling the same MCP server and skill, read into the usage
//! report and the audit, then read again from the cache.

#![expect(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "the helpers that build and read the fake home fail the test loudly, as the tests themselves do"
)]

use harness::{AuditReport, Options, UsageReport};
use reclaim::Context;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// 2025-12-06, a day after every dated line below.
const NOW: i64 = 1_765_000_000;
const AT: &str = "2025-12-05T10:00:00Z";
const AT_MS: i64 = 1_764_928_800_000;

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn lines(path: &Path, rows: &[Value]) {
    let text: Vec<String> = rows.iter().map(Value::to_string).collect();
    write(path, &format!("{}\n", text.join("\n")));
}

fn setup(home: &Path) {
    let skill =
        "---\nname: alpha\ndescription: Checks things carefully for the person\n---\nBody.\n";
    write(&home.join(".claude/skills/alpha/SKILL.md"), skill);
    write(&home.join(".agents/skills/alpha/SKILL.md"), skill);
    write(&home.join(".agents/AGENTS.md"), "# Shared rules\n");
    std::os::unix::fs::symlink(
        home.join(".agents/AGENTS.md"),
        home.join(".codex/AGENTS.md"),
    )
    .unwrap();
    write(&home.join(".claude/CLAUDE.md"), "# Not the shared file\n");
    let server = json!({ "mcpServers": { "steward": { "command": "/bin/true", "env": { "TOKEN": "hidden-value" } } } });
    write(&home.join(".claude.json"), &server.to_string());
    for program in ["claude", "codex"] {
        let path = home.join(".local/bin").join(program);
        write(&path, "#!/bin/sh\n");
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
    }
}

fn claude(home: &Path) {
    let read = json!({ "file_path": home.join(".claude/skills/alpha/SKILL.md") });
    lines(
        &home.join(".claude/projects/-p/one.jsonl"),
        &[
            json!({ "type": "user", "timestamp": AT, "message": { "role": "user", "content": "<command-name>/alpha</command-name>" } }),
            json!({ "type": "assistant", "timestamp": AT, "message": { "content": [
                { "type": "tool_use", "id": "c1", "name": "mcp__steward__memory", "input": {} },
                { "type": "tool_use", "id": "c2", "name": "Skill", "input": { "skill": "alpha" } },
                { "type": "tool_use", "id": "c3", "name": "Read", "input": read },
            ] } }),
            json!({ "type": "user", "timestamp": AT, "message": { "content": [
                { "type": "tool_result", "tool_use_id": "c1", "content": "x".repeat(400) },
            ] } }),
        ],
    );
}

fn codex_rows(call: &str) -> Vec<Value> {
    let item =
        |payload: Value| json!({ "timestamp": AT, "type": "response_item", "payload": payload });
    vec![
        item(
            json!({ "type": "function_call", "name": "memory", "namespace": "mcp__steward", "arguments": "{}", "call_id": call }),
        ),
        item(json!({ "type": "function_call_output", "call_id": call, "output": "y".repeat(78) })),
        item(
            json!({ "type": "custom_tool_call", "name": "exec", "input": "await tools.mcp__steward__disk_report({});", "call_id": "x1" }),
        ),
        item(json!({ "type": "custom_tool_call_output", "call_id": "x1", "output": "z" })),
        item(
            json!({ "type": "function_call", "name": "exec_command", "arguments": "{\"cmd\":\"cat ~/.agents/skills/alpha/SKILL.md\"}", "call_id": "x2" }),
        ),
        json!({ "timestamp": AT, "type": "event_msg", "payload": { "type": "user_message", "message": "use $alpha please" } }),
    ]
}

fn codex(home: &Path) {
    lines(
        &home.join(".codex/sessions/2025/12/05/rollout-a.jsonl"),
        &codex_rows("k1"),
    );
    let text: Vec<String> = codex_rows("k2").iter().map(Value::to_string).collect();
    let packed = ruzstd::encoding::compress_to_vec(
        text.join("\n").as_bytes(),
        ruzstd::encoding::CompressionLevel::Fastest,
    );
    let archive = home.join(".codex/archived_sessions/rollout-b.jsonl.zst");
    std::fs::create_dir_all(archive.parent().unwrap()).unwrap();
    std::fs::write(archive, packed).unwrap();
}

fn opencode(home: &Path) {
    let path = home.join(".local/share/opencode/opencode.db");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let db = rusqlite::Connection::open(path).unwrap();
    db.execute_batch(
        "CREATE TABLE session_part (id TEXT, type TEXT, time_created INTEGER, data TEXT);
         CREATE TABLE session_message (id TEXT, type TEXT, time_created INTEGER, data TEXT);
         CREATE TABLE message (id TEXT, time_created INTEGER, data TEXT);
         CREATE TABLE part (id TEXT, message_id TEXT, time_created INTEGER, data TEXT);",
    )
    .unwrap();
    let parts = [
        json!({ "name": "steward_memory", "id": "o1", "state": { "input": {}, "output": "1234" } }),
        json!({ "name": "execute", "id": "o2", "state": { "input": { "code": "await tools.steward.disk_report({})" }, "output": "12" } }),
        json!({ "name": "skill", "id": "o3", "state": { "input": { "name": "alpha" } } }),
    ];
    for part in parts {
        db.execute(
            "INSERT INTO session_part VALUES ('p', 'tool', ?1, ?2)",
            rusqlite::params![AT_MS, part.to_string()],
        )
        .unwrap();
    }
    let said = json!({ "text": "try /alpha now" }).to_string();
    db.execute(
        "INSERT INTO session_message VALUES ('m', 'user', ?1, ?2)",
        rusqlite::params![AT_MS, said],
    )
    .unwrap();
    let old = json!({ "type": "tool", "tool": "steward_memory", "callID": "o4", "state": { "output": "x" } });
    db.execute(
        "INSERT INTO message VALUES ('m1', ?1, ?2)",
        rusqlite::params![AT_MS, json!({ "role": "assistant" }).to_string()],
    )
    .unwrap();
    db.execute(
        "INSERT INTO part VALUES ('q', 'm1', ?1, ?2)",
        rusqlite::params![AT_MS, old.to_string()],
    )
    .unwrap();
}

fn others(home: &Path) {
    lines(
        &home.join(".grok/sessions/f/id/chat_history.jsonl"),
        &[
            json!({ "type": "assistant", "tool_calls": [{ "id": "g1", "name": "use_tool", "arguments": "{\"tool_name\":\"steward__memory\",\"tool_input\":{}}" }] }),
            json!({ "type": "tool_result", "tool_call_id": "g1", "content": "abcd" }),
        ],
    );
    lines(
        &home.join(".cursor/projects/p/agent-transcripts/x/x.jsonl"),
        &[json!({ "role": "assistant", "message": { "content": [
            { "type": "tool_use", "name": "CallDynamicTool", "input": { "namespace": "steward", "toolName": "memory", "arguments": {} } },
        ] } })],
    );
    lines(
        &home.join(".pi/agent/sessions/f/s.jsonl"),
        &[
            json!({ "type": "message", "timestamp": AT, "message": { "role": "assistant", "content": [{ "type": "toolCall", "id": "p1", "name": "mcp", "arguments": { "server": "steward", "tool": "memory" } }] } }),
            json!({ "type": "message", "timestamp": AT, "message": { "role": "toolResult", "toolCallId": "p1", "content": [{ "type": "text", "text": "abc" }] } }),
        ],
    );
    let chat = json!({ "messages": [
        { "type": "user", "timestamp": AT, "content": "/alpha go" },
        { "type": "gemini", "timestamp": AT, "toolCalls": [{ "id": "q1", "name": "steward__memory", "args": {}, "result": "ok" }] },
    ] });
    write(&home.join(".qwen/tmp/h/chats/c.json"), &chat.to_string());
    antigravity(home);
}

fn antigravity(home: &Path) {
    let root = home.join(".gemini/antigravity-cli");
    std::fs::create_dir_all(root.join("conversations")).unwrap();
    let db = rusqlite::Connection::open(root.join("conversations/a.db")).unwrap();
    db.execute_batch("CREATE TABLE steps (step_payload BLOB)")
        .unwrap();
    let (name, args) = (b"mcp_steward_memory", br#"{"x":1}"#);
    let mut step = vec![0x12, u8::try_from(name.len()).unwrap()];
    step.extend_from_slice(name);
    step.extend_from_slice(&[0x1a, u8::try_from(args.len()).unwrap()]);
    step.extend_from_slice(args);
    for _ in 0..2 {
        db.execute("INSERT INTO steps VALUES (?1)", [&step])
            .unwrap();
    }
    lines(
        &root.join("history.jsonl"),
        &[json!({ "display": "/alpha please", "timestamp": AT_MS })],
    );
}

fn reports(home: &Path, state: &Path) -> (UsageReport, AuditReport) {
    let context = Context::under(home, NOW).unwrap();
    let mut options = Options::from_process();
    options.state_dir = Some(state.to_path_buf());
    options.path = Some(String::new());
    options.skills.env = skills::Environment::default();
    harness::reports(&context, &options)
}

fn harness_row<'a>(list: &'a Value, harness: &str) -> &'a Value {
    let rows = list.as_array().unwrap();
    rows.iter().find(|row| row["harness"] == harness).unwrap()
}

fn fake() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let state = dir.path().join("state");
    std::fs::create_dir_all(home.join(".codex")).unwrap();
    setup(&home);
    claude(&home);
    codex(&home);
    opencode(&home);
    others(&home);
    (dir, home, state)
}

fn skill_counts(report: &Value) {
    let skill = report["skills"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["skill"] == "alpha")
        .unwrap();
    assert_eq!(skill["installed"], true);
    let by = |h: &str| harness_row(&skill["by_harness"], h).clone();
    assert_eq!(by("claude")["tool"]["all"], 1);
    assert_eq!(by("claude")["read"]["all"], 1);
    assert_eq!(by("claude")["mention"]["all"], 1);
    assert_eq!(by("codex")["read"]["all"], 2);
    assert_eq!(by("codex")["mention"]["all"], 2);
    assert_eq!(by("opencode")["tool"]["all"], 1);
    assert_eq!(by("opencode")["mention"]["all"], 1);
    assert_eq!(by("qwen")["mention"]["all"], 1);
    assert_eq!(by("antigravity")["mention"]["all"], 1);
}

#[test]
fn every_format_counts_the_same_server_and_skill() {
    let (_dir, home, state) = fake();
    let (usage, _) = reports(&home, &state);
    let report = serde_json::to_value(&usage).unwrap();
    let server = report["mcp"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["server"] == "steward")
        .unwrap();
    assert_eq!(server["configured"], true);
    let calls = |h: &str| {
        harness_row(&server["by_harness"], h)["calls"]["all"]
            .as_u64()
            .unwrap()
    };
    assert_eq!(calls("claude"), 1);
    assert_eq!(
        calls("codex"),
        4,
        "two rollouts, one plain and one archived, each a call and a script call"
    );
    assert_eq!(
        calls("opencode"),
        3,
        "session_part, a Code Mode script and the old part table"
    );
    for one in ["grok", "cursor", "pi", "qwen"] {
        assert_eq!(calls(one), 1, "{one}");
    }
    assert_eq!(
        calls("antigravity"),
        1,
        "the same name and arguments twice count once"
    );
    let claude = harness_row(&server["by_harness"], "claude");
    assert_eq!(claude["result_bytes"]["all"], 400);
    assert_eq!(claude["result_tokens"]["all"], 100);
    assert_eq!(server["calls"]["d7"], server["calls"]["all"]);
    let tools: Vec<&str> = server["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["tool"].as_str())
        .collect();
    assert!(
        tools.contains(&"memory") && tools.contains(&"disk_report"),
        "{tools:?}"
    );

    skill_counts(&report);

    let read = report["harnesses"].as_array().unwrap();
    assert_eq!(read.len(), harness::Harness::ALL.len());
    assert_eq!(harness_row(&report["harnesses"], "codex")["sources"], 2);
    assert_eq!(report["totals"]["harnesses"], 8);
}

#[test]
fn a_second_read_comes_from_the_cache_and_an_appended_line_is_read_on() {
    let (_dir, home, state) = fake();
    let first = serde_json::to_value(reports(&home, &state).0).unwrap();
    assert!(state.join(harness::scan::CACHE_FILE).is_file());
    let again = serde_json::to_value(reports(&home, &state).0).unwrap();
    assert_eq!(first["mcp"], again["mcp"]);
    assert_eq!(harness_row(&again["harnesses"], "claude")["reread"], 0);

    let path = home.join(".claude/projects/-p/one.jsonl");
    let more = json!({ "type": "assistant", "timestamp": AT, "message": { "content": [
        { "type": "tool_use", "id": "c9", "name": "mcp__steward__memory", "input": {} },
    ] } });
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str(&more.to_string());
    text.push('\n');
    std::fs::write(&path, text).unwrap();
    let grown = serde_json::to_value(reports(&home, &state).0).unwrap();
    let server = grown["mcp"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["server"] == "steward")
        .unwrap();
    assert_eq!(
        harness_row(&server["by_harness"], "claude")["calls"]["all"],
        2
    );
    let cache = std::fs::read_to_string(state.join(harness::scan::CACHE_FILE)).unwrap();
    assert!(!cache.contains("hidden-value"));
}

#[test]
fn the_audit_finds_drift_and_keeps_env_values_out() {
    let (_dir, home, state) = fake();
    let (_, audit) = reports(&home, &state);
    let report = serde_json::to_value(&audit).unwrap();
    let text = report.to_string();
    assert!(!text.contains("hidden-value"));
    assert_eq!(report["totals"]["harnesses"], 10);
    let codex = harness_row(&report["harnesses"], "codex");
    assert_eq!(codex["instructions"]["shared"], true);
    let drift = report["drift"].as_array().unwrap();
    let kinds: Vec<&str> = drift.iter().filter_map(|d| d["kind"].as_str()).collect();
    assert!(
        drift
            .iter()
            .any(|d| d["kind"] == "instructions-not-shared" && d["harness"] == "claude"),
        "{kinds:?}"
    );
}
