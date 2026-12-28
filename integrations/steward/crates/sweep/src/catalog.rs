//! What sweep knows how to clean, and the maintenance tasks it can run: the
//! fixed tables Omarchy Cleaner keeps as `OC_MODULES` and `OC_TASKS`.

use reclaim::{Kind, Risk};
use serde::Serialize;

/// Who does the cleaning of a module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Runs {
    /// The person, through reclaim's removals.
    User,
    /// Root, through one of the fixed verbs in [`crate::root`].
    Root,
    /// The person, through a tool's own cleanup command.
    Command,
}

/// How a module's items are taken away.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    /// Each item is a folder that is emptied and kept: `Action::EmptyDir`.
    Contents,
    /// Each item is removed whole: `Action::Delete`.
    Delete,
    /// Each item goes to the Trash: `Action::Trash`.
    Trash,
    /// Each item goes to the Trash, one at a time and never preselected: the
    /// person's own files.
    Report,
    /// Each item is a root verb: `Action::Root`.
    Root,
    /// Each item is a command: `Action::Run`.
    Command,
}

/// One disk module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ModuleInfo {
    /// Cleaner's id: `user-cache`.
    pub id: &'static str,
    /// The scanner's name, which is also the `source` of its candidates:
    /// `sweep.user-cache`.
    pub scanner: &'static str,
    /// A short name.
    pub title: &'static str,
    /// One sentence on what it cleans.
    pub description: &'static str,
    /// Who cleans it.
    pub runs: Runs,
    /// Whether it is selected unless the person says otherwise.
    pub default: bool,
    /// How much is lost if cleaning it was a mistake.
    pub risk: Risk,
    /// How its items are taken away.
    pub mode: Mode,
    /// The reclaim kind of its candidates.
    pub kind: Kind,
}

impl ModuleInfo {
    /// Whether cleaning it needs root.
    #[must_use]
    pub fn requires_root(&self) -> bool {
        self.runs == Runs::Root
    }
}

const fn module(
    id: &'static str,
    scanner: &'static str,
    text: (&'static str, &'static str),
    how: (Runs, bool, Risk, Mode, Kind),
) -> ModuleInfo {
    ModuleInfo {
        id,
        scanner,
        title: text.0,
        description: text.1,
        runs: how.0,
        default: how.1,
        risk: how.2,
        mode: how.3,
        kind: how.4,
    }
}

/// Every disk module, in Cleaner's order.
pub const MODULES: [ModuleInfo; 13] = [
    module(
        "user-cache",
        "sweep.user-cache",
        (
            "User caches",
            "Application caches in ~/.cache (browsers, thumbnails, Electron apps, shaders). Rebuilt automatically.",
        ),
        (Runs::User, true, Risk::Low, Mode::Contents, Kind::Cache),
    ),
    module(
        "dev-cache",
        "sweep.dev-cache",
        (
            "Developer caches",
            "Package-manager caches: npm, pnpm, yarn, bun, pip, uv, Go, Cargo, Gradle, Composer, Deno. Downloaded again on the next build.",
        ),
        (Runs::User, false, Risk::Low, Mode::Contents, Kind::DevCache),
    ),
    module(
        "aur-cache",
        "sweep.aur-cache",
        (
            "AUR build cache",
            "Clone and build folders left by yay and paru.",
        ),
        (Runs::User, true, Risk::Low, Mode::Contents, Kind::DevCache),
    ),
    module(
        "downloaded-assets",
        "sweep.downloaded-assets",
        (
            "Downloaded models and browsers",
            "Large assets tools can download again: Hugging Face models, Playwright, Puppeteer and Cypress browsers, Electron binaries, LM Studio.",
        ),
        (Runs::User, false, Risk::Medium, Mode::Contents, Kind::Asset),
    ),
    module(
        "trash",
        "sweep.trash",
        (
            "Trash bins",
            "Your Trash, and the trash folders on mounted drives.",
        ),
        (Runs::User, true, Risk::Low, Mode::Contents, Kind::Trash),
    ),
    module(
        "pacman-cache",
        "sweep.pacman-cache",
        (
            "Package cache",
            "Old package versions in /var/cache/pacman/pkg: keeps the last versions, removes those of packages no longer installed.",
        ),
        (Runs::Root, true, Risk::Low, Mode::Root, Kind::System),
    ),
    module(
        "journal",
        "sweep.journal",
        (
            "System logs",
            "systemd journal archives beyond the size limit.",
        ),
        (Runs::Root, true, Risk::Low, Mode::Root, Kind::System),
    ),
    module(
        "coredumps",
        "sweep.coredumps",
        ("Crash reports", "Core dumps kept by systemd-coredump."),
        (Runs::Root, true, Risk::Low, Mode::Root, Kind::System),
    ),
    module(
        "orphans",
        "sweep.orphans",
        (
            "Orphan packages",
            "Packages installed as dependencies that nothing requires any more.",
        ),
        (Runs::Root, false, Risk::Medium, Mode::Root, Kind::Orphans),
    ),
    module(
        "snapper",
        "sweep.snapper",
        (
            "Old snapshots",
            "Btrfs snapshots past snapper's own retention rule (snapper cleanup number).",
        ),
        (Runs::Root, false, Risk::Medium, Mode::Root, Kind::System),
    ),
    module(
        "docker",
        "sweep.docker",
        (
            "Docker leftovers",
            "Stopped containers, unused networks, dangling images and build cache. Volumes are never touched.",
        ),
        (
            Runs::Command,
            false,
            Risk::Medium,
            Mode::Command,
            Kind::Container,
        ),
    ),
    module(
        "broken-entries",
        "sweep.broken-entries",
        (
            "Broken launchers",
            "App launchers and autostart entries whose program no longer exists (moved to the Trash).",
        ),
        (Runs::User, false, Risk::Low, Mode::Trash, Kind::BrokenEntry),
    ),
    module(
        "large-files",
        "sweep.large-files",
        (
            "Large files",
            "Files over the size threshold in your home folders. Review only: each goes to the Trash on its own.",
        ),
        (Runs::User, false, Risk::High, Mode::Report, Kind::File),
    ),
];

