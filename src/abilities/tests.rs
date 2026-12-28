use super::{Origin, Skill, disk, probe, servers, speak};
use anyhow::{Context, Result};
use serde_json::json;
use std::path::PathBuf;

fn skill(name: &str) -> Skill {
    Skill {
        name: name.into(),
        title: None,
        detail: String::new(),
        origin: Origin::Personal,
        path: Some(PathBuf::from(format!("/skills/{name}/SKILL.md"))),
    }
}

#[test]
fn a_header_reads_quoted_folded_and_hidden_values() -> Result<()> {
    let plain =
        disk::header("---\nname: review\ndescription: Look: closely\n---\n# Body\nname: x\n")
            .context("plain")?;
    assert_eq!(plain.name.as_deref(), Some("review"));
    assert_eq!(plain.detail, "Look: closely");
    assert!(!plain.hidden);
    let folded = disk::header(
        "---\nname: \"two words\"\ndescription: >-\n  First line\n  and second.\nuser-invocable: False\n---\n",
    )
    .context("folded")?;
    assert_eq!(folded.name.as_deref(), Some("two words"));
    assert_eq!(folded.detail, "First line and second.");
    assert!(folded.hidden);
    assert_eq!(disk::header("# No header"), None);
    Ok(())
}

#[test]
fn skills_in_a_project_come_before_and_hide_the_same_name() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for (folder, name, text) in [
        ("a", "a", "---\nname: a\ndescription: One\n---\n"),
        ("b", "b", "---\ndescription: No name\n---\n"),
        ("c", "c", "---\nname: c\nuser-invocable: false\n---\n"),
        ("d", "d", "no header"),
    ] {
        let at = dir.path().join(folder);
        std::fs::create_dir(&at)?;
        std::fs::write(at.join("SKILL.md"), text)?;
        assert!(at.ends_with(name));
    }
    let found = disk::folder(dir.path(), Origin::Project, None);
    let names: Vec<_> = found.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["a", "b"]);
    let within = disk::folder(dir.path(), Origin::App, Some("tools"));
    assert_eq!(within.first().map(|s| s.name.as_str()), Some("tools:a"));
    Ok(())
}

#[test]
fn claude_rows_split_into_skills_and_commands() {
    let rows = [
        json!({"name":"keep","description":"Passwords (user)","source":"user","descriptionEnding":" (user)"}),
        json!({"name":"design:review","description":"From a plugin"}),
        json!({"name":"code-review","description":"Review the diff","argumentHint":"[level]"}),
        json!({"name":"config","description":"Open settings"}),
        json!({"name":"__hidden","description":""}),
        json!({"name":"tools:fix (MCP)","description":"A prompt"}),
    ];
    let (skills, commands) = probe::split(&rows, &[skill("keep")]);
    let names: Vec<_> = skills.iter().map(|s| (s.name.as_str(), s.origin)).collect();
    assert_eq!(
        names,
        [("keep", Origin::Personal), ("design:review", Origin::App)]
    );
    assert_eq!(skills.first().map(|s| s.detail.as_str()), Some("Passwords"));
    assert!(skills.first().is_some_and(|s| s.path.is_some()));
    let commands: Vec<_> = commands.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(commands, ["code-review", "tools:fix (MCP)"]);
}

#[test]
fn a_codex_row_keeps_its_scope_and_leaves_out_what_is_off() -> Result<()> {
    let row = json!({"name":"docs","description":"Long","interface":{"shortDescription":"Short","displayName":"The Docs"},
        "scope":"system","path":"/x/SKILL.md","enabled":true});
    let found = probe::codex_skill(&row).context("skill")?;
    assert_eq!(
        (found.origin, found.detail.as_str()),
        (Origin::System, "Short")
    );
    assert_eq!(found.shown(), "The Docs");
    // Its shown name counts too: a start, and three more letters.
    assert_eq!(found.answers("the d"), Some(6));
    assert_eq!(found.answers("docs"), Some(0));
    assert_eq!(
        probe::codex_skill(&json!({"name":"docs","enabled":false})),
        None
    );
    Ok(())
}

#[test]
fn a_server_never_shows_more_than_its_program_or_host() {
    let text = "[mcp_servers.search]\ncommand = \"/usr/bin/search-mcp\"\nargs = [\"--key\", \"made-up\"]\n\
        [mcp_servers.search.env]\nTOKEN = \"made-up\"\ncommand = \"nope\"\n\
        [mcp_servers.late]\ncommand = \"/usr/bin/mcp-lazy\"\nargs = [\"--name\", \"late\", \"--\", \"/usr/bin/late-mcp\", \"made-up\"]\n\
        [mcp_servers.\"far-away\"]\nurl = \"https://me:made-up@host.example/path?key=made-up\"\nenabled = false\n[other]\ncommand = \"x\"\n";
    let found = servers::tables(text);
    let seen: Vec<_> = found
        .iter()
        .map(|s| (s.name.as_str(), s.runs.as_str(), s.on))
        .collect();
    assert_eq!(
        seen,
        [
            ("far-away", "https://host.example", false),
            ("late", "late-mcp", true),
            ("search", "search-mcp", true)
        ]
    );
    let lazy = ["--name", "late", "--", "/usr/bin/late-mcp", "made-up"];
    let both = json!({"mcpServers":{
        "one": {"command": "/usr/bin/mcp-lazy", "args": lazy},
        "two": {"command": ["mcp-lazy", "--", "node", "made-up"]}
    }});
    let runs: Vec<_> = servers::listed(both.get("mcpServers"), false)
        .into_iter()
        .map(|s| s.runs)
        .collect();
    assert_eq!(runs, ["late-mcp", "node"]);
    assert!(!format!("{found:?}").contains("made-up"));
}

