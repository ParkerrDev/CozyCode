//! The rules file: which folders in a project are caches, how long a project
//! must be quiet, and the shared caches outside projects.
//!
//! The format is Plonge's. The defaults are Plonge's own `default.toml`,
//! vendored unchanged, and a person's file (steward passes
//! `~/.config/steward/caches.toml`) adds to them: its `names` and `skip`
//! join the defaults, a `beside` or `refuse_inside` entry replaces the default
//! for that name, and a global rule replaces the default rule with its `id`.

use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;

/// Plonge's default rules, as Plonge ships them.
pub const DEFAULT_RULES: &str = include_str!("../rules/default.toml");

/// The id of the built-in rule for old entries in the temporary directory.
pub const TMPDIR_RULE_ID: &str = "tmpdir";
/// The id of Plonge's built-in Xcode rule, reserved although it is left out.
const XCODE_RULE_ID: &str = "xcode-derived-data";
/// The id of the rule for mise's installed tool versions.
pub const MISE_TOOLS_RULE_ID: &str = "mise-tools";

/// The longest period a rules file may set, in hours: over a century.
const MAX_HOURS: f64 = 1_000_000.0;
/// The most entries any one list in a rules file may hold.
const MAX_LIST: usize = 4_096;

/// Folders that hold a project's history, which no rule may call a cache.
const VERSION_CONTROL: [&str; 4] = [".git", ".hg", ".jj", ".svn"];

/// Why a rules file was not used.
#[derive(Debug, thiserror::Error)]
pub enum RulesError {
    #[error("{0}: {1}")]
    Read(String, std::io::Error),
    #[error("{0}: {1}")]
    Syntax(String, toml::de::Error),
    #[error("{0}: {1}")]
    Invalid(String, String),
}

/// Whether a global rule uses the tool's own policy or takes everything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum GlobalKind {
    /// Selects unused or stale data by the tool's policy.
    Prune,
    /// Can remove cached data still in use.
    Clear,
}

/// A command that must succeed, and change nothing, before a global rule is
/// offered, with the patterns its output must pass.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CheckSpec {
    pub check: String,
    pub check_env: Vec<String>,
    pub refuse: String,
    pub refuse_reason: String,
    pub require: String,
}

/// A cache outside any project, which a tool's own command cleans or whose
/// contents are emptied. The fields are Plonge's; see its rule reference.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Global {
    pub id: String,
    pub tool: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub path_env: String,
    #[serde(default)]
    pub path_label: String,
    #[serde(default)]
    pub path_zon_field: String,
    #[serde(default)]
    pub path_field: String,
    #[serde(default)]
    pub path_subdir: String,
    #[serde(default)]
    pub clean: String,
    pub kind: GlobalKind,
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub delete_contents: bool,
    #[serde(default)]
    pub refuse_names: Vec<String>,
    #[serde(default)]
    pub keep_names: Vec<String>,
    #[serde(default)]
    pub check: String,
    #[serde(default)]
    pub check_env: Vec<String>,
    #[serde(default)]
    pub refuse: String,
    #[serde(default)]
    pub refuse_reason: String,
    #[serde(default)]
    pub require: String,
    #[serde(default)]
    pub checks: Vec<CheckSpec>,
    #[serde(default)]
    pub targets: String,
}

/// One rules file as written.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct RulesFile {
    names: Vec<String>,
    quiet_hours: Option<f64>,
    tmpdir_age_hours: Option<f64>,
    beside: BTreeMap<String, Vec<String>>,
    refuse_inside: BTreeMap<String, Vec<String>>,
    skip: Vec<String>,
    global: Vec<Global>,
}

/// The rules in force: the defaults with the person's file on top.
#[derive(Debug, Clone, PartialEq)]
pub struct Rules {
    /// Folder names that are caches. A name with `/`, such as
    /// `vendor/bundle`, matches the last names of a path.
    pub names: Vec<String>,
    /// Project files a name needs beside it before it counts.
    pub beside: BTreeMap<String, Vec<String>>,
    /// Paths inside a match that make it refused.
    pub refuse_inside: BTreeMap<String, Vec<String>>,
    /// How long a project must be inactive to be quiet.
    pub quiet_hours: f64,
    /// How long ago an entry of the temporary directory must have changed.
    pub tmpdir_age_hours: f64,
    /// Folder names a walk never enters.
    pub skip: Vec<String>,
    /// The caches outside projects.
    pub global: Vec<Global>,
}

