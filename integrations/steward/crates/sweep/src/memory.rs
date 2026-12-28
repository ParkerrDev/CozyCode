//! The memory view: RAM and swap, the person's apps by real memory use (PSS,
//! where shared pages are split between the processes sharing them) grouped
//! by their systemd unit, and the processes that are stuck. Quitting an app
//! signals its whole unit through `systemctl --user kill`, after checking it
//! again in a fresh listing.
//!
//! Only the person's own processes are read, which is also exactly the set
//! they may signal.

use crate::host::{Host, PROBE_TIMEOUT, RealHost};
use serde::Serialize;
use std::collections::BTreeMap;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// Session components that are never offered for quitting, compared without
/// case against an app's name and its main process.
pub const PROTECTED_PROCESSES: [&str; 26] = [
    "hyprland",
    "quickshell",
    "qs",
    "omarchy-shell",
    "uwsm",
    "waybar",
    "mako",
    "walker",
    "elephant",
    "hypridle",
    "hyprsunset",
    "hyprpaper",
    "swaybg",
    "swayosd-server",
    "fcitx5",
    "systemd",
    "dbus-broker",
    "pipewire",
    "wireplumber",
    "pipewire-pulse",
    "xdg-desktop-portal",
    "xdg-desktop-portal-hyprland",
    "steward",
    "hyprlock",
    "xdg-desktop-portal-gtk",
    "polkit-gnome-authentication-agent-1",
];

/// Launchers that name a unit without being the app.
const LAUNCHERS: [&str; 7] = [
    "gtk-launch",
    "xdg-terminal-exec",
    "uwsm-app",
    "app2unit",
    "launch",
    "exec",
    "run",
];

/// The most processes read.
const MAX_PROCESSES: usize = 65_536;
/// The most bytes read of one file under `/proc`.
const MAX_READ: u64 = 64 * 1024;
/// The most processes listed under one app.
const MAX_LISTED: usize = 8;

/// Why the memory view, or a quit, failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MemoryError {
    #[error("{0} could not be read: {1}")]
    Read(PathBuf, String),
    #[error("not an application unit: {0}")]
    NotAnApp(String),
    #[error("no running application with unit {0}")]
    NoSuchApp(String),
    #[error("refusing to quit {name}: {reason}")]
    Refused { name: String, reason: String },
    #[error("no such process: {0}")]
    NoSuchProcess(u32),
    #[error("process {0} belongs to another user")]
    NotOwned(u32),
    #[error("refusing to signal this program or its parent")]
    Itself,
    #[error("could not signal {0}: {1}")]
    Signal(String, String),
}

/// RAM, in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Ram {
    pub total_bytes: u64,
    /// Total less what is available: the file cache is not counted.
    pub used_bytes: u64,
    pub available_bytes: u64,
    pub free_bytes: u64,
    /// The file cache Linux gives back the moment an app needs it.
    pub cache_bytes: u64,
}

/// Swap, in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Swap {
    pub total_bytes: u64,
    pub used_bytes: u64,
}

/// One process of an app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AppProcess {
    pub pid: u32,
    pub comm: String,
    /// Its PSS.
    pub bytes: u64,
    /// Whether it may be quit on its own.
    pub quittable: bool,
}

/// One app: every process in one systemd unit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct App {
    /// The unit: `app-Hyprland-firefox-1234.scope`.
    pub unit: String,
    /// The name shown.
    pub name: String,
    /// Its heaviest process.
    pub main_process: String,
    /// Its PSS, every process together.
    pub bytes: u64,
    pub process_count: usize,
    /// Whether it may be quit.
    pub quittable: bool,
    /// Why not, when it may not.
    pub reason: String,
    /// Its heaviest processes, at most eight: a terminal's commands are here.
    pub processes: Vec<AppProcess>,
}

/// A process no ordinary quit helps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Stuck {
    pub pid: u32,
    pub comm: String,
    /// `D`, `T` or `Z`.
    pub state: String,
    /// What the state means.
    pub state_label: String,
    /// Whether a kill removes it: only a stopped process.
    pub can_kill: bool,
}

