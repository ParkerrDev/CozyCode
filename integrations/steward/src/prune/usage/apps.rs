//! `usage.apps`: desktop apps that are never in front.
//!
//! Installed desktop entries (pacman's, Flatpak's, and Omarchy's web apps in
//! `~/.local/share/applications`) are matched to the window classes
//! steward recorded, the way `names.rs` matches them: by the entry's
//! `StartupWMClass` and by its file name. An app with no time in front since
//! the bar, whose program has not been run for as long either, is offered.
//! Never offered: a package another installed package depends on, one
//! Omarchy's install lists name, and anything running now.

use super::machine::{Machine, app_key};
use super::{Bar, Times, day_label, human};
use reclaim::{
    Action, Candidate, Confidence, Context, Evidence, Findings, Item, Kind, Refused, Risk, Scanner,
};
use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The scanner's name.
pub const NAME: &str = "usage.apps";
/// The most desktop entries read from one folder.
const MAX_ENTRIES: usize = 8_000;

/// The `usage.apps` suggester.
#[derive(Debug, Clone)]
pub struct Apps {
    pub machine: Arc<Machine>,
    pub bar: Bar,
}

/// One desktop entry, as much of it as matters here.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    /// The program its `Exec` line runs.
    pub program: Option<String>,
    pub exec: String,
    /// The keys it is matched to window classes by.
    pub keys: Vec<String>,
    pub icon: Option<String>,
}

/// Where an app came from, which says how it is taken away.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Origin {
    Package(String),
    Flatpak { id: String, user: bool },
    WebApp(PathBuf),
}

/// The program an `Exec` line runs: its first word that is not `env` or a
/// variable setting.
fn program_of(exec: &str) -> Option<String> {
    exec.split_whitespace()
        .map(|word| word.trim_matches('"'))
        .find(|word| *word != "env" && !word.contains('=') && !word.starts_with('-'))
        .map(str::to_owned)
}

/// The entry in `text`, at `path`, when it is an app a person launches.
#[must_use]
pub fn parse_entry(path: &Path, text: &str) -> Option<Entry> {
    let mut fields: BTreeMap<&str, &str> = BTreeMap::new();
    let mut in_entry = false;
    for line in text.lines().map(str::trim).take(2_000) {
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
        } else if in_entry && let Some((key, value)) = line.split_once('=') {
            fields.entry(key.trim()).or_insert(value.trim());
        }
    }
    let yes = |key: &str| fields.get(key).is_some_and(|value| *value == "true");
    if yes("NoDisplay") || yes("Hidden") || fields.get("Type").is_some_and(|t| *t != "Application")
    {
        return None;
    }
    let name = (*fields.get("Name")?).to_owned();
    let exec = fields.get("Exec").copied().unwrap_or_default().to_owned();
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    let mut keys = vec![app_key(&stem)];
    if let Some(class) = fields.get("StartupWMClass") {
        keys.push(app_key(class));
    }
    let program = program_of(&exec);
    if let Some(program) = &program
        && let Some(base) = Path::new(program).file_name()
    {
        keys.push(app_key(&base.to_string_lossy()));
    }
    keys.sort();
    keys.dedup();
    Some(Entry {
        path: path.to_path_buf(),
        name,
        program,
        exec,
        keys,
        icon: fields.get("Icon").map(|icon| (*icon).to_owned()),
    })
}

/// The desktop entries in `dir`.
fn entries_in(dir: &Path) -> Vec<Entry> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    read.flatten()
        .take(MAX_ENTRIES)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "desktop"))
        .filter_map(|path| {
            let text = super::read_small(&path, 64 * 1024).ok()?;
            parse_entry(&path, &text)
        })
        .collect()
}

