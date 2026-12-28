//! Each disk module as a [`reclaim::Scanner`] named `sweep.<id>`, the extra
//! never-touched rules Cleaner keeps for caches, and a whole scan the way the
//! panel shows it.

use crate::catalog::{MODULES, Mode, ModuleInfo, defaults};
use crate::config::SweepConfig;
use crate::host::System;
use reclaim::{Action, Candidate, Confidence, Context, Evidence, Findings, Guard, Item, Refused};
use serde::Serialize;
use std::path::Path;
use std::sync::Arc;

/// Names inside the cache folder that are never touched: the running shell's
/// and Omarchy's own.
pub const PROTECTED_CACHE_NAMES: [&str; 2] = ["omarchy", "quickshell"];
/// Endings of cache entries somebody kept on purpose.
pub const PROTECTED_CACHE_ENDINGS: [&str; 4] = [".bak", ".backup", ".orig", ".old"];

/// Whether an entry of the cache folder is never touched.
#[must_use]
pub fn protected_cache_name(name: &str) -> bool {
    PROTECTED_CACHE_NAMES.contains(&name)
        || PROTECTED_CACHE_ENDINGS
            .iter()
            .any(|ending| name.ends_with(ending))
}

/// The guard with Cleaner's own rules added: `~/.cache/omarchy` and
/// `~/.cache/quickshell` are never entered, and nothing under the cache
/// folder named `*.bak`, `*.backup`, `*.orig` or `*.old` is taken. The
/// integrator applies this to the guard it removes with.
#[must_use]
pub fn protect(guard: Guard, cache_home: &Path) -> Guard {
    let mut guard = guard;
    for name in PROTECTED_CACHE_NAMES {
        guard = guard.with_sanctuary(&cache_home.join(name));
    }
    let folder = cache_home.to_string_lossy();
    if !folder.contains(['*', '?']) {
        for ending in PROTECTED_CACHE_ENDINGS {
            guard = guard.with_ignored(&format!("{folder}/*{ending}"));
        }
    }
    guard
}

/// One disk module, as a scanner.
#[derive(Debug, Clone)]
pub struct ModuleScanner {
    module: &'static ModuleInfo,
    config: SweepConfig,
    system: Arc<System>,
}

/// A scanner for every module, in Cleaner's order.
#[must_use]
pub fn scanners(config: SweepConfig, system: &Arc<System>) -> Vec<ModuleScanner> {
    MODULES
        .iter()
        .map(|module| ModuleScanner {
            module,
            config: config.clamped(),
            system: Arc::clone(system),
        })
        .collect()
}

impl ModuleScanner {
    /// The scanner for the module with this id or scanner name.
    #[must_use]
    pub fn new(id: &str, config: SweepConfig, system: &Arc<System>) -> Option<Self> {
        crate::catalog::module_info(id).map(|module| Self {
            module,
            config: config.clamped(),
            system: Arc::clone(system),
        })
    }