impl Rules {
    /// Plonge's default rules.
    ///
    /// # Errors
    /// Never in practice: the vendored file is checked by the tests.
    pub fn defaults() -> Result<Self, RulesError> {
        let file = parse(DEFAULT_RULES, "default rules")?;
        let empty = Self {
            names: Vec::new(),
            beside: BTreeMap::new(),
            refuse_inside: BTreeMap::new(),
            quiet_hours: 24.0,
            tmpdir_age_hours: 24.0,
            skip: Vec::new(),
            global: Vec::new(),
        };
        Ok(empty.merge(file))
    }

    /// The defaults with the file at `path` on top. A missing file gives the
    /// defaults.
    ///
    /// # Errors
    /// When the file cannot be read or is not a valid rules file.
    pub fn load(path: &Path) -> Result<Self, RulesError> {
        let rules = Self::defaults()?;
        let name = path.display().to_string();
        match std::fs::read_to_string(path) {
            Ok(text) => Ok(rules.merge(parse(&text, &name)?)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(rules),
            Err(error) => Err(RulesError::Read(name, error)),
        }
    }

    /// The defaults with `text`, a rules file, on top.
    ///
    /// # Errors
    /// When `text` is not a valid rules file.
    pub fn with_text(text: &str) -> Result<Self, RulesError> {
        Ok(Self::defaults()?.merge(parse(text, "rules")?))
    }

    fn merge(mut self, file: RulesFile) -> Self {
        for name in file.names {
            if !self.names.contains(&name) {
                self.names.push(name);
            }
        }
        for name in file.skip {
            if !self.skip.contains(&name) {
                self.skip.push(name);
            }
        }
        self.beside.extend(file.beside);
        self.refuse_inside.extend(file.refuse_inside);
        if let Some(hours) = file.quiet_hours {
            self.quiet_hours = hours;
        }
        if let Some(hours) = file.tmpdir_age_hours {
            self.tmpdir_age_hours = hours;
        }
        for rule in file.global {
            match self.global.iter_mut().find(|known| known.id == rule.id) {
                Some(known) => *known = rule,
                None => self.global.push(rule),
            }
        }
        self.names.sort();
        self.skip.sort();
        self
    }

    /// The rule a folder matches. `rel` is its path below the project, with
    /// `/` between names; `has(dir, marker)` says whether the folder `dir`
    /// (below the project, `""` for the project) holds an entry named, or
    /// matching, `marker`. Returns the matched name and the rule in words,
    /// such as `target beside Cargo.toml`.
    pub fn matches(&self, rel: &str, has: impl Fn(&str, &str) -> bool) -> Option<(String, String)> {
        for name in &self.names {
            let Some(dir) = holder(rel, name) else {
                continue;
            };
            let Some(markers) = self.beside.get(name) else {
                return Some((name.clone(), name.clone()));
            };
            if let Some(marker) = markers.iter().find(|marker| has(dir, marker)) {
                return Some((name.clone(), format!("{name} beside {marker}")));
            }
        }
        None
    }

    /// The quiet period in seconds.
    #[must_use]
    pub fn quiet_seconds(&self) -> i64 {
        hours_to_seconds(self.quiet_hours)
    }

    /// The temporary directory's age in seconds.
    #[must_use]
    pub fn tmpdir_age_seconds(&self) -> i64 {
        hours_to_seconds(self.tmpdir_age_hours)
    }
}

/// Hours as whole seconds. Parsing keeps hours within `0..=MAX_HOURS`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the value is clamped to 0..=3.6e9 first, which fits an i64"
)]
fn hours_to_seconds(hours: f64) -> i64 {
    if !hours.is_finite() {
        return 0;
    }
    (hours.clamp(0.0, MAX_HOURS) * 3_600.0).round() as i64
}

