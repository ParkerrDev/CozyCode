//! The root helper: a short, fixed table of verbs, each turned into the exact
//! programs to run. It never takes a path or a shell snippet. Steward runs
//! [`run_root`] from `steward root ...` under pkexec, so the person
//! authenticates once for every verb of a clean.

use crate::config::MAX_NUMBER;
use crate::host::{Ran, find_in, run_bounded};
use serde::Serialize;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// The only `PATH` root commands are found on.
pub const ROOT_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/bin:/usr/sbin";
/// The longest message an outcome carries, in characters.
pub const MAX_MESSAGE: usize = 400;
/// The most packages one `remove-packages` takes.
pub const MAX_PACKAGES: usize = 256;
/// The most verbs one run takes.
pub const MAX_VERBS: usize = 64;
/// Where Omarchy keeps the package lists it installs from.
pub const OMARCHY_PACKAGE_LISTS: &str = "/usr/share/omarchy/install";
/// How long one root command may run.
const ROOT_TIMEOUT: Duration = Duration::from_secs(3600);
const COREDUMP_DIR: &str = "/var/lib/systemd/coredump";

/// One verb of the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct RootVerb {
    /// Its name.
    pub verb: &'static str,
    /// What it takes: `N` (a number of at most six digits), `NAME...` or
    /// nothing.
    pub args: &'static str,
    /// What it runs.
    pub runs: &'static str,
}

/// Every root verb.
pub const ROOT_VERBS: [RootVerb; 10] = [
    RootVerb {
        verb: "pacman-cache",
        args: "N",
        runs: "paccache -rkN, then paccache -ruk0",
    },
    RootVerb {
        verb: "journal",
        args: "N",
        runs: "journalctl --vacuum-size=NM",
    },
    RootVerb {
        verb: "coredumps",
        args: "",
        runs: "find /var/lib/systemd/coredump -maxdepth 1 -type f -name core.* -delete -print",
    },
    RootVerb {
        verb: "orphans",
        args: "",
        runs: "pacman -Rns --noconfirm with what pacman -Qdtq lists, protected packages left out",
    },
    RootVerb {
        verb: "snapper",
        args: "",
        runs: "snapper -c root cleanup number",
    },
    RootVerb {
        verb: "dns-flush",
        args: "",
        runs: "resolvectl flush-caches",
    },
    RootVerb {
        verb: "trim",
        args: "",
        runs: "fstrim --all --verbose",
    },
    RootVerb {
        verb: "locate-db",
        args: "",
        runs: "updatedb",
    },
    RootVerb {
        verb: "drop-caches",
        args: "",
        runs: "sync, then sysctl -q -w vm.drop_caches=3",
    },
    RootVerb {
        verb: "remove-packages",
        args: "NAME...",
        runs: "pacman -Rns --noconfirm NAME...",
    },
];

/// Why a verb was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RootError {
    #[error("unknown verb {0:?}")]
    UnknownVerb(String),
    #[error("{verb} takes {wants}")]
    Arguments { verb: String, wants: &'static str },
    #[error("{0:?} is not a number of at most six digits")]
    Number(String),
    #[error("{0:?} is not a package name")]
    Name(String),
    #[error("{0} is not installed")]
    NotInstalled(String),
    #[error("{0} is never removed: the system or Omarchy needs it")]
    Protected(String),
    #[error("pacman could not be asked: {0}")]
    Query(String),
    #[error("not run: {0} was refused, and nothing runs until every verb is valid")]
    Held(String),
    #[error("must run as root, through pkexec")]
    NotRoot,
    #[error("at most {MAX_VERBS} verbs at a time")]
    TooMany,
}

/// What one verb did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RootOutcome {
    /// The verb.
    pub verb: String,
    /// Whether every command it ran succeeded.
    pub ok: bool,
    /// What it said, the last [`MAX_MESSAGE`] characters of it.
    pub message: String,
}

