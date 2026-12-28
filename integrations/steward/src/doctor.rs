//! `steward doctor`: what is set up, what works, and what does not.
//!
//! Each check answers one question and says what to do if the answer is no.
//! The checks only look: nothing is started, written or changed.

use crate::config::Config;
use crate::hyprland::{self, Locator};
use crate::idle;
use crate::limits::Limits;
use crate::lock::RunLock;
use crate::paths::Paths;
use crate::status;
use crate::store::{Reader, StoreError};
use crate::time::{Millis, SECOND};
use std::io::Read as _;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// How much of Omarchy's shell settings is looked through for the plugin.
const MAX_SHELL_JSON: u64 = 1 << 20;

/// How a check came out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// It works.
    Good,
    /// It does not, and steward will not do its job until it does.
    Problem,
    /// It does not, and nothing depends on it; or it is not applicable.
    Optional,
}

/// One answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    pub mark: Mark,
    pub text: String,
}

impl Check {
    fn new(mark: Mark, text: impl Into<String>) -> Self {
        Self {
            mark,
            text: text.into(),
        }
    }

    fn good(text: impl Into<String>) -> Self {
        Self::new(Mark::Good, text)
    }

    fn problem(text: impl Into<String>) -> Self {
        Self::new(Mark::Problem, text)
    }

    fn optional(text: impl Into<String>) -> Self {
        Self::new(Mark::Optional, text)
    }
}

/// Run every check.
#[must_use]
pub fn diagnose(paths: &Paths, now: Millis) -> Vec<Check> {
    let (settings, config) = settings(paths);
    let mut checks = vec![settings];
    checks.push(database(paths));
    checks.push(daemon(paths, now));
    checks.push(service());
    checks.push(compositor());
    checks.push(presence(&config));
    checks.push(notifications(paths));
    checks.push(plugin(paths));
    checks
}

fn settings(paths: &Paths) -> (Check, Config) {
    match Config::load(&paths.config_file()) {
        Ok(config) => {
            let titles = if config.store_titles {
                "window titles are stored (store_titles = true)"
            } else {
                "window titles are not stored"
            };
            let source = if paths.config_file().exists() {
                "config.toml"
            } else {
                "defaults"
            };
            let text = format!(
                "settings: {source}; away after {} s; {titles}",
                config.idle_timeout_seconds
            );
            (Check::good(text), config)
        }
        Err(why) => (
            Check::problem(format!("settings: {why}")),
            Config::default(),
        ),
    }
}

fn database(paths: &Paths) -> Check {
    let path = paths.database();
    let reader = match Reader::open(&path) {
        Ok(reader) => reader,
        Err(StoreError::Missing(_)) => {
            return Check::problem(format!(
                "database: none yet at {}; the daemon makes it when it first runs",
                path.display()
            ));
        }
        Err(why) => return Check::problem(format!("database: {why}")),
    };
    match reader.summary() {
        Ok(summary) => {
            let since = summary
                .first_day
                .map_or_else(String::new, |day| format!(", since {day}"));
            Check::good(format!(
                "database: {} ({} spans{since})",
                path.display(),
                summary.spans
            ))
        }
        Err(why) => Check::problem(format!("database: {why}")),
    }
}

fn daemon(paths: &Paths, now: Millis) -> Check {
    if !RunLock::is_held(&paths.lock_file()) {
        return Check::problem(
            "daemon: not running. Start it with: systemctl --user enable --now steward",
        );
    }
    let pid =
        RunLock::holder(&paths.lock_file()).map_or_else(String::new, |pid| format!(" (pid {pid})"));
    match status::read(&paths.status_file()) {
        Ok(Some(status)) if !status.is_stale(now) => {
            let ago = (now / SECOND).saturating_sub(i64::try_from(status.updated).unwrap_or(0));
            Check::good(format!("daemon: running{pid}; status written {ago} s ago"))
        }
        Ok(_) => Check::problem(format!(
            "daemon: running{pid}, but its status file at {} is missing or old",
            paths.status_file().display()
        )),
        Err(why) => Check::problem(format!("daemon: running{pid}, but {why}")),
    }
}

fn service() -> Check {
    let ask = |verb: &str| {
        Command::new("systemctl")
            .args(["--user", verb, "steward.service"])
            .output()
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    match (ask("is-enabled"), ask("is-active")) {
        (Ok(enabled), Ok(active)) if enabled == "enabled" => {
            Check::good(format!("service: steward.service is {active} and enabled"))
        }
        (Ok(enabled), Ok(active)) => Check::optional(format!(
            "service: steward.service is {active} and {enabled}; install.sh sets it up"
        )),
        _ => Check::optional("service: systemctl could not be asked (no systemd user session?)"),
    }
}

fn compositor() -> Check {
    let Some(locator) = Locator::from_process() else {
        return Check::problem("Hyprland: XDG_RUNTIME_DIR is not set, so it cannot be found");
    };
    match hyprland::probe(&locator) {
        Ok(probe) => {
            let focus = probe.focused.map_or_else(
                || "nothing has focus".to_string(),
                |app| format!("{app} has focus"),
            );
            let lock = match probe.lock {
                Ok(true) => "the session is locked".to_string(),
                Ok(false) => "locking is detected (the session is not locked)".to_string(),
                Err(why) => format!("locking cannot be detected ({why})"),
            };
            Check::good(format!(
                "Hyprland: answers at {}; {focus}; {lock}",
                probe.instance.display()
            ))
        }
        Err(why) => Check::problem(format!(
            "Hyprland: not reachable ({why}); looked in {}",
            hyprland::describe(&locator).to_string_lossy()
        )),
    }
}

fn presence(config: &Config) -> Check {
    let timeout = Duration::from_secs(config.idle_timeout_seconds);
    match idle::probe(timeout) {
        Ok(()) => Check::good(format!(
            "presence: the compositor offers ext-idle-notify-v1; away after {} s without input",
            config.idle_timeout_seconds
        )),
        Err(why) => Check::optional(format!(
            "presence: {why}. You would be counted as present whenever a window has focus"
        )),
    }
}

fn notifications(paths: &Paths) -> Check {
    let limits = Limits::load(&paths.limits_file());
    let has_program = std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|dir| dir.join("notify-send").is_file())
    });
    match (limits, has_program) {
        (Err(why), _) => Check::problem(format!("limits: {why}")),
        (Ok(limits), true) => Check::good(format!(
            "limits: {} set; notify-send is there to announce them",
            limits.iter().count()
        )),
        (Ok(limits), false) => Check::new(
            if limits.is_empty() {
                Mark::Optional
            } else {
                Mark::Problem
            },
            "limits: notify-send is not installed, so no limit can be announced (libnotify)",
        ),
    }
}