/// The part of `rel` before `name`, when `rel` ends with `name`.
fn holder<'a>(rel: &'a str, name: &str) -> Option<&'a str> {
    if rel == name {
        return Some("");
    }
    let dir = rel.strip_suffix(name)?.strip_suffix('/')?;
    (!dir.is_empty()).then_some(dir)
}

fn parse(text: &str, name: &str) -> Result<RulesFile, RulesError> {
    let file: RulesFile =
        toml::from_str(text).map_err(|error| RulesError::Syntax(name.to_owned(), error))?;
    validate(&file).map_err(|why| RulesError::Invalid(name.to_owned(), why))?;
    Ok(file)
}

fn validate(file: &RulesFile) -> Result<(), String> {
    if file.names.len() > MAX_LIST || file.skip.len() > MAX_LIST || file.global.len() > MAX_LIST {
        return Err(format!("a list holds more than {MAX_LIST} entries"));
    }
    for name in &file.names {
        if name.split('/').any(|part| VERSION_CONTROL.contains(&part)) {
            return Err(format!(
                "{name:?} holds version control data and cannot be a cache"
            ));
        }
        if !valid_path_of_names(name) {
            return Err(format!("invalid name {name:?}"));
        }
    }
    for (name, markers) in &file.beside {
        if let Some(marker) = markers.iter().find(|marker| !valid_pattern(marker)) {
            return Err(format!(
                "beside {name}: invalid project file pattern {marker:?}"
            ));
        }
    }
    for (name, paths) in &file.refuse_inside {
        if let Some(path) = paths.iter().find(|path| !valid_inside_path(path)) {
            return Err(format!("refuse_inside {name}: invalid path {path:?}"));
        }
    }
    if let Some(name) = file.skip.iter().find(|name| !valid_name(name)) {
        return Err(format!("invalid skip name {name:?}"));
    }
    validate_hours(file.quiet_hours, "quiet_hours")?;
    validate_hours(file.tmpdir_age_hours, "tmpdir_age_hours")?;
    if file.tmpdir_age_hours.is_some_and(|hours| hours <= 0.0) {
        return Err("tmpdir_age_hours must be positive".to_owned());
    }
    let mut seen: Vec<&str> = Vec::new();
    for rule in &file.global {
        validate_global(rule)?;
        if seen.contains(&rule.id.as_str()) {
            return Err(format!("global rule {:?} appears twice", rule.id));
        }
        seen.push(&rule.id);
    }
    Ok(())
}

fn validate_hours(hours: Option<f64>, key: &str) -> Result<(), String> {
    match hours {
        Some(value) if !(0.0..=MAX_HOURS).contains(&value) => {
            Err(format!("{key} must be between 0 and {MAX_HOURS}"))
        }
        _ => Ok(()),
    }
}

fn validate_global(rule: &Global) -> Result<(), String> {
    let id = &rule.id;
    let fail = |why: &str| Err(format!("global rule {id:?}: {why}"));
    if id.is_empty() {
        return Err("a global rule has no id".to_owned());
    }
    if id == TMPDIR_RULE_ID || id == XCODE_RULE_ID {
        return fail("the id is reserved for a built-in rule");
    }
    if rule.tool.split_whitespace().count() != 1 || rule.tool.contains('/') {
        return fail("tool must be one command name");
    }
    if !rule.fixed_path() && !rule.starts_with_tool(&rule.path) {
        return fail("path must be an absolute path, a ~/ path, or a command of the tool");
    }
    validate_path_keys(rule).or_else(|why| fail(&why))?;
    validate_names(rule).or_else(|why| fail(&why))?;
    if rule.delete_contents {
        if !rule.clean.is_empty() {
            return fail("use clean or delete_contents, not both");
        }
        if rule.kind != GlobalKind::Clear {
            return fail("delete_contents needs kind clear");
        }
        if !rule.targets.is_empty() {
            return fail("targets does not apply with delete_contents");
        }
    } else if !rule.starts_with_tool(&rule.clean) {
        return fail("clean must be a command of the tool");
    }
    if !rule.targets.is_empty() && !rule.starts_with_tool(&rule.targets) {
        return fail("targets must be a command of the tool");
    }
    validate_checks(rule).or_else(|why| fail(&why))
}

