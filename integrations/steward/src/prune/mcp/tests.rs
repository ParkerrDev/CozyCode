use super::tools::Machine;
use super::*;
use crate::prune::config::PruneConfig;
use crate::prune::places::Places;

struct Fake;

impl Tools for Fake {
    fn list(&self) -> Vec<Value> {
        vec![json!({ "name": "echo" }), json!({ "name": "fails" })]
    }

    fn call(&mut self, client: &str, name: &str, arguments: &Value) -> Result<Value, String> {
        match name {
            "echo" => Ok(json!({ "client": client, "arguments": arguments })),
            _ => Err("it failed".to_owned()),
        }
    }
}

fn session(lines: &str) -> Vec<Value> {
    let mut fake = Fake;
    let mut server = Server::new(&mut fake);
    let mut output = Vec::new();
    server
        .serve(&mut std::io::Cursor::new(lines.as_bytes()), &mut output)
        .unwrap();
    String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn a_session_initializes_lists_and_calls() {
    let answers = session(concat!(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"Claude Code"}}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        "\n\n",
        r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"echo","arguments":{"a":1}}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"fails"}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"approve"}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":7,"method":"nope"}"#,
        "\n",
        "not json\n",
    ));
    assert_eq!(answers.len(), 8);
    assert_eq!(answers[0]["result"]["protocolVersion"], PROTOCOL);
    assert!(
        answers[0]["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("no approve, deny, keep, apply or undo tools")
    );
    assert_eq!(answers[1]["id"], 2);
    assert_eq!(answers[2]["result"]["tools"][0]["name"], "echo");
    let echoed: Value =
        serde_json::from_str(answers[3]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(echoed["client"], "claudecode");
    assert_eq!(answers[3]["result"]["isError"], false);
    assert_eq!(answers[4]["result"]["isError"], true);
    assert_eq!(answers[5]["error"]["code"], -32602);
    assert_eq!(answers[6]["error"]["code"], -32601);
    assert_eq!(answers[7]["error"]["code"], -32700);
}

#[test]
fn a_line_too_long_is_refused_and_the_next_is_read() {
    let long = "x".repeat(MAX_LINE.saturating_add(10));
    let lines = format!(
        "{long}\n{}\n",
        r#"{"jsonrpc":"2.0","id":9,"method":"ping"}"#
    );
    let answers = session(&lines);
    assert_eq!(answers.len(), 2);
    assert_eq!(answers[0]["error"]["code"], -32600);
    assert_eq!(answers[1]["id"], 9);
}

#[test]
fn an_agent_suggests_and_notes_but_cannot_decide() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(home.join("old")).unwrap();
    std::fs::write(home.join("old/big.iso"), vec![0_u8; 9_000]).unwrap();
    let mut machine = Machine {
        places: Places::under(&home),
        config: PruneConfig::default(),
    };
    let names: Vec<String> = machine
        .list()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names.len(), 19);
    for word in ["approve", "deny", "keep", "apply", "undo"] {
        assert!(names.iter().all(|name| !name.contains(word)));
    }
    let usage = machine.call("codex", "agent_usage", &json!({})).unwrap();
    assert_eq!(usage["schema"], 1);
    assert!(usage["totals"]["always_on"].is_array());
    let audit = machine
        .call("codex", "agent_audit", &json!({ "section": "summary" }))
        .unwrap();
    assert_eq!(audit["totals"]["harnesses"], 10);
    assert!(
        machine
            .call("codex", "agent_usage", &json!({ "section": "nope" }))
            .is_err()
    );
    let path = home.join("old/big.iso").display().to_string();
    let suggestion = json!({ "title": "An old ISO", "evidence": ["not opened since 2025-01-02"], "paths": [path] });
    let shown = machine.call("codex", "prune_suggest", &suggestion).unwrap();
    assert_eq!(shown["source"], "agent:codex");
    assert_eq!(shown["status"], "open");
    assert_eq!(shown["preselected"], false);
    let id = shown["id"].as_str().unwrap().to_owned();
    let outside = json!({ "title": "t", "evidence": ["e"], "paths": ["/etc/passwd"] });
    assert!(machine.call("codex", "prune_suggest", &outside).is_err());
    let bare =
        json!({ "title": "t", "evidence": [], "paths": [home.join("old").display().to_string()] });
    assert!(machine.call("codex", "prune_suggest", &bare).is_err());
    let noted = machine
        .call(
            "codex",
            "prune_note",
            &json!({ "id": id, "text": "big and old", "priority": 4 }),
        )
        .unwrap();
    assert_eq!(noted["author"], "agent:codex");
    let listed = machine
        .call("codex", "prune_proposals", &json!({ "status": "open" }))
        .unwrap();
    assert_eq!(listed["total"], 1);
    assert_eq!(listed["proposals"][0]["priority"], 4);
    assert_eq!(listed["proposals"][0]["notes"][0]["agent"], true);
}