impl Apps {
    /// Every app, by where it came from.
    fn gather(&self, context: &Context, findings: &mut Findings) -> BTreeMap<Origin, Vec<Entry>> {
        let sources = &self.machine.sources;
        let mut apps: BTreeMap<Origin, Vec<Entry>> = BTreeMap::new();
        match self.machine.pacman() {
            Ok(pacman) => {
                for dir in &sources.system_applications {
                    for entry in entries_in(dir) {
                        if let Some(owner) = pacman.owner_of_entry(&entry.path) {
                            let origin = Origin::Package(owner.name.clone());
                            apps.entry(origin).or_default().push(entry);
                        }
                    }
                }
            }
            Err(why) => findings.notes.push(format!("pacman's apps: {why}")),
        }
        for (dir, user) in &sources.flatpak_applications {
            for entry in entries_in(dir) {
                let id = entry
                    .path
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let origin = Origin::Flatpak { id, user: *user };
                apps.entry(origin).or_default().push(entry);
            }
        }
        for entry in entries_in(&context.data_home.join("applications")) {
            if entry.exec.contains("omarchy-launch-webapp") {
                apps.entry(Origin::WebApp(entry.path.clone()))
                    .or_default()
                    .push(entry);
            }
        }
        apps
    }
}

/// The time in front of every entry together: the last day, and how long.
fn focus(machine: &Machine, entries: &[Entry]) -> Option<(i64, i64)> {
    let record = machine.record();
    let calendar = crate::time::Calendar::system();
    let mut seen: Option<(i64, i64)> = None;
    let mut keys: Vec<&String> = entries.iter().flat_map(|entry| &entry.keys).collect();
    keys.sort();
    keys.dedup();
    for key in keys {
        if let Some(usage) = record.apps.get(key) {
            let last = calendar.start_of(usage.last_day) / 1_000;
            let (known, millis) = seen.unwrap_or((i64::MIN, 0));
            seen = Some((known.max(last), millis.saturating_add(usage.millis)));
        }
    }
    seen
}

/// The programs an app runs: its entries' and, for a package, its own.
fn programs(machine: &Machine, origin: &Origin, entries: &[Entry]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = entries
        .iter()
        .filter_map(|entry| entry.program.as_deref())
        .filter_map(|program| machine.find_program(program))
        .collect();
    if let (Origin::Package(name), Ok(pacman)) = (origin, machine.pacman())
        && let Some(package) = pacman.packages.get(name)
    {
        out.extend(package.programs.iter().map(PathBuf::from));
    }
    out.sort();
    out.dedup();
    out
}

/// The latest access of any of `programs`, and which it was.
fn last_run(programs: &[PathBuf]) -> Option<(i64, &Path)> {
    programs
        .iter()
        .filter_map(|program| {
            let meta = std::fs::metadata(program).ok()?;
            Some((meta.atime(), program.as_path()))
        })
        .max_by_key(|(atime, _)| *atime)
}

/// Why `origin` is never offered, when it is not.
fn kept_back(machine: &Machine, origin: &Origin, programs: &[PathBuf]) -> Option<String> {
    if let Some(program) = programs
        .iter()
        .find(|program| machine.running().has(program))
    {
        return Some(format!("{} is running now", program.display()));
    }
    let Origin::Package(name) = origin else {
        return None;
    };
    if machine.protected().contains(name) {
        return Some(format!(
            "{name} is never offered: the system or Omarchy needs it"
        ));
    }
    match machine.pacman() {
        Ok(pacman) if pacman.needed(name) => {
            Some(format!("{name} is needed by another installed package"))
        }
        _ => None,
    }
}

/// What the evidence is, in facts.
struct Seen {
    focus: Option<(i64, i64)>,
    run: Option<(i64, PathBuf)>,
    first: i64,
    now: i64,
}

fn evidence(seen: &Seen, now: i64) -> Vec<Evidence> {
    let mut out = Vec::new();
    match seen.focus {
        None => out.push(Evidence::at(
            format!(
                "Never in front since {} ({} days of screen time recorded)",
                day_label(seen.first),
                Times::days_since(seen.first, now)
            ),
            seen.first,
        )),
        Some((last, millis)) => out.push(Evidence::at(
            format!(
                "Last in front on {} ({} days ago), {} minutes in all since {}",
                day_label(last),
                Times::days_since(last, now),
                millis / 60_000,
                day_label(seen.first)
            ),
            last,
        )),
    }
    if let Some((atime, program)) = &seen.run {
        out.push(Evidence::at(
            format!(
                "{} last run on {} ({} days ago, by its access time)",
                program.display(),
                day_label(*atime),
                Times::days_since(*atime, now)
            ),
            *atime,
        ));
    }
    out
}