    /// The module it scans.
    #[must_use]
    pub fn module(&self) -> &'static ModuleInfo {
        self.module
    }

    /// Whether the module can run here, and why not when it cannot.
    ///
    /// # Errors
    /// The reason, such as "paccache not found (install pacman-contrib)".
    pub fn availability(&self) -> Result<(), String> {
        let host = &self.system.host;
        let needs =
            |program: &str, why: &str| host.find(program).map(|_| ()).ok_or_else(|| why.to_owned());
        match self.module.id {
            "aur-cache" if host.find("yay").is_none() && host.find("paru").is_none() => {
                Err("no AUR helper (yay or paru) installed".into())
            }
            "pacman-cache" => needs("paccache", "paccache not found (install pacman-contrib)"),
            "journal" => needs("journalctl", "journalctl not found"),
            "orphans" => needs("pacman", "pacman not found"),
            "snapper" => needs("snapper", "snapper is not installed"),
            "docker" => crate::machine::docker_available(host.as_ref()),
            _ => Ok(()),
        }
    }

    /// Scans a module known to be available.
    fn scan_available(&self, context: &Context) -> Findings {
        let system = self.system.as_ref();
        let mut draft = Draft::default();
        match self.module.id {
            "user-cache" => crate::disk::user_cache(context, &mut draft),
            "dev-cache" => crate::disk::dev_cache(context, &mut draft),
            "aur-cache" => crate::disk::aur_cache(context, &mut draft),
            "downloaded-assets" => crate::disk::downloaded_assets(context, &mut draft),
            "trash" => crate::disk::trash(context, system, &mut draft),
            "broken-entries" => crate::disk::broken_entries(context, system, &mut draft),
            "large-files" => crate::disk::large_files(context, &self.config, &mut draft),
            "pacman-cache" => crate::machine::pacman_cache(system, &self.config, &mut draft),
            "journal" => crate::machine::journal(system, &self.config, &mut draft),
            "coredumps" => crate::machine::coredumps(system, &mut draft),
            "orphans" => crate::machine::orphans(system, &mut draft),
            "snapper" => crate::machine::snapper(system, &mut draft),
            _ => crate::machine::docker(system, &mut draft),
        }
        draft.finish(self.module)
    }
}

impl reclaim::Scanner for ModuleScanner {
    fn name(&self) -> &'static str {
        self.module.scanner
    }

    fn scan(&self, context: &Context) -> Findings {
        match self.availability() {
            Ok(()) => self.scan_available(context),
            Err(reason) => Findings {
                notes: vec![format!("{}: {reason}", self.module.title)],
                ..Findings::default()
            },
        }
    }
}

/// What a module's scan has gathered before it becomes its one candidate.
#[derive(Debug, Default)]
pub(crate) struct Draft {
    pub items: Vec<Item>,
    pub evidence: Vec<Evidence>,
    pub refused: Vec<Refused>,
    pub notes: Vec<String>,
    /// Lowered by a module that is less sure than usual.
    pub confidence: Option<Confidence>,
}

impl Draft {
    pub fn refuse(&mut self, what: &Path, why: impl Into<String>) {
        self.refused.push(Refused {
            what: what.display().to_string(),
            why: why.into(),
        });
    }

    /// Offers a folder or file, measured, under the module's mode: when the
    /// guard allows it and it holds anything.
    pub fn offer_path(&mut self, context: &Context, path: &Path, label: &str, mode: Mode) {
        if let Err(refusal) = context.guard.allows_name(path) {
            self.refuse(path, refusal.to_string());
            return;
        }
        let measure = match reclaim::size::measure(path) {
            Ok(measure) => measure,
            Err(error) => {
                self.notes
                    .push(format!("{} could not be measured: {error}", path.display()));
                return;
            }
        };
        if measure.bytes == 0 {
            return;
        }
        if measure.truncated {
            self.notes.push(format!(
                "{} is too large to measure whole; its size is a floor",
                path.display()
            ));
        }
        // Emptying a folder leaves what is protected inside it standing, so
        // only a whole-item removal is worth a word.
        if mode != Mode::Contents && context.guard.shelters(path) {
            self.notes.push(format!(
                "{} holds something that is never touched; it stays when the rest goes",
                path.display()
            ));
        }
        let path = path.to_path_buf();
        let (action, modified) = match mode {
            Mode::Delete => (Action::Delete { path: path.clone() }, None),
            Mode::Trash | Mode::Report => (
                Action::Trash { path: path.clone() },
                Some(measure.newest_change),
            ),
            _ => (Action::EmptyDir { path: path.clone() }, None),
        };
        self.items.push(Item {
            key: path.display().to_string(),
            label: label.to_owned(),
            bytes: measure.bytes,
            modified,
            action,
        });
    }

