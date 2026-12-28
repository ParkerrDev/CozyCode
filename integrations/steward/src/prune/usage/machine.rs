//! What the suggesters read about the machine, read once per scan and
//! shared between them: pacman's database, steward's record, what is
//! running, Omarchy's protected packages and the mounts.

use super::pacman::Pacman;
use crate::store::{AppUsage, Reader};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The most processes looked at.
const MAX_PROCESSES: usize = 65_536;

/// Where the suggesters read from. Tests point these at a temporary folder.
#[derive(Clone, Debug)]
pub struct Sources {
    /// pacman's local database.
    pub pacman_local: PathBuf,
    /// steward's own database, opened read-only.
    pub steward_db: PathBuf,
    /// Where processes are listed.
    pub proc_root: PathBuf,
    /// Omarchy's install lists, whose packages are never offered.
    pub omarchy_lists: PathBuf,
    /// Folders of system desktop entries.
    pub system_applications: Vec<PathBuf>,
    /// Folders of Flatpak's exported desktop entries, with `true` for the
    /// person's own installation and `false` for the system's.
    pub flatpak_applications: Vec<(PathBuf, bool)>,
    /// Where Flatpak keeps each installation's apps, in the same order.
    pub flatpak_apps: Vec<PathBuf>,
    /// The folders programs are looked for in.
    pub path_dirs: Vec<PathBuf>,
}

impl Sources {
    /// This machine's, for a person whose data folder is `data_home`.
    #[must_use]
    pub fn system(data_home: &Path, steward_db: &Path) -> Self {
        let path = std::env::var_os("PATH").unwrap_or_default();
        Self {
            pacman_local: PathBuf::from("/var/lib/pacman/local"),
            steward_db: steward_db.to_path_buf(),
            proc_root: PathBuf::from("/proc"),
            omarchy_lists: PathBuf::from(sweep::root::OMARCHY_PACKAGE_LISTS),
            system_applications: vec![
                PathBuf::from("/usr/share/applications"),
                PathBuf::from("/usr/local/share/applications"),
            ],
            flatpak_applications: vec![
                (data_home.join("flatpak/exports/share/applications"), true),
                (
                    PathBuf::from("/var/lib/flatpak/exports/share/applications"),
                    false,
                ),
            ],
            flatpak_apps: vec![
                data_home.join("flatpak/app"),
                PathBuf::from("/var/lib/flatpak/app"),
            ],
            path_dirs: std::env::split_paths(&path)
                .filter(|dir| dir.is_absolute())
                .take(64)
                .chain([PathBuf::from("/usr/bin")])
                .collect(),
        }
    }
}

/// steward's record: each app's usage, and the first day of all.
#[derive(Clone, Debug, Default)]
pub struct Record {
    /// By the app's key (see [`app_key`]).
    pub apps: BTreeMap<String, AppUsage>,
    /// The first day anything was recorded, as seconds since the epoch.
    pub first: Option<i64>,
    /// Why there is no record, when there is none.
    pub missing: Option<String>,
}

/// The key a window class or desktop entry is matched by: lower case, and a
/// web app's class (`chrome-x.com__-Default`, `brave-x.com__-Default`) taken
/// down to its site, so either browser's window counts for the entry.
#[must_use]
pub fn app_key(class: &str) -> String {
    let lower = class.trim().to_lowercase();
    for browser in ["chrome-", "brave-", "chromium-", "msedge-"] {
        if let Some(rest) = lower.strip_prefix(browser)
            && let Some(site) = rest.strip_suffix("-default")
            && site.contains("__")
        {
            return format!("web:{site}");
        }
    }
    lower
}

/// The machine, read lazily and once.
#[derive(Debug)]
pub struct Machine {
    pub sources: Sources,
    pacman: OnceLock<Result<Pacman, String>>,
    record: OnceLock<Record>,
    running: OnceLock<Running>,
    protected: OnceLock<sweep::root::Protected>,
    mountinfo: OnceLock<String>,
}

/// What is running now: each process's program path and name.
#[derive(Clone, Debug, Default)]
pub struct Running {
    pub programs: BTreeSet<PathBuf>,
    pub names: BTreeSet<String>,
}

impl Running {
    /// Whether `program` (a path) or a program of its name is running.
    #[must_use]
    pub fn has(&self, program: &Path) -> bool {
        self.programs.contains(program)
            || program
                .file_name()
                .is_some_and(|name| self.names.contains(&*name.to_string_lossy()))
    }
}

impl Machine {
    /// Nothing read yet.
    #[must_use]
    pub fn new(sources: Sources) -> Self {
        Self {
            sources,
            pacman: OnceLock::new(),
            record: OnceLock::new(),
            running: OnceLock::new(),
            protected: OnceLock::new(),
            mountinfo: OnceLock::new(),
        }
    }