/// What the verbs need to know about packages.
pub trait Packages {
    /// Whether the package is installed.
    ///
    /// # Errors
    /// When pacman cannot be asked.
    fn installed(&self, name: &str) -> Result<bool, String>;

    /// The orphans: what `pacman -Qdtq` lists.
    ///
    /// # Errors
    /// When pacman cannot be asked.
    fn orphans(&self) -> Result<Vec<String>, String>;

    /// Whether the package must never be removed.
    fn protected(&self, name: &str) -> bool;
}

/// Packages that are never removed by name.
const PROTECTED: [&str; 12] = [
    "base",
    "filesystem",
    "bash",
    "coreutils",
    "systemd",
    "pacman",
    "glibc",
    "sudo",
    "polkit",
    "hyprland",
    "uwsm",
    "quickshell",
];
/// Packages that are never removed by the start of their name.
const PROTECTED_PREFIXES: [&str; 2] = ["linux", "omarchy"];

/// The packages that are never removed: a fixed few, and every package
/// Omarchy's install lists name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Protected {
    listed: BTreeSet<String>,
}

impl Protected {
    /// The fixed few, and every name in the `*.packages` files under `dir`
    /// (Omarchy's `install` folder). A missing folder adds nothing.
    #[must_use]
    pub fn load(dir: &Path) -> Self {
        let mut listed = BTreeSet::new();
        for file in package_lists(dir) {
            let Ok(text) = read_small(&file) else {
                continue;
            };
            for line in text.lines().take(10_000) {
                let name = line.split('#').next().unwrap_or_default().trim();
                if valid_package_name(name) {
                    listed.insert(name.to_owned());
                }
            }
        }
        Self { listed }
    }

    /// Whether `name` is never removed.
    #[must_use]
    pub fn contains(&self, name: &str) -> bool {
        PROTECTED.contains(&name)
            || PROTECTED_PREFIXES
                .iter()
                .any(|prefix| name.starts_with(prefix))
            || self.listed.contains(name)
    }

    /// How many names the install lists added.
    #[must_use]
    pub fn listed(&self) -> usize {
        self.listed.len()
    }
}

