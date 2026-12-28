//! The inventory and the duplicates scanner over a made-up home with every
//! kind of root, link, plugin and agent-sync manifest in it.

#![expect(
    clippy::unwrap_used,
    reason = "the helpers that build the fake home fail the test loudly, as the tests themselves do"
)]

use reclaim::{Action, Context, Scanner};
use skills::{Agent, Attention, Duplicates, Environment, Options, Scope};
use std::path::{Path, PathBuf};

fn skill(dir: &Path, name: &str, description: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {description}\nargument-hint: [one|two]\n---\nBody of {name}.\n"),
    )
    .unwrap();
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

struct Fake {
    _dir: tempfile::TempDir,
    home: PathBuf,
    options: Options,
}

fn fake() -> Fake {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let h = &home;
    let words = "Builds and checks things for the person in a careful and thorough way";
    skill(&h.join(".claude/skills/alpha"), "alpha", words);
    skill(&h.join(".agents/skills/alpha"), "alpha", words);
    skill(
        &h.join(".config/opencode/skills/beta"),
        "beta",
        "Beta does one small job",
    );
    skill(
        &h.join(".agents/skills/beta"),
        "beta",
        "Beta does one small job",
    );
    std::fs::create_dir_all(h.join(".cursor/skills")).unwrap();
    std::os::unix::fs::symlink(h.join(".agents/skills/beta"), h.join(".cursor/skills/beta"))
        .unwrap();
    std::fs::create_dir_all(h.join(".grok")).unwrap();
    std::os::unix::fs::symlink(h.join(".claude/skills"), h.join(".grok/skills")).unwrap();
    skill(&h.join(".config/opencode/skills/gamma"), "gamma", "Gamma");
    skill(&h.join(".agents/skills/gamma"), "gamma", "Gamma");
    skill(
        &h.join(".codex/skills/.system/sys"),
        "sys",
        "Shipped with Codex",
    );
    configs(h);
    let proc_root = dir.path().join("proc");
    write(&proc_root.join("7/comm"), "opencode\n");
    let options = Options {
        env: Environment::default(),
        divisor: 4,
        proc_root,
    };
    Fake {
        _dir: dir,
        home,
        options,
    }
}

/// A plugin, Claude Code's settings, an MCP server and agent-sync's hub.
fn configs(h: &Path) {
    let plugin = h.join(".claude/plugins/cache/m/p/1.0");
    skill(&plugin.join("skills/delta"), "delta", "Delta");
    skill(&h.join(".config/opencode/skills/delta"), "delta", "Delta");
    write(
        &h.join(".claude/plugins/installed_plugins.json"),
        &format!(
            r#"{{"plugins":{{"p@m":[{{"installPath":"{}","gitCommitSha":"abc123"}}]}}}}"#,
            plugin.display()
        ),
    );
    write(
        &h.join(".claude/settings.json"),
        r#"{"skillOverrides":{"alpha":"name-only"}}"#,
    );
    write(
        &h.join(".config/opencode/opencode.json"),
        r#"{"mcp":{"gh":{"type":"remote","url":"https://x.example/mcp?token=SECRET","headers":{"A":"SECRET"}}}}"#,
    );
    write(
        &h.join(".local/share/agent-sync/hub/skills.json"),
        r#"{"gamma":{"owner":"box","path":"~/src/gamma"}}"#,
    );
    write(
        &h.join(".local/share/agent-sync/hub/mcp.json"),
        r#"{"gh":{"any":{"command":"gh"}}}"#,
    );
    write(
        &h.join(".config/agent-sync/config.json"),
        r#"{"machine":"box"}"#,
    );
}

#[test]
fn the_inventory_sees_every_root_link_plugin_and_agent() {
    let fake = fake();
    let context = Context::under(&fake.home, 2_000_000_000).unwrap();
    let inventory = skills::inventory_with(&context, &fake.options);
    let names: Vec<&str> = inventory
        .skills
        .iter()
        .map(|skill| skill.dir_name.as_str())
        .collect();
    assert_eq!(names.len(), 9, "{names:?} {:?}", inventory.notes);
    let alpha = inventory
        .skills
        .iter()
        .find(|skill| {
            skill.real_path
                == fake
                    .home
                    .join(".claude/skills/alpha")
                    .canonicalize()
                    .unwrap()
        })
        .unwrap();
    assert_eq!(
        alpha.agents,
        [Agent::Claude, Agent::Cursor, Agent::Opencode, Agent::Grok]
    );
    assert!(alpha.attention.contains(&Attention::Duplicate));
    assert_eq!(alpha.state[0].value, "name-only");
    assert!(alpha.invocation.iter().any(|call| call.text == "/alpha"));
    assert_eq!(alpha.arguments.len(), 1);
    let delta = inventory
        .skills
        .iter()
        .find(|skill| skill.scope == Scope::Plugin)
        .unwrap();
    assert_eq!(delta.invocation[0].text, "/p:delta");
    assert_eq!(
        delta.origin.as_ref().unwrap().installed_sha.as_deref(),
        Some("abc123")
    );
    assert!(
        inventory
            .skills
            .iter()
            .any(|skill| skill.dir_name == "sys" && skill.builtin)
    );
    assert_eq!(inventory.plugins[0].skills, 1);
    assert_eq!(inventory.running, [Agent::Opencode]);
    let opencode = inventory
        .totals
        .iter()
        .find(|total| total.agent == Agent::Opencode)
        .unwrap();
    assert_eq!(opencode.skills, 7);
    assert!(opencode.running && opencode.tokens_per_turn > 0);
    assert!(inventory.mcp[0].synced);
    assert_eq!(inventory.sync.machine.as_deref(), Some("box"));
    let json = serde_json::to_string(&inventory).unwrap();
    assert!(!json.contains("SECRET"));
}

#[test]
fn duplicates_offer_only_copies_no_agent_needs() {
    let fake = fake();
    let context = Context::under(&fake.home, 2_000_000_000).unwrap();
    let scanner = Duplicates {
        options: fake.options.clone(),
    };
    assert_eq!(scanner.name(), "skills.duplicates");
    let findings = scanner.scan(&context);
    let ids: Vec<&str> = findings
        .candidates
        .iter()
        .map(|candidate| candidate.id.as_str())
        .collect();
    assert_eq!(ids, ["skills.duplicates:beta"], "{findings:#?}");
    let beta = &findings.candidates[0];
    assert_eq!(beta.items.len(), 1);
    let gone = fake
        .home
        .join(".config/opencode/skills/beta")
        .canonicalize()
        .unwrap();
    assert_eq!(beta.items[0].action, Action::Trash { path: gone });
    assert!(beta.undoable());
    assert!(
        beta.evidence
            .iter()
            .any(|fact| fact.fact.contains("in OpenCode"))
    );
    let managed: Vec<&str> = findings
        .refused
        .iter()
        .map(|refused| refused.why.as_str())
        .collect();
    assert!(managed.contains(&skills::sync::MANAGED), "{managed:?}");
    let again = scanner.scan(&context);
    assert_eq!(again.candidates, findings.candidates);
}