/// Whether Omarchy's shell settings name the plugin, which is how a
/// third-party plugin is enabled.
fn enabled_in(shell_json: &Path) -> bool {
    let mut text = String::new();
    std::fs::File::open(shell_json)
        .and_then(|file| file.take(MAX_SHELL_JSON).read_to_string(&mut text))
        .is_ok()
        && text.contains("\"steward\"")
}

fn plugin(paths: &Paths) -> Check {
    let Some(config_home) = paths.config_dir().parent() else {
        return Check::optional("plugin: cannot tell where Omarchy keeps its plugins");
    };
    let omarchy = config_home.join("omarchy");
    let link = omarchy.join("plugins/steward");
    if !link.join("manifest.json").is_file() {
        return Check::optional(
            "plugin: not linked into Omarchy's shell (install.sh does that); the bar widget is optional",
        );
    }
    if enabled_in(&omarchy.join("shell.json")) {
        Check::good("plugin: linked and enabled in the bar")
    } else {
        Check::optional("plugin: linked; turn it on with: omarchy plugin enable steward")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::Env;
    use crate::span::Span;
    use crate::store::Store;
    use crate::time::Day;

    fn paths_in(dir: &Path) -> Paths {
        Paths::resolve(&Env {
            home: Some(dir.join("home").into()),
            xdg_data_home: Some(dir.join("data").into()),
            xdg_config_home: Some(dir.join("config").into()),
            xdg_runtime_dir: Some(dir.join("run").into()),
            steward_runtime_dir: None,
        })
        .unwrap()
    }

    #[test]
    fn no_database_is_said_with_where_it_will_be() {
        let dir = tempfile::tempdir().unwrap();
        let check = database(&paths_in(dir.path()));
        assert_eq!(check.mark, Mark::Problem);
        assert!(check.text.contains("none yet"), "{}", check.text);
    }

    #[test]
    fn a_database_is_described_by_its_spans_and_its_first_day() {
        let dir = tempfile::tempdir().unwrap();
        let paths = paths_in(dir.path());
        let store = Store::open(&paths.database()).unwrap();
        let span = Span {
            app: "kitty".into(),
            title: None,
            start: 0,
            end: SECOND,
        };
        store
            .insert(&span, Day::parse("2026-10-03").unwrap())
            .unwrap();
        let check = database(&paths);
        assert_eq!(check.mark, Mark::Good);
        assert!(
            check.text.contains("1 spans, since 2026-10-03"),
            "{}",
            check.text
        );
    }

    #[test]
    fn a_daemon_that_is_not_running_says_how_to_start_it() {
        let dir = tempfile::tempdir().unwrap();
        let check = daemon(&paths_in(dir.path()), 0);
        assert_eq!(check.mark, Mark::Problem);
        assert!(check.text.contains("systemctl --user enable --now steward"));
    }

    #[test]
    fn the_plugin_is_linked_then_enabled() {
        let dir = tempfile::tempdir().unwrap();
        let paths = paths_in(dir.path());
        assert_eq!(plugin(&paths).mark, Mark::Optional);
        let plugin_dir = dir.path().join("config/omarchy/plugins/steward");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(plugin_dir.join("manifest.json"), "{}").unwrap();
        let linked = plugin(&paths);
        assert!(
            linked.text.contains("omarchy plugin enable steward"),
            "{}",
            linked.text
        );
        std::fs::write(
            dir.path().join("config/omarchy/shell.json"),
            r#"{"bar":{"layout":{"right":[{"id":"steward"}]}}}"#,
        )
        .unwrap();
        assert_eq!(
            plugin(&paths),
            Check::good("plugin: linked and enabled in the bar")
        );
    }

    #[test]
    fn broken_settings_are_a_problem_that_names_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let paths = paths_in(dir.path());
        std::fs::create_dir_all(paths.config_dir()).unwrap();
        std::fs::write(paths.config_file(), "idle = 5").unwrap();
        let (check, config) = settings(&paths);
        assert_eq!(check.mark, Mark::Problem);
        assert!(check.text.contains("config.toml"), "{}", check.text);
        assert_eq!(config, Config::default());
    }

    #[test]
    fn default_settings_say_that_titles_are_not_stored() {
        let dir = tempfile::tempdir().unwrap();
        let (check, _) = settings(&paths_in(dir.path()));
        assert_eq!(check.mark, Mark::Good);
        assert!(
            check.text.contains("window titles are not stored"),
            "{}",
            check.text
        );
    }
}
