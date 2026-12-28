//! The audit: every harness steward knows, whether it is installed, where
//! its program and config are, the MCP servers and skills it has, the
//! instructions file it reads and where that resolves, what every turn
//! costs it before any work, and where the harnesses drift apart.

use crate::model::{
    AlwaysOn, AuditReport, AuditTotals, DAY, Definitions, Drift, Harness, HarnessSetup,
    Instructions, Note, SCHEMA, T3Copy, T3Provider,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// What the audit reads, gathered once.
pub struct Inputs<'a> {
    pub context: &'a reclaim::Context,
    pub inventory: &'a skills::Inventory,
    /// Each server's definitions, by name.
    pub definitions: &'a BTreeMap<String, Definitions>,
    /// `PATH`, to find programs by.
    pub path: Option<&'a str>,
    pub divisor: u32,
    pub proc_root: &'a Path,
}

/// The programs a harness is started as.
fn programs(harness: Harness) -> &'static [&'static str] {
    match harness {
        Harness::Claude => &["claude"],
        Harness::Codex => &["codex"],
        Harness::Opencode => &["opencode"],
        Harness::Cursor => &["cursor-agent"],
        Harness::Grok => &["grok"],
        Harness::Pi => &["pi"],
        Harness::Qwen => &["qwen"],
        Harness::Antigravity => &["agy"],
        Harness::T3 => &["t3"],
        Harness::Freebuff => &["freebuff"],
    }
}

/// The folders searched beside `PATH`: the service that runs a scan may
/// have a shorter one than a terminal.
fn search_dirs(home: &Path, path: Option<&str>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = path
        .unwrap_or("")
        .split(':')
        .filter(|dir| dir.starts_with('/'))
        .take(64)
        .map(PathBuf::from)
        .collect();
    for extra in [
        ".local/bin",
        ".local/state/omarchy/agent-accounts/bin",
        ".local/share/mise/shims",
        ".bun/bin",
        ".npm-global/bin",
        ".cargo/bin",
    ] {
        dirs.push(home.join(extra));
    }
    dirs.extend(["/usr/local/bin", "/usr/bin"].map(PathBuf::from));
    dirs
}

