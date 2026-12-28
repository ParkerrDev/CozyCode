//! The modules only root can clean (the package cache, the journal, crash
//! dumps, orphans, snapshots) and Docker, which cleans itself. Their scans
//! only ask: each item carries the root verb or the command that would
//! clean it.

use crate::config::SweepConfig;
use crate::host::{Host, PROBE_TIMEOUT, Ran, System};
use crate::parse;
use crate::root::{Protected, valid_package_name};
use crate::scanner::Draft;
use reclaim::{Action, Confidence, Evidence, Item};
use std::os::unix::fs::MetadataExt;

fn root_item(key: &str, label: String, bytes: u64, verb: &str, args: Vec<String>) -> Item {
    Item {
        key: key.to_owned(),
        label,
        bytes,
        modified: None,
        action: Action::Root {
            verb: verb.to_owned(),
            args,
        },
    }
}

/// What a read-only command printed, or a note on why it printed nothing.
fn ask(host: &dyn Host, argv: &[&str], draft: &mut Draft) -> Option<Ran> {
    match host.run(argv, PROBE_TIMEOUT) {
        Ok(ran) => Some(ran),
        Err(error) => {
            draft.notes.push(format!("{}: {error}", argv.join(" ")));
            None
        }
    }
}

/// Old package versions past the ones kept, and packages no longer
/// installed, from two paccache dry runs.
pub(crate) fn pacman_cache(system: &System, config: &SweepConfig, draft: &mut Draft) {
    let host = system.host.as_ref();
    let keep = config.pacman_keep.to_string();
    let old = ask(host, &["paccache", "-d", "-k", &keep], draft)
        .map_or(0, |out| parse::paccache_saved(&out.stdout));
    let gone = ask(host, &["paccache", "-d", "-uk0"], draft)
        .map_or(0, |out| parse::paccache_saved(&out.stdout));
    let bytes = old.saturating_add(gone);
    if bytes == 0 {
        return;
    }
    draft.evidence.push(Evidence::fact(format!(
        "{} in old versions past the last {keep} of each package",
        human(old)
    )));
    draft.evidence.push(Evidence::fact(format!(
        "{} in packages that are no longer installed",
        human(gone)
    )));
    draft.items.push(root_item(
        "pacman-cache",
        format!("Old versions (keeping the last {keep}) and packages no longer installed"),
        bytes,
        "pacman-cache",
        vec![keep],
    ));
}

/// The journal past its size limit.
pub(crate) fn journal(system: &System, config: &SweepConfig, draft: &mut Draft) {
    let Some(out) = ask(system.host.as_ref(), &["journalctl", "--disk-usage"], draft) else {
        return;
    };
    let usage = parse::journal_usage(&out.stdout);
    let limit = u64::from(config.journal_max_mb).saturating_mul(1024 * 1024);
    let bytes = usage.saturating_sub(limit);
    if bytes == 0 {
        return;
    }
    draft.evidence.push(Evidence::fact(format!(
        "The journal takes {}, and the limit is {}",
        human(usage),
        human(limit)
    )));
    draft.items.push(root_item(
        "journal:vacuum",
        format!("Journal archives above {}", human(limit)),
        bytes,
        "journal",
        vec![config.journal_max_mb.to_string()],
    ));
}

