//! Finding a global rule's tool, running its commands from the home folder,
//! and reading the cache path it prints.

use crate::rules::{CheckSpec, Global, MISE_TOOLS_RULE_ID};
use crate::run::{self, Program};
use regex::Regex;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long a command that only prints a path may take.
const LOOKUP: Duration = Duration::from_secs(30);
/// How long a check may take.
const CHECK: Duration = Duration::from_secs(120);
/// The most lines of a check's output looked at.
const MAX_LINES: usize = 100_000;
/// The most `": "` splits tried when finding a file in a check's line.
const MAX_SPLITS: usize = 64;

/// The environment a global scan reads: the process's, or one a test gives.
#[derive(Debug, Clone, Default)]
pub(crate) struct Env {
    pub vars: Option<Vec<(String, String)>>,
}

impl Env {
    pub(crate) fn var(&self, name: &str) -> Option<String> {
        let value = match &self.vars {
            Some(vars) => vars
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone()),
            None => std::env::var(name).ok(),
        };
        value.filter(|value| !value.is_empty())
    }

    fn path(&self) -> Option<std::ffi::OsString> {
        self.var("PATH").map(std::ffi::OsString::from)
    }
}

/// How to run a tool: the words that replace its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Tool {
    pub argv: Vec<String>,
    pub display: Vec<String>,
}

/// Runs the tool through `mise exec` when mise provides it, else from `PATH`
/// without mise's shims. `None` when it is not installed.
pub(crate) fn resolve(name: &str, home: &Path, env: &Env) -> Option<Tool> {
    let path = env.path();
    if name != "mise"
        && let Some(mise) = run::find_on_path("mise", path.as_deref())
    {
        let mise = mise.display().to_string();
        let which = [mise.clone(), "which".to_owned(), name.to_owned()];
        if run::run(Program::new(&which, home, LOOKUP)).is_ok_and(|output| output.success()) {
            let tail = ["exec".to_owned(), "--".to_owned(), name.to_owned()];
            return Some(Tool {
                argv: std::iter::once(mise).chain(tail.iter().cloned()).collect(),
                display: std::iter::once("mise".to_owned()).chain(tail).collect(),
            });
        }
    }
    let found = run::find_on_path(name, path.as_deref())?;
    Some(Tool {
        argv: vec![found.display().to_string()],
        display: vec![name.to_owned()],
    })
}

/// A rule's command with the tool's words in place of its name: the argv to
/// run, and the same for people to read.
pub(crate) fn command(tool: &Tool, text: &str) -> (Vec<String>, String) {
    let rest: Vec<String> = text.split_whitespace().skip(1).map(str::to_owned).collect();
    let argv = tool
        .argv
        .iter()
        .cloned()
        .chain(rest.iter().cloned())
        .collect();
    let display: Vec<String> = tool.display.iter().cloned().chain(rest).collect();
    (argv, display.join(" "))
}

/// Runs a lookup command from `home` and returns what it printed, or why not.
fn lookup(argv: &[String], home: &Path) -> Result<String, String> {
    let output = run::run(Program::new(argv, home, LOOKUP)).map_err(|error| error.to_string())?;
    if !output.success() {
        return Err(format!(
            "exited with {:?}: {}",
            output.code,
            output.last_error_line()
        ));
    }
    Ok(output.stdout_text())
}

/// The cache folder of a rule, with any note on how it was found.
pub(crate) fn cache_path(
    rule: &Global,
    tool: &Tool,
    home: &Path,
    env: &Env,
) -> Result<(PathBuf, Option<String>), String> {
    let mut note = None;
    let base = if rule.id == MISE_TOOLS_RULE_ID && rule.tool == "mise" && !rule.delete_contents {
        match mise_installs(tool, home, env) {
            Ok(dir) => return Ok((dir, None)),
            Err(why) => {
                note = Some(format!(
                    "the path is the rule's default: cannot read mise's installs folder: {why}"
                ));
                base_path(rule, tool, home, env)?
            }
        }
    } else {
        base_path(rule, tool, home, env)?
    };
    let path = if rule.path_subdir.is_empty() {
        base
    } else {
        base.join(&rule.path_subdir)
    };
    Ok((path, note))
}