/// The `*.packages` files under `dir`, at most eight folders deep, sorted.
fn package_lists(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![(dir.to_path_buf(), 0_usize)];
    for _ in 0..4096 {
        let Some((folder, depth)) = pending.pop() else {
            break;
        };
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.take(4096).flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() && depth < 8 {
                pending.push((path, depth.saturating_add(1)));
            } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "packages") {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

fn read_small(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(path)?
        .take(1024 * 1024)
        .read_to_string(&mut text)?;
    Ok(text)
}

/// Whether `name` can be a package name: `^[a-z0-9@._+-]{1,128}$`, and not
/// starting with `-` or `.`, so it is never read as an option or a path.
#[must_use]
pub fn valid_package_name(name: &str) -> bool {
    (1..=128).contains(&name.len())
        && !name.starts_with(['-', '.'])
        && name.bytes().all(|b| {
            b.is_ascii_lowercase()
                || b.is_ascii_digit()
                || matches!(b, b'@' | b'.' | b'_' | b'+' | b'-')
        })
}

/// pacman on this machine, run with the fixed `PATH`.
struct RealPackages {
    protected: Protected,
}

impl Packages for RealPackages {
    fn installed(&self, name: &str) -> Result<bool, String> {
        let ran = run_fixed(&["pacman".into(), "-Q".into(), name.into()])?;
        Ok(ran.success)
    }

    fn orphans(&self) -> Result<Vec<String>, String> {
        let ran = run_fixed(&["pacman".into(), "-Qdtq".into()])?;
        // pacman says "no orphans" with status 1 and nothing printed.
        Ok(ran
            .stdout
            .lines()
            .take(100_000)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect())
    }

    fn protected(&self, name: &str) -> bool {
        self.protected.contains(name)
    }
}

fn real_packages() -> RealPackages {
    RealPackages {
        protected: Protected::load(Path::new(OMARCHY_PACKAGE_LISTS)),
    }
}

/// The exact programs `verb` runs, one argv each, after the whole argument
/// list is checked. Asks pacman (read-only) what is installed and what is
/// orphaned.
///
/// # Errors
/// The first thing wrong with the verb or its arguments.
pub fn root_argv(verb: &str, args: &[String]) -> Result<Vec<Vec<String>>, RootError> {
    root_argv_with(verb, args, &real_packages())
}

/// [`root_argv`], asking `packages` about packages.
///
/// # Errors
/// The first thing wrong with the verb or its arguments.
pub fn root_argv_with(
    verb: &str,
    args: &[String],
    packages: &dyn Packages,
) -> Result<Vec<Vec<String>>, RootError> {
    let entry = ROOT_VERBS
        .iter()
        .find(|known| known.verb == verb)
        .ok_or_else(|| RootError::UnknownVerb(verb.to_owned()))?;
    let wrong = || RootError::Arguments {
        verb: verb.to_owned(),
        wants: match entry.args {
            "N" => "one number",
            "NAME..." => "one or more package names",
            _ => "nothing",
        },
    };
    match entry.args {
        "N" => {
            let [number] = args else {
                return Err(wrong());
            };
            numbered(verb, number)
        }
        "NAME..." => {
            if args.is_empty() || args.len() > MAX_PACKAGES {
                return Err(wrong());
            }
            remove_packages(args, packages)
        }
        _ => {
            if !args.is_empty() {
                return Err(wrong());
            }
            plain(verb, packages)
        }
    }
}

fn argv(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

fn numbered(verb: &str, number: &str) -> Result<Vec<Vec<String>>, RootError> {
    let valid = (1..=6).contains(&number.len()) && number.bytes().all(|b| b.is_ascii_digit());
    let value: u32 = if valid {
        number
            .parse()
            .map_err(|_| RootError::Number(number.to_owned()))?
    } else {
        return Err(RootError::Number(number.to_owned()));
    };
    debug_assert!(value <= MAX_NUMBER, "six digits fit");
    Ok(match verb {
        "pacman-cache" => vec![
            argv(&["paccache", &format!("-rk{value}")]),
            argv(&["paccache", "-ruk0"]),
        ],
        _ => vec![argv(&["journalctl", &format!("--vacuum-size={value}M")])],
    })
}

fn plain(verb: &str, packages: &dyn Packages) -> Result<Vec<Vec<String>>, RootError> {
    Ok(match verb {
        "coredumps" => vec![argv(&[
            "find",
            COREDUMP_DIR,
            "-maxdepth",
            "1",
            "-type",
            "f",
            "-name",
            "core.*",
            "-delete",
            "-print",
        ])],
        "orphans" => orphans_argv(packages)?,
        "snapper" => vec![argv(&["snapper", "-c", "root", "cleanup", "number"])],
        "dns-flush" => vec![argv(&["resolvectl", "flush-caches"])],
        "trim" => vec![argv(&["fstrim", "--all", "--verbose"])],
        "locate-db" => vec![argv(&["updatedb"])],
        _ => vec![
            argv(&["sync"]),
            argv(&["sysctl", "-q", "-w", "vm.drop_caches=3"]),
        ],
    })
}

/// `pacman -Rns` with the orphans that are valid names and not protected;
/// nothing when there are none.
fn orphans_argv(packages: &dyn Packages) -> Result<Vec<Vec<String>>, RootError> {
    let names: Vec<String> = packages
        .orphans()
        .map_err(RootError::Query)?
        .into_iter()
        .take(MAX_PACKAGES)
        .filter(|name| valid_package_name(name) && !packages.protected(name))
        .collect();
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let mut command = argv(&["pacman", "-Rns", "--noconfirm"]);
    command.extend(names);
    Ok(vec![command])
}

fn remove_packages(
    names: &[String],
    packages: &dyn Packages,
) -> Result<Vec<Vec<String>>, RootError> {
    for name in names {
        if !valid_package_name(name) {
            return Err(RootError::Name(name.clone()));
        }
        if packages.protected(name) {
            return Err(RootError::Protected(name.clone()));
        }
    }
    for name in names {
        if !packages.installed(name).map_err(RootError::Query)? {
            return Err(RootError::NotInstalled(name.clone()));
        }
    }
    let mut command = argv(&["pacman", "-Rns", "--noconfirm"]);
    command.extend(names.iter().cloned());
    Ok(vec![command])
}

/// Runs a program found on [`ROOT_PATH`] only, without a shell, with an
/// empty environment but for that `PATH` and `LC_ALL=C`.
fn run_fixed(argv: &[String]) -> Result<Ran, String> {
    let (program, rest) = argv.split_first().ok_or("nothing to run")?;
    let dirs: Vec<PathBuf> = std::env::split_paths(ROOT_PATH).collect();
    let path = find_in(&dirs, program).ok_or_else(|| format!("{program} not found"))?;
    let mut command = Command::new(path);
    command
        .args(rest)
        .env_clear()
        .env("PATH", ROOT_PATH)
        .env("LC_ALL", "C")
        .current_dir("/");
    run_bounded(&mut command, ROOT_TIMEOUT)
}

/// Runs each verb, as root. Refuses every one unless the effective user is
/// root, and runs none unless all of them are valid. Returns one outcome per
/// verb, in order.
#[must_use]
pub fn run_root(verbs: &[(String, Vec<String>)]) -> Vec<RootOutcome> {
    if !rustix::process::geteuid().is_root() {
        return verbs
            .iter()
            .map(|(verb, _)| failed(verb, &RootError::NotRoot.to_string()))
            .collect();
    }
    run_planned(verbs, &real_packages(), &mut |argv: &[String]| {
        run_fixed(argv)
    })
}

/// What runs a root command. The real one finds the program on [`ROOT_PATH`]
/// only and runs it without a shell, with only `PATH` and `LC_ALL=C` set.
pub type Runner<'a> = dyn FnMut(&[String]) -> Result<Ran, String> + 'a;

/// Plans every verb, then, when all are valid, runs each through `runner`.
pub fn run_planned(
    verbs: &[(String, Vec<String>)],
    packages: &dyn Packages,
    runner: &mut Runner<'_>,
) -> Vec<RootOutcome> {
    if verbs.len() > MAX_VERBS {
        return verbs
            .iter()
            .map(|(verb, _)| failed(verb, &RootError::TooMany.to_string()))
            .collect();
    }
    let plans: Vec<Result<Vec<Vec<String>>, RootError>> = verbs
        .iter()
        .map(|(verb, args)| root_argv_with(verb, args, packages))
        .collect();
    if let Some(refused) = verbs
        .iter()
        .zip(&plans)
        .find_map(|((verb, _), plan)| plan.is_err().then_some(verb))
    {
        return verbs
            .iter()
            .zip(&plans)
            .map(|((verb, _), plan)| match plan {
                Err(error) => failed(verb, &error.to_string()),
                Ok(_) => failed(verb, &RootError::Held(refused.clone()).to_string()),
            })
            .collect();
    }
    verbs
        .iter()
        .zip(plans)
        .map(|((verb, _), plan)| execute(verb, &plan.unwrap_or_default(), runner))
        .collect()
}

/// Runs one verb's commands in order, stopping at the first that fails.
fn execute(verb: &str, commands: &[Vec<String>], runner: &mut Runner<'_>) -> RootOutcome {
    if commands.is_empty() {
        return RootOutcome {
            verb: verb.to_owned(),
            ok: true,
            message: "no orphan packages".into(),
        };
    }
    let before = cached_mb();
    let mut said = String::new();
    let mut ok = true;
    for command in commands.iter().take(8) {
        match runner(command) {
            Ok(ran) => {
                said.push_str(&ran.stdout);
                said.push_str(&ran.stderr);
                if !ran.success {
                    ok = false;
                    break;
                }
            }
            Err(error) => {
                said.push_str(&error);
                ok = false;
                break;
            }
        }
    }
    let message = match verb {
        "coredumps" if ok => {
            let removed = said
                .lines()
                .take(100_000)
                .filter(|line| !line.is_empty())
                .count();
            format!("removed {removed} file(s)")
        }
        "drop-caches" if ok => format!("file cache {before} MB -> {} MB", cached_mb()),
        _ => said,
    };
    RootOutcome {
        verb: verb.to_owned(),
        ok,
        message: prune(&message, ok),
    }
}

fn failed(verb: &str, why: &str) -> RootOutcome {
    RootOutcome {
        verb: verb.to_owned(),
        ok: false,
        message: prune(why, false),
    }
}

/// The message with control characters as spaces, trimmed, its last
/// [`MAX_MESSAGE`] characters kept; "done" or "failed" when it is empty.
fn prune(message: &str, ok: bool) -> String {
    let clean: String = message
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let clean = clean.trim();
    let count = clean.chars().count();
    let tail: String = clean
        .chars()
        .skip(count.saturating_sub(MAX_MESSAGE))
        .collect();
    let tail = tail.trim().to_owned();
    match (tail.is_empty(), ok) {
        (true, true) => "done".into(),
        (true, false) => "failed".into(),
        (false, _) => tail,
    }
}

/// The kernel's file cache in megabytes, from `/proc/meminfo`.
fn cached_mb() -> u64 {
    let text = read_small(Path::new("/proc/meminfo")).unwrap_or_default();
    text.lines()
        .take(200)
        .find_map(|line| line.strip_prefix("Cached:"))
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|kb| kb.parse::<u64>().ok())
        .map_or(0, |kb| kb / 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakePackages {
        installed: Vec<&'static str>,
        orphans: Vec<&'static str>,
    }

    impl Packages for FakePackages {
        fn installed(&self, name: &str) -> Result<bool, String> {
            Ok(self.installed.contains(&name))
        }
        fn orphans(&self) -> Result<Vec<String>, String> {
            Ok(self.orphans.iter().map(|name| (*name).to_owned()).collect())
        }
        fn protected(&self, name: &str) -> bool {
            Protected::default().contains(name) || name == "docker"
        }
    }

    fn packages() -> FakePackages {
        FakePackages {
            installed: vec!["gimp", "lib32-foo", "docker"],
            orphans: vec!["libfoo", "linux-firmware-extra", "-Rdd"],
        }
    }

    fn strings(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    #[test]
    fn numbers_have_at_most_six_digits_and_nothing_is_a_path() {
        let p = packages();
        assert_eq!(
            root_argv_with("journal", &strings(&["200"]), &p).unwrap(),
            vec![strings(&["journalctl", "--vacuum-size=200M"])]
        );
        assert_eq!(
            root_argv_with("pacman-cache", &strings(&["2"]), &p).unwrap(),
            vec![
                strings(&["paccache", "-rk2"]),
                strings(&["paccache", "-ruk0"])
            ]
        );
        for bad in ["1234567", "", "-1", "2M", "/etc"] {
            assert!(
                root_argv_with("journal", &strings(&[bad]), &p).is_err(),
                "{bad}"
            );
        }
        assert!(root_argv_with("journal", &[], &p).is_err());
        assert!(root_argv_with("trim", &strings(&["/dev/sda"]), &p).is_err());
        assert!(matches!(
            root_argv_with("rm", &[], &p),
            Err(RootError::UnknownVerb(_))
        ));
    }

    #[test]
    fn packages_are_checked_by_name_protection_and_installation() {
        let p = packages();
        assert_eq!(
            root_argv_with("remove-packages", &strings(&["gimp", "lib32-foo"]), &p).unwrap(),
            vec![strings(&[
                "pacman",
                "-Rns",
                "--noconfirm",
                "gimp",
                "lib32-foo"
            ])]
        );
        for (name, want) in [
            ("../etc", "not a package name"),
            ("-dd", "not a package name"),
            ("Gimp", "not a package name"),
            ("linux-lts", "never removed"),
            ("omarchy-chromium", "never removed"),
            ("docker", "never removed"),
            ("hyprland", "never removed"),
            ("vlc", "not installed"),
        ] {
            let error = root_argv_with("remove-packages", &strings(&[name]), &p).unwrap_err();
            assert!(error.to_string().contains(want), "{name}: {error}");
        }
        assert!(root_argv_with("remove-packages", &[], &p).is_err());
        assert_eq!(
            root_argv_with("orphans", &[], &p).unwrap(),
            vec![strings(&["pacman", "-Rns", "--noconfirm", "libfoo"])]
        );
    }

    #[test]
    fn omarchys_lists_are_read_with_their_comments_left_out() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("sub")).unwrap();
        std::fs::write(
            dir.path().join("base.packages"),
            "# list\nbtop\n\nmpv # player\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("sub/x.packages"), "zoxide\nBad Name\n").unwrap();
        std::fs::write(dir.path().join("notes.txt"), "vlc\n").unwrap();
        let protected = Protected::load(dir.path());
        assert_eq!(protected.listed(), 3);
        assert!(
            protected.contains("btop") && protected.contains("mpv") && protected.contains("zoxide")
        );
        assert!(!protected.contains("vlc"));
        assert!(protected.contains("linux") && protected.contains("omarchy-nvim"));
        assert_eq!(Protected::load(&dir.path().join("gone")).listed(), 0);
    }

    #[test]
    fn nothing_runs_unless_every_verb_is_valid() {
        let p = packages();
        let mut ran: Vec<Vec<String>> = Vec::new();
        let verbs = vec![
            ("trim".to_owned(), vec![]),
            ("journal".to_owned(), strings(&["9999999"])),
        ];
        let outcomes = run_planned(&verbs, &p, &mut |argv: &[String]| {
            ran.push(argv.to_vec());
            Ok(Ran::default())
        });
        assert_eq!(ran.len(), 0);
        assert_eq!(outcomes.len(), 2);
        assert!(outcomes.iter().all(|outcome| !outcome.ok));
        assert!(outcomes[0].message.contains("journal was refused"));
    }

    #[test]
    fn each_verb_runs_its_commands_in_order_and_stops_at_a_failure() {
        let p = packages();
        let mut ran: Vec<Vec<String>> = Vec::new();
        let verbs = vec![
            ("pacman-cache".to_owned(), strings(&["3"])),
            ("coredumps".to_owned(), vec![]),
            ("dns-flush".to_owned(), vec![]),
        ];
        let outcomes = run_planned(&verbs, &p, &mut |argv: &[String]| {
            ran.push(argv.to_vec());
            Ok(match argv.first().map(String::as_str) {
                Some("paccache") => Ran {
                    success: false,
                    stdout: "x".repeat(1000),
                    stderr: "\nerror: locked".into(),
                },
                Some("find") => Ran {
                    success: true,
                    stdout: "/var/lib/systemd/coredump/core.a\n/var/lib/systemd/coredump/core.b\n"
                        .into(),
                    stderr: String::new(),
                },
                _ => Ran {
                    success: true,
                    ..Ran::default()
                },
            })
        });
        assert_eq!(ran.len(), 3, "the second paccache never runs: {ran:?}");
        assert!(!outcomes[0].ok);
        assert_eq!(outcomes[0].message.chars().count(), MAX_MESSAGE);
        assert!(outcomes[0].message.ends_with("error: locked"));
        assert_eq!(outcomes[1].message, "removed 2 file(s)");
        assert!(outcomes[2].ok);
        assert_eq!(outcomes[2].message, "done");
    }

    #[test]
    fn a_user_who_is_not_root_runs_nothing() {
        if rustix::process::geteuid().is_root() {
            return;
        }
        let outcomes = run_root(&[("trim".to_owned(), vec![])]);
        assert_eq!(outcomes.len(), 1);
        assert!(!outcomes[0].ok);
        assert!(outcomes[0].message.contains("root"));
    }
}