/// The ids of the modules selected unless the person says otherwise.
#[must_use]
pub fn defaults() -> &'static [&'static str] {
    &[
        "user-cache",
        "aur-cache",
        "trash",
        "pacman-cache",
        "journal",
        "coredumps",
    ]
}

/// The module with this id or scanner name.
#[must_use]
pub fn module_info(id: &str) -> Option<&'static ModuleInfo> {
    MODULES
        .iter()
        .find(|module| module.id == id || module.scanner == id)
}

/// One maintenance task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct TaskInfo {
    /// Cleaner's id, which for a root task is also its root verb.
    pub id: &'static str,
    /// A short name.
    pub title: &'static str,
    /// The shorter name the panel's buttons use.
    pub button: &'static str,
    /// One sentence on what it does.
    pub description: &'static str,
    /// Whether it runs as root, through [`crate::root`].
    pub root: bool,
}

/// Every maintenance task, in Cleaner's order.
pub const TASKS: [TaskInfo; 6] = [
    TaskInfo {
        id: "font-cache",
        title: "Rebuild font cache",
        button: "Font cache",
        description: "Regenerates the fontconfig cache (fc-cache -f).",
        root: false,
    },
    TaskInfo {
        id: "desktop-db",
        title: "Refresh launcher database",
        button: "Launchers",
        description: "Rebuilds the MIME and launcher cache for your own apps.",
        root: false,
    },
    TaskInfo {
        id: "dns-flush",
        title: "Flush DNS cache",
        button: "DNS cache",
        description: "Clears systemd-resolved's DNS cache.",
        root: true,
    },
    TaskInfo {
        id: "trim",
        title: "Trim SSDs",
        button: "Trim SSD",
        description: "Tells SSDs which blocks are free (fstrim on every mounted filesystem).",
        root: true,
    },
    TaskInfo {
        id: "locate-db",
        title: "Update file search index",
        button: "Search index",
        description: "Rebuilds the plocate database file search uses.",
        root: true,
    },
    TaskInfo {
        id: "drop-caches",
        title: "Drop file cache",
        button: "Drop file cache",
        description: "Empties the kernel's file cache. Rarely useful: Linux frees it on demand, and the system is slower until it fills again.",
        root: true,
    },
];

/// The task with this id.
#[must_use]
pub fn task_info(id: &str) -> Option<&'static TaskInfo> {
    TASKS.iter().find(|task| task.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_are_the_modules_marked_default() {
        let marked: Vec<&str> = MODULES
            .iter()
            .filter(|module| module.default)
            .map(|module| module.id)
            .collect();
        assert_eq!(marked, defaults());
    }

    #[test]
    fn every_scanner_is_named_after_its_module() {
        for module in MODULES {
            assert_eq!(module.scanner, format!("sweep.{}", module.id));
            assert_eq!(module_info(module.id), Some(&module));
            assert_eq!(module_info(module.scanner), Some(&module));
            assert_eq!(module.requires_root(), module.mode == Mode::Root);
        }
        assert!(module_info("nothing").is_none());
        assert!(task_info("trim").is_some_and(|task| task.root));
    }
}