/// The whole memory view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MemoryReport {
    /// When it was read, in seconds since the epoch.
    pub generated_at: i64,
    pub ram: Ram,
    pub swap: Swap,
    /// How many apps there are, before the limit.
    pub apps_total: usize,
    /// The heaviest apps, up to the limit.
    pub apps: Vec<App>,
    pub stuck: Vec<Stuck>,
}

/// What a quit did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QuitOutcome {
    pub unit: String,
    pub name: String,
    /// `SIGTERM` or `SIGKILL`.
    pub signal: String,
    /// The PSS it held.
    pub bytes: u64,
}

/// What a kill did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct KillOutcome {
    pub pid: u32,
    pub comm: String,
    pub signal: String,
}

/// One process as read from `/proc`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Process {
    pid: u32,
    bytes: u64,
    state: char,
    unit: String,
    comm: String,
}

/// Where processes are read from, and as whom.
#[derive(Debug, Clone)]
pub struct Proc {
    /// `/proc`, or a fake one in tests.
    pub root: PathBuf,
    /// The person's user id: only their processes are read.
    pub uid: u32,
    /// This program's pid, whose unit is never quittable.
    pub self_pid: u32,
    /// Its parent's pid, never signalled either.
    pub parent_pid: u32,
}

impl Proc {
    /// The real `/proc`, as this program's user.
    #[must_use]
    pub fn real() -> Self {
        let raw = |pid: Option<rustix::process::Pid>| {
            pid.and_then(|pid| u32::try_from(pid.as_raw_nonzero().get()).ok())
                .unwrap_or(0)
        };
        Self {
            root: PathBuf::from("/proc"),
            uid: rustix::process::getuid().as_raw(),
            self_pid: raw(Some(rustix::process::getpid())),
            parent_pid: raw(rustix::process::getppid()),
        }
    }

    /// Reads the memory view, with at most `limit` apps.
    ///
    /// # Errors
    /// When `meminfo` cannot be read.
    pub fn report(&self, limit: usize, now: i64) -> Result<MemoryReport, MemoryError> {
        let (ram, swap) = self.meminfo()?;
        let processes = self.processes();
        let self_unit = read_capped(&self.root.join(self.self_pid.to_string()).join("cgroup"))
            .map(|text| cgroup_leaf(&text))
            .unwrap_or_default();
        let mut apps = group(&processes, &self_unit);
        let apps_total = apps.len();
        apps.truncate(limit);
        Ok(MemoryReport {
            generated_at: now,
            ram,
            swap,
            apps_total,
            apps,
            stuck: stuck(&processes),
        })
    }

    fn meminfo(&self) -> Result<(Ram, Swap), MemoryError> {
        let path = self.root.join("meminfo");
        let text =
            read_capped(&path).map_err(|error| MemoryError::Read(path, error.to_string()))?;
        Ok(parse_meminfo(&text))
    }

    /// Every readable process the person owns, by pid.
    fn processes(&self) -> Vec<Process> {
        let Ok(entries) = std::fs::read_dir(&self.root) else {
            return Vec::new();
        };
        let mut found: Vec<Process> = entries
            .take(MAX_PROCESSES)
            .flatten()
            .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
            .filter_map(|pid| self.process(pid))
            .collect();
        found.sort_by_key(|process| process.pid);
        found
    }

    fn process(&self, pid: u32) -> Option<Process> {
        let dir = self.root.join(pid.to_string());
        if std::fs::metadata(&dir).ok()?.uid() != self.uid {
            return None;
        }
        let stat = read_capped(&dir.join("stat")).ok()?;
        let state = stat.rsplit_once(") ")?.1.chars().next()?;
        let pss = read_capped(&dir.join("smaps_rollup"))
            .ok()
            .and_then(|text| field_kb(&text, "Pss:"));
        if pss.is_none() && !matches!(state, 'D' | 'T' | 'Z') {
            return None;
        }
        let unit = read_capped(&dir.join("cgroup"))
            .map(|text| cgroup_leaf(&text))
            .unwrap_or_default();
        let comm = read_capped(&dir.join("comm")).unwrap_or_default();
        Some(Process {
            pid,
            bytes: pss.unwrap_or(0).saturating_mul(1024),
            state,
            unit,
            comm: comm.trim_end_matches('\n').to_owned(),
        })
    }
}

