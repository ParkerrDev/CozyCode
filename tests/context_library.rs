//! Run desktop storage checks with the provider and memory homes isolated together.
use anyhow::{Context, Result, ensure};
use omarchycode::{Store, Target};
use std::{fs, os::unix::fs::symlink, path::Path, process::Command};

#[test]
fn personal_files_and_memory() -> Result<()> {
    let home = tempfile::tempdir()?;
    if std::env::var_os("COZY_TEST_CONTEXT_HOME").is_some() {
        let dir = std::env::current_dir()?;
        ensure!(dir.join("test-home").is_file());
        let store = Store::at(dir.join("workspace"))?;
        ensure!(std::env::var_os("HOME").as_deref() == Some(dir.as_os_str()));
        personal(&store, &dir)?;
        installations(&store, &dir)?;
        registrations(&dir)?;
        memory(&store)?;
        return Ok(());
    }
    fs::write(home.path().join("test-home"), "")?;
    let out = Command::new(std::env::current_exe()?)
        .args(["--exact", "personal_files_and_memory", "--nocapture"])
        .env_clear()
        .env("HOME", home.path())
        .env("PATH", "/usr/bin:/bin")
        .env("OMARCHYCODE_KEEP", "off")
        .env("COZY_TEST_CONTEXT_HOME", "1")
        .current_dir(home.path())
        .output()?;
    ensure!(
        out.status.success(),
        "{} {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
}

fn personal(store: &Store, dir: &Path) -> Result<()> {
    let folder = dir.join(".agents/skills/weather");
    let alias = dir.join(".codex/skills/weather");
    fs::create_dir_all(&folder)?;
    fs::create_dir_all(dir.join(".codex/skills"))?;
    symlink(&folder, &alias)?;
    let rule = dir.join(".agents/AGENTS.md");
    fs::write(&rule, "Initial rules")?;
    symlink(&rule, dir.join(".codex/AGENTS.md"))?;
    let body = "---\nname: weather\ndescription: Check the forecast\n---\n# Forecast\n";
    fs::write(folder.join("SKILL.md"), body)?;
    let project = Target::blank(1);
    let catalog = store.context_library(project, true)?;
    assert_eq!(catalog.files.len(), 2);
    let skill = catalog
        .files
        .iter()
        .find(|d| d.source.skill)
        .context("skill")?;
    assert_eq!(skill.source.aliases().len(), 2);
    assert_eq!(skill.summary, "Check the forecast");
    store.save_context_file(&skill.source, &format!("{body}\nUse metric units."))?;
    assert!(alias.is_symlink());
    assert!(fs::read_to_string(alias.join("SKILL.md"))?.contains("metric units"));
    let rules = catalog
        .files
        .iter()
        .find(|d| !d.source.skill)
        .context("rules")?;
    assert_eq!(rules.title, "Shared rules");
    store.save_context_file(&rules.source, "New rules")?;
    assert_eq!(fs::read_to_string(&rule)?, "New rules");
    assert!(store.context_library(project, false)?.files.is_empty());
    Ok(())
}

fn memory(store: &Store) -> Result<()> {
    store.learning(&["on".into()])?;
    for name in ["Preference", "Knowledge"] {
        let entries = store.personal_entries(Some((name, "", "Use meters.")))?;
        let [entry] = entries.as_slice() else {
            anyhow::bail!("one entry")
        };
        assert_eq!(entry.name, name);
        store.personal_entries(Some((name, "Use meters.", "Use kilometres.")))?;
        assert!(
            store
                .personal_entries(Some((name, "Use meters.", "stale")))
                .is_err()
        );
        let entries = store.personal_entries(None)?;
        assert!(entries.iter().any(|e| e.body == "Use kilometres."));
        assert!(
            store
                .personal_entries(Some((name, "Use kilometres.", "")))?
                .is_empty()
        );
    }
    store.learning(&["off".into()])?;
    assert!(
        store
            .personal_entries(Some(("Knowledge", "", "A fact.")))
            .is_err()
    );
    Ok(())
}

fn installations(store: &Store, home: &Path) -> Result<()> {
    use sha2::{Digest, Sha256};
    fs::create_dir_all(home.join(".config/actionshell"))?;
    fs::write(home.join(".config/actionshell/AGENTS.md"), "Brief")?;
    let plugin = home.join(".codex/plugins/cache/marketplace/charts/1/skills/plot");
    fs::create_dir_all(&plugin)?;
    fs::write(plugin.join("SKILL.md"), "Plot a diagram")?;
    let catalog = store.context_library(Target::blank(1), true)?;
    assert!(
        catalog
            .files
            .iter()
            .any(|item| item.title == "Lightweight rules" && item.source.scope == "ActionShell")
    );
    let plot = catalog
        .files
        .iter()
        .find(|item| item.title == "plot")
        .context("plugin")?;
    assert_eq!(plot.source.scope, "Plugin · charts");
    assert!(plot.source.removals().is_empty());
    let skill = catalog
        .files
        .iter()
        .find(|item| item.title == "weather")
        .context("weather")?;
    let link = home.join(".codex/skills/weather");
    let i = skill
        .source
        .removals()
        .iter()
        .position(|r| r.is_link() && r.path() == link)
        .context("link")?;
    skill.source.remove(i)?;
    assert!(!link.is_symlink());
    assert!(home.join(".agents/skills/weather/SKILL.md").exists());
    let digest = Sha256::digest(link.as_os_str().as_encoded_bytes());
    assert!(
        home.join(format!(
            ".local/share/agent-sync/excluded/skills/{digest:x}"
        ))
        .is_file()
    );
    Ok(())
}

fn registrations(home: &Path) -> Result<()> {
    use sha2::{Digest, Sha256};
    let base = home.join(".local/share/agent-sync");
    fs::write(
        base.join("state.json"),
        r#"{"mcp":{"opencode":["charts"]}}"#,
    )?;
    let profile: omarchycode::Profile =
        serde_json::from_value(serde_json::json!({"name":"Work","command":"opencode"}))?;
    fs::create_dir_all(home.join(".config/opencode"))?;
    let config = home.join(".config/opencode/opencode.json");
    let settings =
        r#"{"mcp":{"servers":{"charts":{"command":["plot"]},"weather":{"command":["weather"]}}}}"#;
    fs::write(&config, settings)?;
    let list = profile.abilities(home);
    let charts = list
        .servers
        .iter()
        .find(|s| s.name == "charts")
        .context("charts")?;
    assert_eq!(charts.source, "Agent Sync");
    fs::write(&config, format!("{settings} "))?;
    let digest = Sha256::digest("opencode/charts");
    let skip = base.join(format!("excluded/mcp/{digest:x}"));
    assert!(charts.remove().is_err());
    assert!(!skip.exists());
    fs::write(&config, settings)?;
    charts.remove()?;
    assert!(skip.exists());
    let after = profile.abilities(home);
    assert_eq!(after.servers.len(), 1);
    assert_eq!(after.servers.first().context("remaining")?.name, "weather");
    Ok(())
}