fn base_path(rule: &Global, tool: &Tool, home: &Path, env: &Env) -> Result<PathBuf, String> {
    if !rule.path_env.is_empty()
        && let Some(dir) = env.var(&rule.path_env)
    {
        if !dir.starts_with('/') {
            return Err(format!(
                "{} is {dir:?}, which is not an absolute path",
                rule.path_env
            ));
        }
        return Ok(PathBuf::from(dir));
    }
    if let Some(rest) = rule.path.strip_prefix("~/") {
        return Ok(home.join(rest));
    }
    if rule.path.starts_with('/') {
        return Ok(PathBuf::from(&rule.path));
    }
    let (argv, _) = command(tool, &rule.path);
    let printed = lookup(&argv, home).map_err(|why| format!("the path command failed: {why}"))?;
    let path = printed_path(&printed, rule).map_err(|why| format!("the path command {why}"))?;
    let path = if !rule.path_zon_field.is_empty() && !path.is_empty() && !path.starts_with('/') {
        // Zig prints a path inside its working folder relative to it.
        home.join(path)
    } else {
        PathBuf::from(path)
    };
    if !path.is_absolute() {
        return Err(format!(
            "the path command printed {}, which is not an absolute path",
            path.display()
        ));
    }
    Ok(path)
}

/// `$MISE_INSTALLS_DIR`, or `installs` in the data folder `mise doctor` names.
fn mise_installs(tool: &Tool, home: &Path, env: &Env) -> Result<PathBuf, String> {
    if let Some(dir) = env.var("MISE_INSTALLS_DIR") {
        let dir = dir
            .strip_prefix("~/")
            .map_or_else(|| PathBuf::from(&dir), |rest| home.join(rest));
        if !dir.is_absolute() {
            return Err("MISE_INSTALLS_DIR is not an absolute path".to_owned());
        }
        return Ok(dir);
    }
    let (argv, _) = command(tool, "mise doctor --json");
    let output = run::run(Program::new(&argv, home, LOOKUP)).map_err(|error| error.to_string())?;
    // mise doctor exits 1 when it finds a problem, and still prints its report.
    if !output.success() && output.code != Some(1) {
        return Err(format!("mise doctor failed: {}", output.last_error_line()));
    }
    let report: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("mise doctor printed invalid JSON: {error}"))?;
    let data = report
        .get("dirs")
        .and_then(|dirs| dirs.get("data"))
        .and_then(serde_json::Value::as_str)
        .filter(|data| data.starts_with('/'))
        .ok_or_else(|| "mise doctor printed no absolute data folder".to_owned())?;
    Ok(Path::new(data).join("installs"))
}

/// The path text in a path command's output: a JSON field, a ZON field, the
/// text after a label, or the last line.
pub(crate) fn printed_path(out: &str, rule: &Global) -> Result<String, String> {
    if !rule.path_field.is_empty() {
        let value: serde_json::Value =
            serde_json::from_str(out).map_err(|error| format!("printed invalid JSON: {error}"))?;
        return value
            .get(&rule.path_field)
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| format!("printed no string field {:?}", rule.path_field));
    }
    if !rule.path_zon_field.is_empty() {
        return zon_field(out, &rule.path_zon_field);
    }
    if !rule.path_label.is_empty() {
        return labeled_path(out, &rule.path_label);
    }
    Ok(run::last_line(out))
}

/// The string value of `.field = "..."` in ZON that `zig env` prints. Only
/// plain strings with `\\`, `\"`, `\n` and `\t` escapes are read.
fn zon_field(out: &str, field: &str) -> Result<String, String> {
    let marker = format!(".{field} = \"");
    let start = out
        .find(&marker)
        .and_then(|index| index.checked_add(marker.len()))
        .ok_or_else(|| format!("printed no {field} field"))?;
    let rest = out.get(start..).unwrap_or_default();
    let mut value = String::new();
    let mut chars = rest.chars();
    for _ in 0..rest.len() {
        match chars.next() {
            Some('"') => return Ok(value),
            Some('\\') => match chars.next() {
                Some('n') => value.push('\n'),
                Some('t') => value.push('\t'),
                Some(other @ ('\\' | '"' | '\'')) => value.push(other),
                _ => return Err(format!("printed a {field} with an escape this cannot read")),
            },
            Some(other) => value.push(other),
            None => break,
        }
    }
    Err(format!("printed an unfinished {field}"))
}

/// The text after `label: ` on the lines that hold it. Two different paths,
/// or a label with no path, is an error: which one the tool means is unclear.
fn labeled_path(out: &str, label: &str) -> Result<String, String> {
    let marker = format!("{label}: ");
    let mut path: Option<String> = None;
    for line in out.lines().take(MAX_LINES) {
        let Some((_, after)) = line.split_once(&marker) else {
            continue;
        };
        let after = after.trim();
        if after.is_empty() {
            return Err(format!("printed no path after {marker:?}"));
        }
        if path
            .as_deref()
            .is_some_and(|known| known.trim_end_matches('/') != after.trim_end_matches('/'))
        {
            return Err(format!("printed more than one path for {marker:?}"));
        }
        path = Some(after.to_owned());
    }
    path.ok_or_else(|| format!("printed no line with {marker:?}"))
}