fn validate_path_keys(rule: &Global) -> Result<(), String> {
    let keys = [&rule.path_label, &rule.path_field, &rule.path_zon_field]
        .iter()
        .filter(|key| !key.is_empty())
        .count();
    if keys > 1 {
        return Err("set only one of path_label, path_field and path_zon_field".to_owned());
    }
    if keys == 1 && rule.fixed_path() {
        return Err("a path key needs a path command".to_owned());
    }
    if rule.path_label.contains(['\r', '\n']) {
        return Err("path_label must be one line".to_owned());
    }
    if !rule.path_zon_field.is_empty() && !valid_identifier(&rule.path_zon_field) {
        return Err("path_zon_field is not a field name".to_owned());
    }
    if !rule.path_subdir.is_empty() && !valid_path_of_names(&rule.path_subdir) {
        return Err("path_subdir must be a relative path of folder names".to_owned());
    }
    if !rule.path_env.is_empty() && (!valid_identifier(&rule.path_env) || !rule.fixed_path()) {
        return Err(
            "path_env must be a variable name, with a fixed path as its default".to_owned(),
        );
    }
    Ok(())
}

fn validate_names(rule: &Global) -> Result<(), String> {
    if (!rule.refuse_names.is_empty() || !rule.keep_names.is_empty()) && !rule.delete_contents {
        return Err("refuse_names and keep_names need delete_contents".to_owned());
    }
    match rule
        .refuse_names
        .iter()
        .chain(&rule.keep_names)
        .find(|name| !valid_name(name))
    {
        Some(name) => Err(format!("invalid name {name:?}")),
        None => Ok(()),
    }
}

fn validate_checks(rule: &Global) -> Result<(), String> {
    if rule.check.is_empty() {
        let extra = !rule.refuse.is_empty()
            || !rule.refuse_reason.is_empty()
            || !rule.require.is_empty()
            || !rule.check_env.is_empty()
            || !rule.checks.is_empty();
        if extra {
            return Err(
                "refuse, refuse_reason, require, check_env and checks need check".to_owned(),
            );
        }
        return Ok(());
    }
    for spec in rule.check_specs() {
        if !rule.starts_with_tool(&spec.check) {
            return Err("check must be a command of the tool".to_owned());
        }
        if spec.refuse.is_empty() && !spec.refuse_reason.is_empty() {
            return Err("refuse_reason needs refuse".to_owned());
        }
        for pattern in [&spec.refuse, &spec.require] {
            regex::Regex::new(pattern).map_err(|error| error.to_string())?;
        }
        if spec
            .check_env
            .iter()
            .any(|pair| pair.split_once('=').is_none_or(|(name, _)| name.is_empty()))
        {
            return Err("check_env entries must be NAME=value".to_owned());
        }
    }
    Ok(())
}

impl Global {
    /// The rule's own check, if it has one, and then its further checks.
    #[must_use]
    pub fn check_specs(&self) -> Vec<CheckSpec> {
        if self.check.is_empty() {
            return Vec::new();
        }
        let own = CheckSpec {
            check: self.check.clone(),
            check_env: self.check_env.clone(),
            refuse: self.refuse.clone(),
            refuse_reason: self.refuse_reason.clone(),
            require: self.require.clone(),
        };
        std::iter::once(own)
            .chain(self.checks.iter().cloned())
            .collect()
    }

    /// Whether `path` is a fixed path rather than a command.
    #[must_use]
    pub fn fixed_path(&self) -> bool {
        self.path.starts_with('/') || self.path.starts_with("~/")
    }

    fn starts_with_tool(&self, command: &str) -> bool {
        command.split_whitespace().next() == Some(self.tool.as_str())
    }

    /// Whether the rule applies on Linux.
    #[must_use]
    pub fn on_linux(&self) -> bool {
        self.os.is_empty() || self.os == "linux"
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains('/')
}

fn valid_path_of_names(path: &str) -> bool {
    path.split('/').all(valid_name)
}

/// A project file or path element: a name, or a pattern of `*` and `?`.
/// Character classes are not supported here, unlike in Plonge.
fn valid_pattern(pattern: &str) -> bool {
    valid_name(pattern) && !pattern.contains(['[', ']', '\\'])
}

fn valid_inside_path(path: &str) -> bool {
    !path.is_empty() && path.split('/').all(valid_pattern)
}

fn valid_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first == '_' || first.is_ascii_alphabetic())
        && chars.all(|rest| rest == '_' || rest.is_ascii_alphanumeric())
}