fn read_capped(path: &Path) -> std::io::Result<String> {
    let mut text = String::new();
    std::fs::File::open(path)?
        .take(MAX_READ)
        .read_to_string(&mut text)?;
    Ok(text)
}

/// The value in kB of a `Name:   123 kB` line.
fn field_kb(text: &str, name: &str) -> Option<u64> {
    text.lines()
        .take(1000)
        .find_map(|line| line.strip_prefix(name))
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|value| value.parse().ok())
}

fn parse_meminfo(text: &str) -> (Ram, Swap) {
    let kb = |name: &str| field_kb(text, name).unwrap_or(0).saturating_mul(1024);
    let total = kb("MemTotal:");
    let available = kb("MemAvailable:");
    let cache = kb("Buffers:")
        .saturating_add(kb("Cached:"))
        .saturating_add(kb("SReclaimable:"))
        .saturating_sub(kb("Shmem:"));
    let swap_total = kb("SwapTotal:");
    (
        Ram {
            total_bytes: total,
            used_bytes: total.saturating_sub(available),
            available_bytes: available,
            free_bytes: kb("MemFree:"),
            cache_bytes: cache,
        },
        Swap {
            total_bytes: swap_total,
            used_bytes: swap_total.saturating_sub(kb("SwapFree:")),
        },
    )
}

/// The last part of a process's cgroup path: its systemd unit.
fn cgroup_leaf(text: &str) -> String {
    text.lines()
        .take(64)
        .find_map(|line| line.strip_prefix("0::"))
        .and_then(|path| path.rsplit('/').next())
        .unwrap_or_default()
        .to_owned()
}

/// Whether a unit is an app's: `app-*.scope` or `app-*.service`.
#[must_use]
pub fn is_app_unit(unit: &str) -> bool {
    unit.strip_prefix("app-").is_some_and(|rest| {
        rest.strip_suffix(".scope")
            .or_else(|| rest.strip_suffix(".service"))
            .is_some_and(|middle| !middle.is_empty())
    })
}

/// The name Cleaner shows for an app's unit, or nothing for any other unit:
/// `app-Hyprland-google\x2dchrome\x2dstable-ea0af70c.scope` is
/// `google-chrome-stable`, and `app-Hyprland-org.gnome.Nautilus-12.scope`
/// is `Nautilus`.
#[must_use]
pub fn unit_name(unit: &str) -> String {
    if !is_app_unit(unit) {
        return String::new();
    }
    let name = unit.strip_prefix("app-").unwrap_or(unit);
    let name = name
        .strip_suffix(".scope")
        .or_else(|| name.strip_suffix(".service"))
        .unwrap_or(name);
    let name = name.split('@').next().unwrap_or(name);
    let name = ["Hyprland-", "hyprland-", "niri-", "sway-"]
        .iter()
        .find_map(|prefix| name.strip_prefix(prefix))
        .unwrap_or(name);
    let name = strip_suffix_run(name, 6, |c| c.is_ascii_digit() || ('a'..='f').contains(&c));
    let name = strip_suffix_run(name, 1, |c| c.is_ascii_digit());
    let name = name
        .replace("\\x2d", "-")
        .replace("\\x2e", ".")
        .replace("\\x5f", "_");
    if reverse_dns(&name) {
        return name.rsplit('.').next().unwrap_or(&name).to_owned();
    }
    name
}

/// `name` without a final `-` and a run of at least `least` characters that
/// all pass `keep`.
fn strip_suffix_run(name: &str, least: usize, keep: impl Fn(char) -> bool) -> &str {
    match name.rsplit_once('-') {
        Some((head, tail)) if tail.chars().count() >= least && tail.chars().all(keep) => head,
        _ => name,
    }
}