/// How sure: screen time covering the whole bar and a program's access time
/// agreeing is high; one of the two is medium; neither is low.
fn confidence(seen: &Seen, bar: &Bar, now: i64) -> Confidence {
    let covered = Times::days_since(seen.first, now) >= i64::try_from(bar.days).unwrap_or(i64::MAX);
    match (covered, seen.run.is_some()) {
        (true, true) => Confidence::High,
        (true, false) | (false, true) => Confidence::Medium,
        (false, false) => Confidence::Low,
    }
}

impl Apps {
    /// The items that take `origin` away, and their bytes.
    fn items(
        &self,
        context: &Context,
        origin: &Origin,
        entries: &[Entry],
    ) -> Result<Vec<Item>, String> {
        match origin {
            Origin::Package(name) => {
                let size = self
                    .machine
                    .pacman()
                    .ok()
                    .and_then(|pacman| pacman.packages.get(name))
                    .map_or(0, |package| package.size);
                Ok(vec![Item {
                    key: format!("package:{name}"),
                    label: format!("pacman -Rns {name}"),
                    bytes: size,
                    modified: None,
                    action: Action::Root {
                        verb: "remove-packages".to_owned(),
                        args: vec![name.clone()],
                    },
                }])
            }
            Origin::Flatpak { id, user } => Ok(vec![self.flatpak_item(id, *user)]),
            Origin::WebApp(_) => web_items(context, entries),
        }
    }

    fn flatpak_item(&self, id: &str, user: bool) -> Item {
        let apps = &self.machine.sources.flatpak_apps;
        let dir = apps.get(usize::from(!user)).map(|apps| apps.join(id));
        let bytes = dir
            .and_then(|dir| reclaim::size::measure(&dir).ok())
            .map_or(0, |measure| measure.bytes);
        let scope = if user { "--user" } else { "--system" };
        Item {
            key: format!("flatpak:{id}"),
            label: format!("flatpak uninstall {scope} {id}"),
            bytes,
            modified: None,
            action: Action::Run {
                argv: ["flatpak", "uninstall", scope, "--noninteractive", id]
                    .map(str::to_owned)
                    .to_vec(),
            },
        }
    }
}

/// A web app's desktop entry, and its icon when the entry names a file of
/// its own under the applications folder.
fn web_items(context: &Context, entries: &[Entry]) -> Result<Vec<Item>, String> {
    let icons = context.data_home.join("applications/icons");
    let mut items = Vec::new();
    for entry in entries {
        let mut paths = vec![entry.path.clone()];
        if let Some(icon) = entry.icon.as_deref().map(PathBuf::from)
            && icon.starts_with(&icons)
            && icon.is_file()
        {
            paths.push(icon);
        }
        for path in paths {
            context
                .guard
                .allows_name(&path)
                .map_err(|why| why.to_string())?;
            let meta = std::fs::symlink_metadata(&path).map_err(|why| why.to_string())?;
            let times = Times::of(&meta);
            items.push(super::trash_item(&super::Found { path, times }));
        }
    }
    Ok(items)
}

impl Scanner for Apps {
    fn name(&self) -> &'static str {
        NAME
    }

    fn scan(&self, context: &Context) -> Findings {
        let mut findings = Findings::default();
        let record = self.machine.record();
        let Some(first) = record.first else {
            let why = record.missing.as_deref().unwrap_or("nothing is recorded");
            findings.notes.push(format!(
                "No screen time to judge apps by ({why}): no app is offered"
            ));
            return findings;
        };
        if first > self.bar.cutoff(context.now) {
            findings.notes.push(format!(
                "Screen time is recorded from {}, {} days ago, and an app must go unused for {} days: an app is offered only if its programs were not run since before the record began",
                day_label(first),
                Times::days_since(first, context.now),
                self.bar.days
            ));
        }
        for (origin, entries) in self.gather(context, &mut findings) {
            self.judge(context, (&origin, &entries), first, &mut findings);
        }
        findings
    }
}