/// Whether a marker or path element is a pattern rather than a name.
#[must_use]
pub fn is_pattern(marker: &str) -> bool {
    marker.contains(['*', '?'])
}

/// Whether `name` matches the pattern `pattern` of `*` and `?`.
#[must_use]
pub fn name_matches(pattern: &str, name: &str) -> bool {
    if is_pattern(pattern) {
        reclaim::guard::glob(pattern, name)
    } else {
        pattern == name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_vendored_defaults_parse() {
        let rules = Rules::defaults().unwrap();
        assert!(rules.names.contains(&"node_modules".to_owned()));
        assert!(rules.skip.contains(&".git".to_owned()));
        assert_eq!(rules.quiet_seconds(), 86_400);
        assert!(rules.global.iter().any(|rule| rule.id == "cargo-registry"));
        assert!(rules.global.iter().any(|rule| !rule.on_linux()));
    }

    #[test]
    fn names_match_beside_their_project_files() {
        let rules = Rules::defaults().unwrap();
        let cargo = |dir: &str, marker: &str| dir == "app" && marker == "Cargo.toml";
        assert_eq!(
            rules.matches("app/target", cargo),
            Some(("target".to_owned(), "target beside Cargo.toml".to_owned()))
        );
        assert_eq!(rules.matches("app/target", |_, _| false), None);
        assert_eq!(
            rules.matches("web/node_modules", |_, _| false).map(|m| m.0),
            Some("node_modules".to_owned())
        );
        let gem = |dir: &str, marker: &str| dir.is_empty() && marker == "Gemfile";
        assert!(rules.matches("vendor/bundle", gem).is_some());
        assert_eq!(rules.matches("xnode_modules", |_, _| false), None);
    }

    #[test]
    fn a_user_file_adds_and_replaces() {
        let rules = Rules::with_text(
            "names = [\".build-cache\"]\nquiet_hours = 72\n[beside]\ntarget = [\"Cargo.toml\"]\n\
             [[global]]\nid = \"uv\"\ntool = \"uv\"\npath = \"uv cache dir\"\nclean = \"uv cache clean\"\nkind = \"clear\"\n",
        )
        .unwrap();
        assert!(rules.names.contains(&".build-cache".to_owned()));
        assert_eq!(rules.quiet_seconds(), 72 * 3_600);
        assert_eq!(rules.beside.get("target").map(Vec::len), Some(1));
        let uv = rules.global.iter().find(|rule| rule.id == "uv").unwrap();
        assert_eq!(uv.kind, GlobalKind::Clear);
    }

    #[test]
    fn bad_files_are_refused_with_the_reason() {
        for text in [
            "names = [\".git\"]",
            "names = [\"../x\"]",
            "unknown = 1",
            "quiet_hours = -1",
            "tmpdir_age_hours = 0",
            "[[global]]\nid = \"tmpdir\"\ntool = \"x\"\npath = \"/x\"\nclean = \"x y\"\nkind = \"prune\"",
            "[[global]]\nid = \"a\"\ntool = \"x\"\npath = \"/x\"\nclean = \"rm -rf /\"\nkind = \"prune\"",
            "[[global]]\nid = \"a\"\ntool = \"x\"\npath = \"/x\"\ndelete_contents = true\nkind = \"prune\"",
            "[[global]]\nid = \"a\"\ntool = \"x\"\npath = \"/x\"\nclean = \"x c\"\nkind = \"prune\"\ncheck = \"x v\"\nrequire = \"(\"",
        ] {
            assert!(Rules::with_text(text).is_err(), "{text}");
        }
    }

    #[test]
    fn a_missing_user_file_gives_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let rules = Rules::load(&dir.path().join("caches.toml")).unwrap();
        assert_eq!(rules, Rules::defaults().unwrap());
    }
}