/// `^[a-z]+\.[^.]+\..+`: an app id such as `org.gnome.Nautilus`.
fn reverse_dns(name: &str) -> bool {
    let Some((first, rest)) = name.split_once('.') else {
        return false;
    };
    let Some((second, third)) = rest.split_once('.') else {
        return false;
    };
    !first.is_empty()
        && first.bytes().all(|b| b.is_ascii_lowercase())
        && !second.is_empty()
        && !third.is_empty()
}

/// Whether a name is a session component.
#[must_use]
pub fn protected_name(name: &str) -> bool {
    let name = name.to_lowercase();
    PROTECTED_PROCESSES.contains(&name.as_str())
}

/// The processes with memory, grouped by unit, heaviest first.
fn group(processes: &[Process], self_unit: &str) -> Vec<App> {
    let mut units: BTreeMap<&str, Vec<&Process>> = BTreeMap::new();
    for process in processes.iter().filter(|process| process.bytes > 0) {
        units
            .entry(process.unit.as_str())
            .or_default()
            .push(process);
    }
    let mut apps: Vec<App> = units
        .into_iter()
        .filter_map(|(unit, members)| app(unit, &members, self_unit))
        .collect();
    apps.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.unit.cmp(&b.unit)));
    apps
}

fn app(unit: &str, members: &[&Process], self_unit: &str) -> Option<App> {
    let main = members.iter().min_by_key(|process| process.pid)?;
    let heaviest = members.iter().max_by_key(|process| process.bytes)?;
    let derived = unit_name(unit);
    let name = if derived.is_empty() || LAUNCHERS.contains(&derived.as_str()) {
        main.comm.clone()
    } else {
        derived
    };
    let protected = protected_name(&name) || protected_name(&main.comm);
    let is_app = is_app_unit(unit);
    let reason = if protected {
        "part of the desktop session"
    } else if !is_app {
        "system or session service"
    } else if unit == self_unit {
        "this terminal"
    } else {
        ""
    };
    let mut listed: Vec<&&Process> = members.iter().collect();
    listed.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.pid.cmp(&b.pid)));
    Some(App {
        unit: unit.to_owned(),
        name,
        main_process: heaviest.comm.clone(),
        bytes: members
            .iter()
            .fold(0_u64, |sum, process| sum.saturating_add(process.bytes)),
        process_count: members.len(),
        quittable: reason.is_empty(),
        reason: reason.to_owned(),
        processes: listed
            .into_iter()
            .take(MAX_LISTED)
            .map(|process| AppProcess {
                pid: process.pid,
                comm: process.comm.clone(),
                bytes: process.bytes,
                quittable: !protected_name(&process.comm),
            })
            .collect(),
    })
}

fn stuck(processes: &[Process]) -> Vec<Stuck> {
    processes
        .iter()
        .filter_map(|process| {
            let label = match process.state {
                'D' => "waiting on disk or IO (it cannot be killed until that returns)",
                'T' => "stopped (suspended)",
                'Z' => "zombie (already exited, waiting for its parent)",
                _ => return None,
            };
            Some(Stuck {
                pid: process.pid,
                comm: process.comm.clone(),
                state: process.state.to_string(),
                state_label: label.to_owned(),
                can_kill: process.state == 'T',
            })
        })
        .collect()
}

/// Whether a unit name could be an app's: `^app-[A-Za-z0-9._@:\\-]+\.(scope|service)$`.
fn valid_app_unit(unit: &str) -> bool {
    is_app_unit(unit)
        && unit.len() <= 256
        && unit.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'@' | b':' | b'\\' | b'-')
        })
}

/// The app `unit` in `report`, when it may be quit.
///
/// # Errors
/// When the unit is not an app's, is not running, or is protected.
pub fn check_quit<'a>(report: &'a MemoryReport, unit: &str) -> Result<&'a App, MemoryError> {
    if !valid_app_unit(unit) {
        return Err(MemoryError::NotAnApp(unit.to_owned()));
    }
    let app = report
        .apps
        .iter()
        .find(|app| app.unit == unit)
        .ok_or_else(|| MemoryError::NoSuchApp(unit.to_owned()))?;
    if !app.quittable {
        return Err(MemoryError::Refused {
            name: app.name.clone(),
            reason: app.reason.clone(),
        });
    }
    Ok(app)
}