impl Apps {
    fn judge(
        &self,
        context: &Context,
        (origin, entries): (&Origin, &[Entry]),
        first: i64,
        findings: &mut Findings,
    ) {
        let cutoff = self.bar.cutoff(context.now);
        let focused = focus(&self.machine, entries);
        if focused.is_some_and(|(last, _)| last >= cutoff) {
            return;
        }
        let programs = programs(&self.machine, origin, entries);
        let run = last_run(&programs).map(|(atime, path)| (atime, path.to_path_buf()));
        if run.as_ref().is_some_and(|(atime, _)| *atime >= cutoff) {
            return;
        }
        let name = entries.first().map_or_else(String::new, |e| e.name.clone());
        if let Some(why) = kept_back(&self.machine, origin, &programs) {
            findings.refused.push(Refused { what: name, why });
            return;
        }
        match self.items(context, origin, entries) {
            Ok(items) => {
                let seen = Seen {
                    focus: focused,
                    run,
                    first,
                    now: context.now,
                };
                findings
                    .candidates
                    .push(self.candidate(origin, &name, &seen, items));
            }
            Err(why) => findings.refused.push(Refused { what: name, why }),
        }
    }

    fn candidate(&self, origin: &Origin, name: &str, seen: &Seen, items: Vec<Item>) -> Candidate {
        let (id, detail, risk) = match origin {
            Origin::Package(package) => (
                format!("package:{package}"),
                format!("The pacman package {package}; removing it asks for your password"),
                Risk::Medium,
            ),
            Origin::Flatpak { id, .. } => (
                format!("flatpak:{id}"),
                format!("The Flatpak {id}"),
                Risk::Medium,
            ),
            Origin::WebApp(path) => (
                format!("web:{}", path.display()),
                "An Omarchy web app: its launcher goes to the Trash".to_owned(),
                Risk::Low,
            ),
        };
        let now = seen.now;
        let mut evidence = evidence(seen, now);
        let bytes = super::total(&items);
        evidence.push(Evidence::fact(format!("Frees about {}", human(bytes))));
        evidence.push(self.bar.evidence("apps"));
        Candidate {
            id: format!("{NAME}:{id}"),
            source: NAME.to_owned(),
            kind: Kind::App,
            title: name.to_owned(),
            detail,
            bytes,
            risk,
            confidence: confidence(seen, &self.bar, now),
            evidence,
            items,
        }
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::arithmetic_side_effects,
        reason = "tests add small known numbers"
    )]
    use super::*;
    use crate::prune::usage::DAY;

    fn days(count: i64) -> i64 {
        count * DAY
    }

    #[test]
    fn an_entry_says_what_it_runs_and_which_classes_are_its_own() {
        let text = "[Desktop Entry]\nName=Basecamp\nExec=omarchy-launch-webapp https://x\n\
                    StartupWMClass=chrome-launchpad.37signals.com__-Default\nIcon=/i/b.png\n";
        let entry = parse_entry(Path::new("/a/Basecamp.desktop"), text).unwrap();
        assert_eq!(entry.name, "Basecamp");
        assert_eq!(entry.program.as_deref(), Some("omarchy-launch-webapp"));
        assert!(
            entry
                .keys
                .contains(&"web:launchpad.37signals.com__".to_owned())
        );
        assert!(entry.keys.contains(&"basecamp".to_owned()));
        let env = parse_entry(
            Path::new("/a/x.desktop"),
            "[Desktop Entry]\nName=X\nExec=env A=b /usr/bin/x --flag %U\n",
        )
        .unwrap();
        assert_eq!(env.program.as_deref(), Some("/usr/bin/x"));
        let hidden = "[Desktop Entry]\nName=H\nNoDisplay=true\nExec=h\n";
        assert!(parse_entry(Path::new("/a/h.desktop"), hidden).is_none());
    }

    #[test]
    fn confidence_needs_both_kinds_of_evidence_to_be_high() {
        let bar = Bar::new(30, 0);
        let now = days(100);
        let mut seen = Seen {
            focus: None,
            run: Some((0, PathBuf::from("/usr/bin/x"))),
            first: 0,
            now: days(100),
        };
        assert_eq!(confidence(&seen, &bar, now), Confidence::High);
        seen.first = days(90);
        assert_eq!(confidence(&seen, &bar, now), Confidence::Medium);
        seen.run = None;
        assert_eq!(confidence(&seen, &bar, now), Confidence::Low);
        let said = evidence(&seen, now);
        assert!(said[0].fact.starts_with("Never in front since"), "{said:?}");
    }
}