/// What a check said: nothing, or why the rule is refused and the files that
/// made it so (with `~` for the home folder).
pub(crate) fn check(spec: &CheckSpec, tool: &Tool, home: &Path) -> Option<(String, Vec<String>)> {
    let (argv, display) = command(tool, &spec.check);
    let env: Vec<(String, String)> = spec
        .check_env
        .iter()
        .filter_map(|pair| pair.split_once('='))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect();
    let program = Program {
        argv: &argv,
        dir: home,
        env: &env,
        env_remove: &[],
        stdin: None,
        timeout: CHECK,
    };
    let output = match run::run(program) {
        Ok(output) if output.success() => output,
        Ok(output) => {
            return Some((
                format!("{display} failed: {}", output.last_error_line()),
                Vec::new(),
            ));
        }
        Err(error) => return Some((format!("{display} failed: {error}"), Vec::new())),
    };
    let text = format!(
        "{}\n{}",
        output.stdout_text(),
        String::from_utf8_lossy(&output.stderr)
    );
    judge(spec, &display, &strip_ansi(&text), home)
}

fn strip_ansi(text: &str) -> String {
    Regex::new("\x1b\\[[0-9;]*[A-Za-z]").map_or_else(
        |_| text.to_owned(),
        |pattern| pattern.replace_all(text, "").into_owned(),
    )
}

/// Applies a check's `require` and `refuse` patterns to its output.
fn judge(
    spec: &CheckSpec,
    display: &str,
    text: &str,
    home: &Path,
) -> Option<(String, Vec<String>)> {
    let lines: Vec<&str> = text.lines().take(MAX_LINES).collect();
    if !spec.require.is_empty() {
        let Ok(pattern) = Regex::new(&spec.require) else {
            return Some(("the require pattern is invalid".to_owned(), Vec::new()));
        };
        match lines.iter().filter(|line| pattern.is_match(line)).count() {
            1 => {}
            0 => {
                return Some((
                    format!("{display} printed no line that matches {}", spec.require),
                    Vec::new(),
                ));
            }
            _ => {
                return Some((
                    format!(
                        "{display} printed more than one line that matches {}",
                        spec.require
                    ),
                    Vec::new(),
                ));
            }
        }
    }
    if spec.refuse.is_empty() {
        return None;
    }
    let Ok(pattern) = Regex::new(&spec.refuse) else {
        return Some(("the refuse pattern is invalid".to_owned(), Vec::new()));
    };
    let reason = if spec.refuse_reason.is_empty() {
        "the check refused this rule"
    } else {
        spec.refuse_reason.as_str()
    };
    let mut files: Vec<String> = Vec::new();
    for line in &lines {
        let Some(found) = pattern.captures(line) else {
            continue;
        };
        let Some(text) = found.name("path") else {
            return Some((format!("{reason}: {}", line.trim()), Vec::new()));
        };
        if let Some(file) = reported_file(text.as_str(), home)
            && !files.contains(&file)
        {
            files.push(file);
        }
    }
    if files.is_empty() {
        return None;
    }
    files.sort();
    Some((format!("{reason}: {}", files.len()), files))
}

/// The file a check's message names, when it exists, as `~/...`. The text
/// may run on after the path (`path: error`), so each `": "` is tried as the
/// end. Text that is not a path counts as it is; a path that is not there
/// does not count, since mise reports configs it knows are gone.
fn reported_file(text: &str, home: &Path) -> Option<String> {
    let text = text.trim();
    if !text.starts_with("~/") && !text.starts_with('/') {
        return Some(text.to_owned());
    }
    let mut ends: Vec<usize> = text
        .match_indices(": ")
        .map(|(index, _)| index)
        .take(MAX_SPLITS)
        .collect();
    ends.push(text.len());
    for end in ends {
        let candidate = text.get(..end).unwrap_or_default();
        let path = candidate
            .strip_prefix("~/")
            .map_or_else(|| PathBuf::from(candidate), |rest| home.join(rest));
        let present = match std::fs::metadata(&path) {
            Ok(_) => true,
            Err(error) => error.kind() == std::io::ErrorKind::PermissionDenied,
        };
        if present {
            return Some(tilde(&path, home));
        }
    }
    None
}

/// `path` with the home folder written as `~`.
pub(crate) fn tilde(path: &Path, home: &Path) -> String {
    path.strip_prefix(home).map_or_else(
        |_| path.display().to_string(),
        |rest| format!("~/{}", rest.display()),
    )
}