/// Quits an app: checks `unit` in a fresh listing, then sends SIGTERM (or
/// SIGKILL when `force`) to every process in it with
/// `systemctl --user kill --signal=SIG... -- UNIT`. It cannot be undone.
///
/// # Errors
/// When the unit may not be quit, or systemctl fails.
pub fn quit(unit: &str, force: bool) -> Result<QuitOutcome, MemoryError> {
    quit_with(unit, force, &Proc::real(), &RealHost::from_env())
}

/// [`quit`], reading `proc` and running systemctl through `host`.
///
/// # Errors
/// When the unit may not be quit, or systemctl fails.
pub fn quit_with(
    unit: &str,
    force: bool,
    proc: &Proc,
    host: &dyn Host,
) -> Result<QuitOutcome, MemoryError> {
    let report = proc.report(usize::MAX, 0)?;
    let app = check_quit(&report, unit)?;
    let signal = if force { "SIGKILL" } else { "SIGTERM" };
    let flag = format!("--signal={signal}");
    let argv = ["systemctl", "--user", "kill", flag.as_str(), "--", unit];
    match host.run(&argv, PROBE_TIMEOUT) {
        Ok(ran) if ran.success => Ok(QuitOutcome {
            unit: app.unit.clone(),
            name: app.name.clone(),
            signal: signal.to_owned(),
            bytes: app.bytes,
        }),
        Ok(ran) => Err(MemoryError::Signal(
            unit.to_owned(),
            ran.stderr.trim().to_owned(),
        )),
        Err(error) => Err(MemoryError::Signal(unit.to_owned(), error)),
    }
}

/// The name of process `pid`, when it may be signalled: it is there, the
/// person owns it, it is neither this program nor its parent, and it is not
/// a session component.
///
/// # Errors
/// Which of those fails first.
pub fn check_kill(proc: &Proc, pid: u32) -> Result<String, MemoryError> {
    let dir = proc.root.join(pid.to_string());
    let meta = std::fs::metadata(&dir).map_err(|_| MemoryError::NoSuchProcess(pid))?;
    if pid == 0 || !meta.is_dir() {
        return Err(MemoryError::NoSuchProcess(pid));
    }
    if meta.uid() != proc.uid {
        return Err(MemoryError::NotOwned(pid));
    }
    if pid == proc.self_pid || pid == proc.parent_pid {
        return Err(MemoryError::Itself);
    }
    let comm = read_capped(&dir.join("comm")).unwrap_or_default();
    let comm = comm.trim_end_matches('\n').to_owned();
    if protected_name(&comm) {
        return Err(MemoryError::Refused {
            name: comm,
            reason: "part of the desktop session".into(),
        });
    }
    Ok(comm)
}

/// Sends SIGTERM (or SIGKILL when `force`) to one process the person owns,
/// after [`check_kill`]. It cannot be undone.
///
/// # Errors
/// When the process may not be signalled, or the signal fails.
pub fn kill(pid: u32, force: bool) -> Result<KillOutcome, MemoryError> {
    let comm = check_kill(&Proc::real(), pid)?;
    let raw = i32::try_from(pid).map_err(|_| MemoryError::NoSuchProcess(pid))?;
    let target = rustix::process::Pid::from_raw(raw).ok_or(MemoryError::NoSuchProcess(pid))?;
    let (signal, name) = if force {
        (rustix::process::Signal::KILL, "SIGKILL")
    } else {
        (rustix::process::Signal::TERM, "SIGTERM")
    };
    rustix::process::kill_process(target, signal)
        .map_err(|error| MemoryError::Signal(comm.clone(), error.to_string()))?;
    Ok(KillOutcome {
        pid,
        comm,
        signal: name.to_owned(),
    })
}

/// Reads the memory view of the real machine, with at most `limit` apps.
///
/// # Errors
/// When `/proc/meminfo` cannot be read.
pub fn memory(limit: usize, now: i64) -> Result<MemoryReport, MemoryError> {
    Proc::real().report(limit, now)
}

#[cfg(test)]
mod tests;