    /// pacman's database, or why it could not be read.
    ///
    /// # Errors
    ///
    /// When the database folder cannot be read.
    pub fn pacman(&self) -> Result<&Pacman, &str> {
        self.pacman
            .get_or_init(|| {
                Pacman::load(&self.sources.pacman_local).map_err(|why| {
                    format!(
                        "{} could not be read: {why}",
                        self.sources.pacman_local.display()
                    )
                })
            })
            .as_ref()
            .map_err(String::as_str)
    }

    /// steward's record of which apps were in front.
    pub fn record(&self) -> &Record {
        self.record
            .get_or_init(|| read_record(&self.sources.steward_db))
    }

    /// What is running now.
    pub fn running(&self) -> &Running {
        self.running
            .get_or_init(|| read_running(&self.sources.proc_root))
    }

    /// The packages that are never offered.
    pub fn protected(&self) -> &sweep::root::Protected {
        self.protected
            .get_or_init(|| sweep::root::Protected::load(&self.sources.omarchy_lists))
    }

    /// This process's `mountinfo`.
    pub fn mountinfo(&self) -> &str {
        self.mountinfo.get_or_init(|| {
            super::read_small(&self.sources.proc_root.join("self/mountinfo"), 1 << 20)
                .unwrap_or_default()
        })
    }

    /// Where `program` is, when it is a plain name, on the program folders.
    #[must_use]
    pub fn find_program(&self, program: &str) -> Option<PathBuf> {
        if program.contains('/') {
            let path = PathBuf::from(program);
            return path.is_absolute().then_some(path);
        }
        sweep::host::find_in(&self.sources.path_dirs, program)
    }
}

fn read_record(path: &Path) -> Record {
    let reader = match Reader::open(path) {
        Ok(reader) => reader,
        Err(why) => {
            return Record {
                missing: Some(why.to_string()),
                ..Record::default()
            };
        }
    };
    let calendar = crate::time::Calendar::system();
    let usage = match reader.usage_by_app() {
        Ok(usage) => usage,
        Err(why) => {
            return Record {
                missing: Some(why.to_string()),
                ..Record::default()
            };
        }
    };
    let first = usage
        .iter()
        .map(|app| app.first_day)
        .min()
        .map(|day| calendar.start_of(day) / 1_000);
    let mut apps: BTreeMap<String, AppUsage> = BTreeMap::new();
    for app in usage {
        let key = app_key(&app.app);
        let merged = match apps.remove(&key) {
            Some(known) => AppUsage {
                app: known.app,
                first_day: known.first_day.min(app.first_day),
                last_day: known.last_day.max(app.last_day),
                millis: known.millis.saturating_add(app.millis),
            },
            None => app,
        };
        apps.insert(key, merged);
    }
    Record {
        apps,
        first,
        missing: None,
    }
}

fn read_running(proc_root: &Path) -> Running {
    let mut running = Running::default();
    let Ok(entries) = std::fs::read_dir(proc_root) else {
        return running;
    };
    for entry in entries.flatten().take(MAX_PROCESSES) {
        let name = entry.file_name();
        if !name.to_string_lossy().bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let dir = entry.path();
        if let Ok(program) = std::fs::read_link(dir.join("exe")) {
            running.programs.insert(program);
        }
        if let Ok(comm) = super::read_small(&dir.join("comm"), 256) {
            running.names.insert(comm.trim().to_owned());
        }
        if let Ok(cmdline) = super::read_small(&dir.join("cmdline"), 4096)
            && let Some(first) = cmdline.split('\0').next()
            && let Some(base) = Path::new(first).file_name()
        {
            running.names.insert(base.to_string_lossy().into_owned());
        }
    }
    running
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_web_apps_class_from_either_browser_is_one_key() {
        assert_eq!(app_key("chrome-x.com__-Default"), "web:x.com__");
        assert_eq!(app_key("brave-x.com__-Default"), "web:x.com__");
        assert_eq!(app_key("Brave-browser"), "brave-browser");
        assert_eq!(app_key("steam_app_264710"), "steam_app_264710");
    }

    #[test]
    fn running_programs_are_known_by_path_and_by_name() {
        let mut running = Running::default();
        running.names.insert("mpv".into());
        running.programs.insert(PathBuf::from("/opt/x/bin/y"));
        assert!(running.has(Path::new("/usr/bin/mpv")));
        assert!(running.has(Path::new("/opt/x/bin/y")));
        assert!(!running.has(Path::new("/usr/bin/vlc")));
    }
}