/// What `mise ls --prunable --json` says a prune would remove: names with
/// versions, and their install folders.
pub(crate) fn targets(
    rule: &Global,
    tool: &Tool,
    home: &Path,
) -> Result<(Vec<String>, Vec<PathBuf>), String> {
    let (argv, _) = command(tool, &rule.targets);
    let printed = lookup(&argv, home)?;
    let listed: std::collections::BTreeMap<String, Vec<serde_json::Value>> =
        serde_json::from_str(&printed).map_err(|error| format!("invalid JSON: {error}"))?;
    let mut names = Vec::new();
    let mut paths = Vec::new();
    for (name, items) in &listed {
        for item in items {
            let version = item.get("version").and_then(serde_json::Value::as_str);
            let install = item.get("install_path").and_then(serde_json::Value::as_str);
            match (version, install) {
                (Some(version), Some(install))
                    if !version.is_empty() && install.starts_with('/') =>
                {
                    names.push(format!("{name}@{version}"));
                    paths.push(PathBuf::from(install));
                }
                _ => return Err(format!("{name} has no version or absolute install_path")),
            }
        }
    }
    Ok((names, paths))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(text: &str) -> Global {
        let rules = crate::rules::Rules::with_text(text).unwrap();
        rules.global.last().unwrap().clone()
    }

    #[test]
    fn printed_paths_are_read_by_field_label_and_line() {
        let json = rule(
            "[[global]]\nid = \"z\"\ntool = \"deno\"\npath = \"deno info --json\"\npath_field = \"npmCache\"\ndelete_contents = true\nkind = \"clear\"",
        );
        assert_eq!(
            printed_path("{\"npmCache\":\"/c/npm\"}", &json).unwrap(),
            "/c/npm"
        );
        assert!(printed_path("{}", &json).is_err());
        let label = rule(
            "[[global]]\nid = \"z\"\ntool = \"dotnet\"\npath = \"dotnet x\"\npath_label = \"global-packages\"\nclean = \"dotnet y\"\nkind = \"clear\"",
        );
        assert_eq!(
            printed_path("info : global-packages: /n/p/\n", &label).unwrap(),
            "/n/p/"
        );
        assert!(printed_path("global-packages: /a\nglobal-packages: /b\n", &label).is_err());
        let zon = rule(
            "[[global]]\nid = \"z\"\ntool = \"zig\"\npath = \"zig env\"\npath_zon_field = \"global_cache_dir\"\ndelete_contents = true\nkind = \"clear\"",
        );
        assert_eq!(
            printed_path(
                ".{\n    .global_cache_dir = \"/h/.cache/z\\\\ig\",\n}\n",
                &zon
            )
            .unwrap(),
            "/h/.cache/z\\ig"
        );
        let plain = rule(
            "[[global]]\nid = \"z\"\ntool = \"uv\"\npath = \"uv cache dir\"\nclean = \"uv cache prune\"\nkind = \"prune\"",
        );
        assert_eq!(
            printed_path("noise\n/u/cache\n", &plain).unwrap(),
            "/u/cache"
        );
    }

    #[test]
    fn checks_require_one_line_and_refuse_by_pattern() {
        let dir = tempfile::tempdir().unwrap();
        let spec = CheckSpec {
            check: "bun --version".to_owned(),
            require: "^[0-9]+\\.[0-9]+\\.[0-9]+".to_owned(),
            refuse: "^(0\\.|1\\.[0-3]\\.)".to_owned(),
            refuse_reason: "too old".to_owned(),
            ..CheckSpec::default()
        };
        assert_eq!(judge(&spec, "bun --version", "1.4.4\n", dir.path()), None);
        assert_eq!(
            judge(&spec, "bun --version", "1.2.0\n", dir.path())
                .unwrap()
                .0,
            "too old: 1.2.0"
        );
        assert!(judge(&spec, "bun --version", "nothing\n", dir.path()).is_some());

        let config = dir.path().join("app/mise.toml");
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        std::fs::write(&config, "").unwrap();
        let mise = CheckSpec {
            check: "mise prune".to_owned(),
            refuse: "error loading tracked config file (?P<path>.+)$".to_owned(),
            refuse_reason: "tracked configs that mise cannot load".to_owned(),
            ..CheckSpec::default()
        };
        let output = "error loading tracked config file ~/app/mise.toml: bad toml\nerror loading tracked config file ~/gone.toml\n";
        let (why, files) = judge(&mise, "mise prune", output, dir.path()).unwrap();
        assert_eq!(why, "tracked configs that mise cannot load: 1");
        assert_eq!(files, vec!["~/app/mise.toml".to_owned()]);
        assert_eq!(strip_ansi("\x1b[31mred\x1b[0m"), "red");
    }

    #[test]
    fn a_command_takes_the_tool_words() {
        let tool = Tool {
            argv: vec![
                "/usr/bin/mise".into(),
                "exec".into(),
                "--".into(),
                "uv".into(),
            ],
            display: vec!["mise".into(), "exec".into(), "--".into(), "uv".into()],
        };
        let (argv, display) = command(&tool, "uv cache prune");
        assert_eq!(
            argv,
            vec!["/usr/bin/mise", "exec", "--", "uv", "cache", "prune"]
        );
        assert_eq!(display, "mise exec -- uv cache prune");
    }
}