#[test]
fn claude_gets_the_last_skill_as_its_own_part() {
    let known = [skill("keep"), skill("review")];
    let said = |text: &str| speak::said("claude", text, &known);
    let one = said("$keep save the wifi password");
    assert_eq!(one.text, "");
    assert_eq!(one.command.as_deref(), Some("/keep save the wifi password"));
    let two = said("With $review, then run $keep.");
    assert_eq!(two.text, "With /review, then run /keep.");
    assert_eq!(two.command.as_deref(), Some("/keep ."));
    for plain in ["It costs $20", "echo $HOME", "a$keep", "$unknown thing"] {
        let same = said(plain);
        assert_eq!((same.text.as_str(), same.command), (plain, None));
    }
}

#[test]
fn other_agents_are_pointed_at_the_instructions_once() {
    let known = [skill("keep")];
    let said = speak::said("opencode", "$keep then $keep again", &known);
    assert_eq!(said.command, None);
    assert_eq!(
        said.text,
        "$keep then $keep again\n\n[The user invoked the skill keep. Follow the instructions at: /skills/keep/SKILL.md]"
    );
}

#[test]
fn a_skill_gives_its_instructions_without_its_header() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("SKILL.md");
    let skill = super::Skill {
        name: "tidy".into(),
        title: None,
        detail: String::new(),
        origin: super::Origin::Personal,
        path: Some(path.clone()),
    };
    std::fs::write(&path, "---\nname: tidy\n---\n\n# Tidy\n\nDo it.\n")?;
    assert_eq!(skill.instructions()?, "# Tidy\n\nDo it.");
    std::fs::write(&path, "Just words\n---\nmore")?;
    assert_eq!(skill.instructions()?, "Just words\n---\nmore");
    std::fs::write(&path, "---\nname: tidy\n---\n")?;
    assert!(skill.instructions().is_err());
    Ok(())
}

#[test]
fn a_plugin_skill_belongs_to_its_account_and_folder() -> Result<()> {
    let first = tempfile::tempdir()?;
    let second = tempfile::tempdir()?;
    let mut profile: crate::Profile = serde_json::from_value(json!({
        "name": "Work", "command": "local-test"
    }))?;
    let key = super::list_key(&profile, first.path());
    super::LISTED
        .lock()
        .ok()
        .context("skill cache")?
        .insert(key.clone(), vec![skill("polish")]);
    let ask = |p: &crate::Profile, path| {
        speak::speak(p, path, "$polish", &crate::tools::Withheld::default()).text
    };
    assert!(ask(&profile, first.path()).contains("SKILL.md"));
    assert_eq!(ask(&profile, second.path()), "$polish");
    profile.name = "Personal".into();
    assert_eq!(ask(&profile, first.path()), "$polish");
    super::LISTED
        .lock()
        .ok()
        .context("skill cache")?
        .remove(&key);
    Ok(())
}

#[test]
fn changes_to_a_skill_or_a_server_invalidate_an_open_catalog() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let p: crate::Profile =
        serde_json::from_value(json!({"name":"Work","command":"codex","home":dir.path()}))?;
    let stamp = || p.ability_stamp(dir.path(), None);
    let before = stamp();
    let skill = dir.path().join(".agents/skills/demo");
    std::fs::create_dir_all(&skill)?;
    let path = skill.join("SKILL.md");
    std::fs::write(&path, "first")?;
    let added = stamp();
    assert_ne!(before, added);
    std::fs::write(&path, "second")?;
    let changed = stamp();
    assert_ne!(added, changed);
    std::fs::write(dir.path().join("config.toml"), "[mcp_servers.demo]")?;
    assert_ne!(changed, stamp());
    Ok(())
}

#[test]
fn provider_duplicates_keep_the_first_dispatch_target() {
    let mut first = skill("notes");
    first.origin = Origin::Project;
    let mut list = super::Abilities {
        skills: vec![first.clone(), skill("notes"), skill("Other")],
        ..Default::default()
    };
    list.identify("codex");
    assert_eq!(list.skills.len(), 2);
    assert_eq!(list.skills.first(), Some(&first));
    assert_eq!(
        list.sources.get("notes").map(String::as_str),
        Some("Project")
    );
}