fn is_program(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(path)
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// The first program of `harness` found, and what it resolves to.
fn binary(harness: Harness, dirs: &[PathBuf], home: &Path) -> Option<PathBuf> {
    let found = programs(harness).iter().find_map(|name| {
        dirs.iter()
            .map(|dir| dir.join(name))
            .find(|path| is_program(path))
    });
    found.or_else(|| match harness {
        Harness::T3 => {
            Some(home.join(".local/share/t3code/T3-Code.AppImage")).filter(|p| is_program(p))
        }
        Harness::Freebuff => {
            Some(home.join(".local/share/freebuff-acp/freebuff-acp")).filter(|p| is_program(p))
        }
        _ => None,
    })
}

/// A harness's config folder.
fn config_dir(harness: Harness, context: &reclaim::Context) -> Option<PathBuf> {
    let home = &context.home;
    let dir = match harness {
        Harness::Claude => home.join(".claude"),
        Harness::Codex => {
            std::env::var_os("CODEX_HOME").map_or_else(|| home.join(".codex"), PathBuf::from)
        }
        Harness::Opencode => context.config_home.join("opencode"),
        Harness::Cursor => home.join(".cursor"),
        Harness::Grok => home.join(".grok"),
        Harness::Pi => home.join(".pi/agent"),
        Harness::Qwen => home.join(".qwen"),
        Harness::Antigravity => home.join(".gemini/config"),
        Harness::T3 => home.join(".t3/userdata"),
        Harness::Freebuff => [".config/freebuff", ".freebuff", ".local/share/freebuff-acp"]
            .iter()
            .map(|dir| home.join(dir))
            .find(|dir| dir.is_dir())?,
    };
    Some(dir)
}

/// The instructions files a harness reads, in the order it looks; `None`
/// where steward does not know of one.
fn instruction_files(harness: Harness, dir: &Path) -> Option<Vec<PathBuf>> {
    let names: &[&str] = match harness {
        Harness::Claude => &["CLAUDE.md"],
        Harness::Codex => &["AGENTS.override.md", "AGENTS.md"],
        Harness::Opencode | Harness::Grok | Harness::Pi | Harness::Antigravity => &["AGENTS.md"],
        Harness::Qwen => &["QWEN.md", "AGENTS.md"],
        Harness::Cursor | Harness::T3 | Harness::Freebuff => return None,
    };
    let mut files: Vec<PathBuf> = names.iter().map(|name| dir.join(name)).collect();
    if harness == Harness::Antigravity
        && let Some(gemini) = dir.parent()
    {
        files.push(gemini.join("GEMINI.md"));
    }
    if harness == Harness::Qwen {
        files.splice(0..0, qwen_context_files(dir));
    }
    Some(files)
}

/// The files Qwen Code's `context.fileName` names, where it names any.
fn qwen_context_files(dir: &Path) -> Vec<PathBuf> {
    let settings = skills::read::json(&dir.join("settings.json"), skills::read::MAX_READ, true);
    let names = settings
        .ok()
        .and_then(|value| value.get("context")?.get("fileName").cloned());
    match names {
        Some(Value::String(name)) => vec![dir.join(name)],
        Some(Value::Array(list)) => list
            .iter()
            .take(8)
            .filter_map(Value::as_str)
            .map(|name| dir.join(name))
            .collect(),
        _ => Vec::new(),
    }
}

/// The shared instructions file every harness is meant to read.
#[must_use]
pub fn shared_instructions(home: &Path) -> PathBuf {
    home.join(".agents/AGENTS.md")
}

fn instructions(files: &[PathBuf], shared: &Path, divisor: u32) -> Option<Instructions> {
    let path = files
        .iter()
        .find(|path| path.symlink_metadata().is_ok())
        .or_else(|| files.last())?
        .clone();
    let exists = path.exists();
    let resolves_to = std::fs::canonicalize(&path).ok();
    let shared = resolves_to.is_some() && resolves_to == std::fs::canonicalize(shared).ok();
    let bytes = std::fs::metadata(&path).map_or(0, |meta| meta.len());
    Some(Instructions {
        symlink: path
            .symlink_metadata()
            .is_ok_and(|meta| meta.file_type().is_symlink()),
        path,
        exists,
        resolves_to,
        shared,
        bytes,
        tokens: bytes.checked_div(u64::from(divisor)).unwrap_or(0),
    })
}

/// Names of the MCP servers `agent` has on.
fn servers_of(inventory: &skills::Inventory, agent: skills::Agent) -> Vec<String> {
    inventory
        .mcp
        .iter()
        .filter(|server| {
            server
                .entries
                .iter()
                .any(|entry| entry.agent == agent && entry.enabled != Some(false))
        })
        .map(|server| server.name.clone())
        .collect()
}

/// Names of the skills `agent` sees, and how many of them are loaded.
fn skills_of(inventory: &skills::Inventory, agent: skills::Agent) -> (Vec<String>, u32) {
    let names: BTreeSet<String> = inventory
        .skills
        .iter()
        .filter(|skill| skill.agents.contains(&agent))
        .map(|skill| skill.display_name.clone())
        .collect();
    let loaded = inventory
        .totals
        .iter()
        .find(|total| total.agent == agent)
        .map_or(0, |total| total.loaded);
    (names.into_iter().collect(), loaded)
}

/// What every turn of `harness` pays before any work.
#[must_use]
pub fn always_on(
    harness: Harness,
    inputs: &Inputs<'_>,
    servers: &[String],
    instructions: Option<&Instructions>,
) -> AlwaysOn {
    let skills = harness.agent().map_or(0, |agent| {
        inputs
            .inventory
            .totals
            .iter()
            .find(|total| total.agent == agent)
            .map_or(0, |total| total.tokens_per_turn)
    });
    let mine: Vec<&Definitions> = servers
        .iter()
        .filter_map(|name| inputs.definitions.get(name))
        .collect();
    let mcp_definitions = mine
        .iter()
        .fold(0_u64, |sum, d| sum.saturating_add(d.tokens));
    let mcp_deferred = mine
        .iter()
        .fold(0_u64, |sum, d| sum.saturating_add(d.deferred_tokens));
    let instructions = instructions
        .filter(|file| file.exists)
        .map_or(0, |file| file.tokens);
    AlwaysOn {
        harness,
        skills,
        mcp_definitions,
        mcp_deferred,
        instructions,
        total: skills
            .saturating_add(mcp_definitions)
            .saturating_add(instructions),
    }
}

/// Which harnesses have a process running, by the names they run as.
fn running(proc_root: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let Ok(listing) = std::fs::read_dir(proc_root) else {
        return out;
    };
    for entry in listing.flatten().take(skills::running::MAX_PROCESSES) {
        if let Ok(comm) = std::fs::read_to_string(entry.path().join("comm")) {
            out.insert(comm.trim().to_owned());
        }
    }
    out
}

fn is_running(harness: Harness, inventory: &skills::Inventory, comms: &BTreeSet<String>) -> bool {
    match harness.agent() {
        Some(agent) => inventory.running.contains(&agent),
        None => match harness {
            Harness::T3 => comms.contains("t3code") || comms.contains("t3-code"),
            _ => comms.contains("freebuff") || comms.contains("freebuff-acp"),
        },
    }
}

/// One harness as it is set up.
fn setup(harness: Harness, inputs: &Inputs<'_>, comms: &BTreeSet<String>) -> HarnessSetup {
    let home = &inputs.context.home;
    let dirs = search_dirs(home, inputs.path);
    let found = binary(harness, &dirs, home);
    let config_dir = config_dir(harness, inputs.context);
    let config_present = config_dir.as_deref().is_some_and(Path::is_dir);
    let files = config_dir
        .as_deref()
        .and_then(|dir| instruction_files(harness, dir));
    let shared = shared_instructions(home);
    let instructions = files
        .as_deref()
        .and_then(|files| instructions(files, &shared, inputs.divisor));
    let (mcp_servers, (skills, skills_loaded)) = match harness.agent() {
        Some(agent) => (
            servers_of(inputs.inventory, agent),
            skills_of(inputs.inventory, agent),
        ),
        None => (Vec::new(), (Vec::new(), 0)),
    };
    let always_on = always_on(harness, inputs, &mcp_servers, instructions.as_ref());
    let mut unknown = Vec::new();
    if files.is_none() {
        unknown.push("no global instructions file steward knows of".to_owned());
    }
    if harness == Harness::Freebuff {
        unknown.push("where it keeps MCP servers and skills".to_owned());
    }
    let (providers, copies) = if harness == Harness::T3 {
        (t3_providers(home), t3_copies(home))
    } else {
        (Vec::new(), Vec::new())
    };
    HarnessSetup {
        harness,
        label: harness.label(),
        installed: found.is_some(),
        binary_resolves_to: found.as_deref().and_then(|p| std::fs::canonicalize(p).ok()),
        binary: found,
        config_dir,
        config_present,
        instructions,
        mcp_servers,
        skills,
        skills_loaded,
        always_on,
        running: is_running(harness, inputs.inventory, comms),
        providers,
        copies,
        unknown,
    }
}

/// The providers T3 Code's settings name: only their id, driver, whether
/// they are on and the program they start are read.
fn t3_providers(home: &Path) -> Vec<T3Provider> {
    let file = home.join(".t3/userdata/settings.json");
    let Ok(settings) = skills::read::json(&file, skills::read::LARGE_READ, false) else {
        return Vec::new();
    };
    let instances = settings.get("providerInstances").and_then(Value::as_object);
    instances
        .into_iter()
        .flatten()
        .take(64)
        .map(|(id, instance)| {
            let config = instance.get("config");
            let program = ["binaryPath", "commandPath"]
                .iter()
                .find_map(|key| config?.get(*key)?.as_str())
                .map(PathBuf::from);
            T3Provider {
                id: skills::read::clip(id, 128),
                driver: skills::read::clip(
                    instance.get("driver").and_then(Value::as_str).unwrap_or(""),
                    64,
                ),
                enabled: instance
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                program,
            }
        })
        .collect()
}

/// The harness's own config folder that T3 Code's copy for `driver` stands
/// in for.
fn system_dir(home: &Path, driver: &str) -> Option<PathBuf> {
    match driver {
        "antigravity" => Some(home.join(".gemini/config")),
        _ => None,
    }
}

/// Every file in T3 Code's per-provider config folders, and whether each
/// is a link to the harness's own.
fn t3_copies(home: &Path) -> Vec<T3Copy> {
    let root = home.join(".t3/userdata/providers");
    let mut out = Vec::new();
    for driver_dir in sessions::util::children(&root, 64) {
        let driver = sessions::util::name_of(&driver_dir);
        let system = system_dir(home, &driver);
        for instance in sessions::util::children(&driver_dir, 64) {
            let config = instance.join("config");
            let Ok(listing) = std::fs::read_dir(&config) else {
                continue;
            };
            let mut entries: Vec<PathBuf> = listing.flatten().take(512).map(|e| e.path()).collect();
            entries.sort();
            for path in entries {
                out.push(copy(&path, system.as_deref()));
            }
        }
    }
    out
}

fn copy(path: &Path, system: Option<&Path>) -> T3Copy {
    let symlink = path
        .symlink_metadata()
        .is_ok_and(|meta| meta.file_type().is_symlink());
    let target = std::fs::read_link(path).ok();
    let system_copy = system
        .zip(path.file_name())
        .map(|(dir, name)| dir.join(name))
        .filter(|copy| copy.symlink_metadata().is_ok());
    let linked = symlink
        && system_copy.as_deref().is_some_and(|copy| {
            std::fs::canonicalize(path).ok() == std::fs::canonicalize(copy).ok()
        });
    T3Copy {
        path: path.to_path_buf(),
        symlink,
        target,
        system_copy,
        linked,
    }
}

/// Every way the installed harnesses differ.
fn drift(setups: &[HarnessSetup], inventory: &skills::Inventory) -> Vec<Drift> {
    let mut out = Vec::new();
    let compared: Vec<&HarnessSetup> = setups
        .iter()
        .filter(|s| s.installed && s.harness.agent().is_some())
        .collect();
    let portable: BTreeSet<&str> = inventory
        .skills
        .iter()
        .filter(|skill| !skill.builtin && skill.scope != skills::Scope::Plugin)
        .map(|skill| skill.display_name.as_str())
        .collect();
    let lists = |pick: &dyn Fn(&HarnessSetup) -> &Vec<String>| {
        let mut by_name: BTreeMap<String, Vec<Harness>> = BTreeMap::new();
        for setup in &compared {
            for name in pick(setup) {
                by_name.entry(name.clone()).or_default().push(setup.harness);
            }
        }
        by_name
            .into_iter()
            .map(|(name, has)| {
                let lacks = compared
                    .iter()
                    .map(|s| s.harness)
                    .filter(|h| !has.contains(h))
                    .collect();
                (name, has, lacks)
            })
            .filter(|(_, _, lacks): &(String, Vec<Harness>, Vec<Harness>)| !lacks.is_empty())
            .collect::<Vec<_>>()
    };
    for (subject, has, lacks) in lists(&|s| &s.mcp_servers) {
        out.push(Drift::McpMissing {
            subject,
            has,
            lacks,
        });
    }
    for (subject, has, lacks) in lists(&|s| &s.skills) {
        if portable.contains(subject.as_str()) {
            out.push(Drift::SkillMissing {
                subject,
                has,
                lacks,
            });
        }
    }
    out.extend(instruction_drift(setups));
    out
}

fn instruction_drift(setups: &[HarnessSetup]) -> Vec<Drift> {
    let mut out = Vec::new();
    for setup in setups.iter().filter(|s| s.installed) {
        match &setup.instructions {
            Some(file) if !file.exists => out.push(Drift::InstructionsMissing {
                harness: setup.harness,
                path: file.path.clone(),
            }),
            Some(file) if !file.shared => out.push(Drift::InstructionsNotShared {
                harness: setup.harness,
                path: file.path.clone(),
                resolves_to: file.resolves_to.clone(),
            }),
            _ => {}
        }
        for copy in setup.copies.iter().filter(|copy| !copy.linked) {
            out.push(Drift::T3CopyNotLinked {
                path: copy.path.clone(),
                system_copy: copy.system_copy.clone(),
            });
        }
    }
    out
}

/// The audit.
#[must_use]
pub fn audit(inputs: &Inputs<'_>, notes: Vec<Note>) -> AuditReport {
    let comms = running(inputs.proc_root);
    let setups: Vec<HarnessSetup> = Harness::ALL
        .into_iter()
        .map(|harness| setup(harness, inputs, &comms))
        .collect();
    let drift = drift(&setups, inputs.inventory);
    let skills: BTreeSet<&str> = inputs
        .inventory
        .skills
        .iter()
        .map(|skill| skill.display_name.as_str())
        .collect();
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    let totals = AuditTotals {
        harnesses: count(setups.len()),
        installed: count(setups.iter().filter(|s| s.installed).count()),
        mcp_servers: count(inputs.inventory.mcp.len()),
        skills: count(skills.len()),
        drift: count(drift.len()),
        always_on: setups
            .iter()
            .filter(|s| s.installed && s.harness.agent().is_some())
            .map(|s| s.always_on)
            .collect(),
    };
    AuditReport {
        schema: SCHEMA,
        generated_at: inputs.context.now,
        divisor: inputs.divisor,
        shared_instructions: shared_instructions(&inputs.context.home),
        totals,
        harnesses: setups,
        drift,
        notes,
    }
}

/// How many days old an event at `at` is at `now`.
#[must_use]
pub fn age_days(now: i64, at: i64) -> i64 {
    now.saturating_sub(at).checked_div(DAY).unwrap_or(0)
}