    /// The findings: one candidate, `sweep.<id>:all`, when anything was
    /// offered, with its items largest first.
    pub fn finish(mut self, module: &ModuleInfo) -> Findings {
        let mut candidates = Vec::new();
        if !self.items.is_empty() {
            self.items
                .sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.key.cmp(&b.key)));
            let bytes = self
                .items
                .iter()
                .fold(0_u64, |sum, item| sum.saturating_add(item.bytes));
            let mut evidence = vec![Evidence::fact(module.description)];
            evidence.append(&mut self.evidence);
            candidates.push(Candidate {
                id: format!("{}:all", module.scanner),
                source: module.scanner.to_owned(),
                kind: module.kind,
                title: module.title.to_owned(),
                detail: module.description.to_owned(),
                bytes,
                risk: module.risk,
                confidence: self.confidence.unwrap_or(default_confidence(module)),
                evidence,
                items: self.items,
            });
        }
        Findings {
            candidates,
            refused: self.refused,
            notes: self.notes,
        }
    }
}

fn default_confidence(module: &ModuleInfo) -> Confidence {
    match module.risk {
        reclaim::Risk::Low => Confidence::High,
        reclaim::Risk::Medium => Confidence::Medium,
        reclaim::Risk::High => Confidence::Low,
    }
}

/// One module's part of a whole scan: what the panel shows in its row.
#[derive(Debug, Clone, Serialize)]
pub struct ModuleScan {
    /// The module.
    #[serde(flatten)]
    pub module: &'static ModuleInfo,
    /// Whether cleaning it needs root.
    pub requires_root: bool,
    /// Whether it could run here.
    pub available: bool,
    /// Why not, when it could not.
    pub reason: String,
    /// Whether it is in the selection.
    pub selected: bool,
    /// Bytes it would free, every item together.
    pub bytes: u64,
    /// How many items it found.
    pub count: usize,
    /// What its scanner found.
    pub findings: Findings,
}

/// A whole scan, Cleaner's `scan --json` without its envelope.
#[derive(Debug, Clone, Serialize)]
pub struct SweepScan {
    /// Bytes every available module would free.
    pub total_bytes: u64,
    /// Bytes the selected modules would free.
    pub selected_bytes: u64,
    /// Each module, in Cleaner's order.
    pub modules: Vec<ModuleScan>,
}

/// Runs each scanner and gathers what the panel shows. `selection` names the
/// modules that are selected; `None` means the defaults.
#[must_use]
pub fn scan_modules(
    context: &Context,
    scanners: &[ModuleScanner],
    selection: Option<&[String]>,
) -> SweepScan {
    let selected = |id: &str| match selection {
        Some(ids) => ids.iter().any(|known| known == id),
        None => defaults().contains(&id),
    };
    let modules: Vec<ModuleScan> = scanners
        .iter()
        .map(|scanner| {
            let module = scanner.module();
            let (available, reason, findings) = match scanner.availability() {
                Ok(()) => (true, String::new(), scanner.scan_available(context)),
                Err(reason) => (false, reason, Findings::default()),
            };
            let items = findings.candidates.iter().flat_map(|c| &c.items);
            ModuleScan {
                module,
                requires_root: module.requires_root(),
                available,
                reason,
                selected: selected(module.id),
                bytes: items
                    .clone()
                    .fold(0_u64, |sum, item| sum.saturating_add(item.bytes)),
                count: items.count(),
                findings,
            }
        })
        .collect();
    let total = |only_selected: bool| {
        modules
            .iter()
            .filter(|module| module.available && (module.selected || !only_selected))
            .fold(0_u64, |sum, module| sum.saturating_add(module.bytes))
    };
    SweepScan {
        total_bytes: total(false),
        selected_bytes: total(true),
        modules,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleaners_cache_rules_are_added_to_the_guard() {
        let home = Path::new("/home/me");
        let cache = home.join(".cache");
        let guard = protect(Guard::new(home).unwrap(), &cache);
        assert!(guard.allows_name(&cache.join("chromium")).is_ok());
        for kept in [
            "omarchy/x",
            "quickshell",
            "thing.bak",
            "app/inner.orig",
            "x.old",
        ] {
            assert!(guard.allows_name(&cache.join(kept)).is_err(), "{kept}");
        }
        assert!(protected_cache_name("a.backup"));
        assert!(protected_cache_name(".old"));
        assert!(!protected_cache_name("chromium"));
    }
}