/// Crash dumps kept by systemd-coredump.
pub(crate) fn coredumps(system: &System, draft: &mut Draft) {
    let Ok(entries) = std::fs::read_dir(&system.coredump_dir) else {
        return;
    };
    let (mut count, mut bytes, mut newest) = (0_u64, 0_u64, None::<i64>);
    for entry in entries.take(100_000).flatten() {
        if !entry.file_name().to_string_lossy().starts_with("core.") {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_file() {
            count = count.saturating_add(1);
            bytes = bytes.saturating_add(meta.len());
            newest = Some(newest.map_or(meta.mtime(), |seen| seen.max(meta.mtime())));
        }
    }
    if count == 0 {
        return;
    }
    if let Some(at) = newest {
        draft
            .evidence
            .push(Evidence::at("The newest crash dump was written", at));
    }
    let mut item = root_item(
        "coredumps:all",
        format!("{count} crash dump(s)"),
        bytes,
        "coredumps",
        Vec::new(),
    );
    item.modified = newest;
    draft.items.push(item);
}

/// Packages installed as dependencies that nothing needs, each removed on
/// its own through `remove-packages`, so the person can keep any of them.
/// Protected packages are refused here already.
pub(crate) fn orphans(system: &System, draft: &mut Draft) {
    let host = system.host.as_ref();
    let Some(out) = ask(host, &["pacman", "-Qdtq"], draft) else {
        return;
    };
    let protected = Protected::load(&system.package_lists);
    let mut names = Vec::new();
    for name in out
        .stdout
        .lines()
        .take(crate::root::MAX_PACKAGES)
        .map(str::trim)
    {
        if !valid_package_name(name) {
            continue;
        }
        if protected.contains(name) {
            draft.refused.push(reclaim::Refused {
                what: name.to_owned(),
                why: "the system or Omarchy needs it, so it is never removed".into(),
            });
            continue;
        }
        names.push(name);
    }
    if names.is_empty() {
        return;
    }
    let mut argv = vec!["pacman", "-Qi"];
    argv.extend(names.iter().copied());
    let sizes =
        ask(host, &argv, draft).map_or_else(Vec::new, |out| parse::pacman_sizes(&out.stdout));
    for name in names {
        let bytes = sizes
            .iter()
            .find(|(sized, _)| sized == name)
            .map_or(0, |(_, bytes)| *bytes);
        draft.items.push(root_item(
            &format!("pkg:{name}"),
            name.to_owned(),
            bytes,
            "remove-packages",
            vec![name.to_owned()],
        ));
    }
    draft.evidence.push(Evidence::fact(
        "Installed as dependencies, and no installed package requires them (pacman -Qdt)",
    ));
}

/// Snapshots past snapper's `number` rule. Listing them usually needs root;
/// when it cannot, one item stands for the cleanup, size unknown.
pub(crate) fn snapper(system: &System, draft: &mut Draft) {
    let listed = system
        .host
        .run(
            &["snapper", "--jsonout", "-c", "root", "list"],
            PROBE_TIMEOUT,
        )
        .ok()
        .filter(|ran| ran.success)
        .and_then(|ran| serde_json::from_str::<serde_json::Value>(&ran.stdout).ok())
        .and_then(|json| {
            json.get("root")
                .and_then(serde_json::Value::as_array)
                .cloned()
        });
    let label = if let Some(snapshots) = listed {
        let count = snapshots
            .iter()
            .take(100_000)
            .filter(|snapshot| {
                snapshot.get("cleanup").and_then(serde_json::Value::as_str) == Some("number")
            })
            .count();
        if count == 0 {
            return;
        }
        format!("{count} snapshot(s) managed by the number cleanup rule")
    } else {
        draft.confidence = Some(Confidence::Low);
        "Apply snapper's retention rules (size unknown until cleaned)".to_owned()
    };
    draft
        .items
        .push(root_item("snapper:root", label, 0, "snapper", Vec::new()));
}

/// Whether Docker is installed and its daemon answers.
///
/// # Errors
/// Why not.
pub(crate) fn docker_available(host: &dyn Host) -> Result<(), String> {
    if host.find("docker").is_none() {
        return Err("docker is not installed".into());
    }
    match host.run(&["docker", "info"], PROBE_TIMEOUT) {
        Ok(ran) if ran.success => Ok(()),
        _ => Err(
            "the docker daemon is not reachable (not running, or you are not in the docker group)"
                .into(),
        ),
    }
}

/// What Docker can reclaim, by type, each with its own prune command.
/// Volumes are never touched.
pub(crate) fn docker(system: &System, draft: &mut Draft) {
    let argv = [
        "docker",
        "system",
        "df",
        "--format",
        "{{.Type}}\t{{.Reclaimable}}",
    ];
    let Some(out) = ask(system.host.as_ref(), &argv, draft) else {
        return;
    };
    for (kind, bytes) in parse::docker_reclaimable(&out.stdout) {
        let prune = match kind.as_str() {
            "Images" => "image",
            "Containers" => "container",
            "Build Cache" => "builder",
            _ => {
                draft
                    .notes
                    .push(format!("Docker reports {kind}, which sweep does not clean"));
                continue;
            }
        };
        draft.items.push(Item {
            key: format!("docker:{}", kind.replace(' ', "-")),
            label: kind.clone(),
            bytes,
            modified: None,
            action: Action::Run {
                argv: ["docker", prune, "prune", "--force"]
                    .iter()
                    .map(|word| (*word).to_owned())
                    .collect(),
            },
        });
    }
    draft.evidence.push(Evidence::fact(
        "Docker's own count of what it can reclaim (docker system df); dangling images only, never volumes",
    ));
}

/// A size in binary units, one decimal: `1.5 GiB`.
#[must_use]
pub fn human(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut unit = 0_usize;
    let mut whole = bytes;
    let mut tenths = 0_u64;
    for _ in 0..UNITS.len().saturating_sub(1) {
        if whole < 1024 {
            break;
        }
        tenths = (whole % 1024).saturating_mul(10) / 1024;
        whole /= 1024;
        unit = unit.saturating_add(1);
    }
    let name = UNITS.get(unit).copied().unwrap_or("B");
    if unit == 0 {
        format!("{whole} {name}")
    } else {
        format!("{whole}.{tenths} {name}")
    }
}
