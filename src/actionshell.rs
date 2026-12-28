//! `ActionShell`'s actions, read and run through its own command so there is
//! one list for both. An action made here goes into its folder, and what is
//! learned or edited there shows here the next time the list is read.
pub(crate) mod review;
mod routing;
pub use review::{Feedback, original_request};

use crate::{Result, Store, check, rpc::invalid, story::Kind};
use serde_json::Value;
use std::{
    io::Read,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const MAX_ACTIONS: usize = 1024;
const MAX_OUTPUT: u64 = 256 * 1024;
const QUICK: Duration = Duration::from_secs(10);
const RUN: Duration = Duration::from_secs(180);
/// The file actions made in `CozyCode` are kept in.
const OWN: &str = "boocode.act";

/// Only this exact, unedited starter file is eligible for the rename.
const ORIGINAL_STARTERS: &str = r#"boocode-open
  say open boocode | (start|launch) boocode
  tag boocode
  need omarchycode
  run omarchycode open
  title Open BooCode

boocode-prompt
  say ask boocode [to] {prompt:text} | tell boocode to {prompt:text}
  tag boocode
  need omarchycode
  run omarchycode open "$prompt"
  title Put the prompt in BooCode
"#;

/// Actions every `ActionShell` gets for `CozyCode` itself.
const STARTERS: &str = r#"boocode-open
  say open cozycode | (start|launch) cozycode | open boocode | (start|launch) boocode
  tag boocode
  need omarchycode
  run omarchycode open
  title Open CozyCode

boocode-prompt
  say ask cozycode [to] {prompt:text} | tell cozycode to {prompt:text} | ask boocode [to] {prompt:text} | tell boocode to {prompt:text}
  tag boocode
  need omarchycode
  run omarchycode open "$prompt"
  title Put the prompt in CozyCode
"#;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub name: String,
    pub kind: String,
    /// The line that lists what may go here, one choice a line.
    list: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShellAction {
    pub name: String,
    /// The ways to ask for it. The first is the one shown.
    pub says: Vec<String>,
    pub tags: Vec<String>,
    pub slots: Vec<Slot>,
    pub steps: Vec<String>,
    pub undo: bool,
    /// Made here, so it can be changed and removed here.
    pub own: bool,
}

impl ShellAction {
    /// The plainest way to ask for it, with a mark where words go.
    #[must_use]
    pub fn title(&self) -> String {
        let plain = self.says.first().map_or_default(|say| plain(say));
        let plain = if plain.is_empty() {
            self.name.replace('-', " ")
        } else {
            plain
        };
        let mut chars = plain.chars();
        chars.next().map_or_else(String::new, |c| {
            format!("{}{}", c.to_uppercase(), chars.as_str())
        })
    }

    /// The request in words, or nothing while a slot is empty.
    #[must_use]
    pub fn request(&self, values: &[String]) -> Option<String> {
        let mut said = self.says.first().map(|say| plain_slots(say))?;
        for (slot, value) in self.slots.iter().zip(values) {
            said = said.replace(&format!("{{{}}}", slot.name), value.trim());
        }
        let full = values.len() >= self.slots.len()
            && values
                .iter()
                .take(self.slots.len())
                .all(|v| !v.trim().is_empty());
        full.then_some(said)
    }
}

/// A phrase with its first choices taken and what may be left out kept.
fn plain_slots(say: &str) -> String {
    let mut out = String::new();
    let mut skipping = false;
    let mut slot = false;
    for c in say.chars().take(512) {
        match c {
            '(' | '[' | ')' | ']' => skipping = false,
            '|' => skipping = true,
            _ if skipping => (),
            '{' => {
                slot = true;
                out.push(c);
            }
            '}' => {
                slot = false;
                out.push(c);
            }
            ':' if slot => skipping = true,
            _ => out.push(c),
        }
        if c == '}' && !out.ends_with('}') {
            // The kind ended with the slot.
            skipping = false;
            slot = false;
            out.push(c);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn plain(say: &str) -> String {
    plain_slots(say).replace('{', "").replace('}', "…")
}

/// Phrases are parted by `|` outside of any bracket.
fn phrases(text: &str) -> Vec<String> {
    let mut depth = 0u8;
    let mut parts = vec![String::new()];
    for c in text.chars().take(8_192) {
        match c {
            '(' | '[' | '{' => depth = depth.saturating_add(1),
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ => (),
        }
        if c == '|' && depth == 0 {
            parts.push(String::new());
        } else if let Some(last) = parts.last_mut() {
            last.push(c);
        }
    }
    parts
        .into_iter()
        .map(|p| p.trim().to_owned())
        .filter(|p| !p.is_empty())
        .collect()
}

fn slots(say: &str) -> Vec<Slot> {
    say.split('{')
        .skip(1)
        .filter_map(|part| part.split_once('}'))
        .take(8)
        .map(|(inside, _)| {
            let (name, kind) = inside.split_once(':').unwrap_or((inside, inside));
            Slot {
                name: name.to_owned(),
                kind: kind.to_owned(),
                list: None,
            }
        })
        .collect()
}

/// The records of an actions file: a name at the margin, its lines under it.
fn parse(text: &str) -> Vec<ShellAction> {
    let mut found: Vec<ShellAction> = vec![];
    for line in text.lines().take(65_536) {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        if !line.starts_with(char::is_whitespace) {
            if found.len() >= MAX_ACTIONS {
                break;
            }
            found.push(ShellAction {
                name: line.trim().to_owned(),
                ..ShellAction::default()
            });
            continue;
        }
        let Some(action) = found.last_mut() else {
            continue;
        };
        let (key, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
        match key {
            "say" => {
                action.says = phrases(rest);
                action.slots = action.says.first().map_or_default(|say| slots(say));
            }
            "tag" => action.tags = rest.split_whitespace().map(str::to_owned).collect(),
            "run" | "call" | "read" => action.steps.push(rest.to_owned()),
            "undo" => action.undo = true,
            "list" => {
                if let Some((name, line)) = rest.split_once(' ')
                    && let Some(slot) = action.slots.iter_mut().find(|s| s.name == name)
                {
                    slot.list = Some(line.to_owned());
                }
            }
            _ => (),
        }
    }
    found
}

/// `ActionShell` as this computer has it.
#[derive(Clone, Debug)]
pub struct ActionShell {
    program: PathBuf,
    data: PathBuf,
    path: std::ffi::OsString,
}

impl ActionShell {
    /// The installed command, or nothing where there is none.
    #[must_use]
    pub fn installed() -> Option<Self> {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        let data = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".local/share"))
            .join("actionshell");
        Self::at(&home.join(".local/bin"), data)
    }

    fn at(bin: &Path, data: PathBuf) -> Option<Self> {
        let rest = std::env::var_os("PATH").unwrap_or_default();
        let mut folders = vec![data.join("bin"), bin.to_owned()];
        folders.extend(std::env::split_paths(&rest).take(256));
        let program = folders
            .iter()
            .map(|dir| dir.join("actionshell"))
            .find(|p| p.is_file())?;
        Some(Self {
            program,
            data,
            path: std::env::join_paths(folders).ok()?,
        })
    }

    fn command(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
        command.env("PATH", &self.path).stdin(Stdio::null());
        if let Some(home) = std::env::var_os("HOME") {
            command.current_dir(home);
        }
        command
    }

    fn ask(&self, words: &[&str], limit: Duration) -> Result<(bool, String)> {
        let mut command = self.command(&self.program);
        command.args(words);
        finish(command, limit)
    }

    fn own_file(&self) -> PathBuf {
        self.data.join("actions").join(OWN)
    }

    fn own(&self) -> String {
        let mut text = String::new();
        if let Ok(file) = std::fs::File::open(self.own_file()) {
            let _short = file.take(MAX_OUTPUT).read_to_string(&mut text);
        }
        text
    }

    pub(crate) fn descriptions(&self, limit: Duration) -> Result<String> {
        let (ok, text) = self.ask(&["actions"], limit)?;
        check(ok, "Could not list actions")?;
        Ok(text)
    }

    /// Names only, without installing starters or loading each action.
    pub(crate) fn names(&self, limit: Duration) -> Result<Vec<String>> {
        let text = self.descriptions(limit)?;
        Ok(text
            .lines()
            .filter_map(|line| line.split_whitespace().next())
            .filter(|name| *name != "undo")
            .take(MAX_ACTIONS)
            .map(str::to_owned)
            .collect())
    }

    /// Every action there is, in `ActionShell`'s order.
    /// # Errors
    /// Returns an error when the command cannot be run or read.
    pub fn list(&self) -> Result<Vec<ShellAction>> {
        self.greet();
        let list = self.names(QUICK)?;
        let names = list.iter().map(String::as_str).collect::<Vec<_>>();
        let own: Vec<String> = parse(&self.own()).into_iter().map(|a| a.name).collect();
        let lanes = names.len().div_ceil(4).max(1);
        let read = |names: &[&str]| -> Vec<ShellAction> {
            names
                .iter()
                .filter_map(|name| self.ask(&["actions", name], QUICK).ok())
                .filter_map(|(ok, text)| parse(&text).into_iter().next().filter(|_| ok))
                .collect()
        };
        let mut found: Vec<ShellAction> = std::thread::scope(|scope| {
            let parts: Vec<_> = names
                .chunks(lanes)
                .map(|part| scope.spawn(move || read(part)))
                .collect();
            parts
                .into_iter()
                .filter_map(|part| part.join().ok())
                .flatten()
                .collect()
        });
        for action in &mut found {
            action.own = own.contains(&action.name);
        }
        Ok(found)
    }

    /// Install the starter actions once. Respect deletions, edits and symlinks.
    fn greet(&self) {
        let file = self.own_file();
        if let Ok(meta) = file.symlink_metadata() {
            if meta.is_file()
                && meta.len() == ORIGINAL_STARTERS.len() as u64
                && self.own() == ORIGINAL_STARTERS
            {
                let _updated = self.replace(STARTERS);
            }
        } else if let Ok(mut fresh) = std::fs::File::create_new(file) {
            use std::io::Write;
            let _kept = fresh.write_all(STARTERS.as_bytes());
        }
    }

    /// What may go in a slot, as the value and the name to show for it.
    #[must_use]
    pub fn choices(&self, slot: &Slot) -> Vec<(String, String)> {
        if slot.kind == "onoff" {
            return [("on", "On"), ("off", "Off")]
                .map(|(value, name)| (value.to_owned(), name.to_owned()))
                .to_vec();
        }
        let Some(line) = &slot.list else {
            return vec![];
        };
        let mut command = self.command(Path::new("sh"));
        command.args(["-c", line]);
        let Ok((true, text)) = finish(command, QUICK) else {
            return vec![];
        };
        text.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && l.len() <= 200)
            .take(64)
            .map(|l| {
                let (_, name) = l.split_once('\t').unwrap_or((l, l));
                (name.to_owned(), name.to_owned())
            })
            .collect()
    }

    /// The action these words are sure to mean. No model is asked.
    #[must_use]
    pub fn sure(&self, words: &str) -> Option<String> {
        let words = words.trim();
        if words.is_empty() || words.len() > 200 || words.contains('\n') || words.starts_with('-') {
            return None;
        }
        let (ok, text) = self.ask(&["actions", "near", words], QUICK).ok()?;
        let line = text.lines().next().filter(|_| ok)?;
        let candidate = line.strip_prefix("sure: ")?;
        let name = candidate.split_whitespace().next()?;
        if name == "undo" || !routing::supported(name, candidate, words) {
            return None;
        }
        Some(name.to_owned())
    }

    /// What these words would do, as the action's name and a title for it.
    /// Nothing is said for words that are not certain.
    #[must_use]
    pub fn means(&self, words: &str) -> Option<(String, String)> {
        let name = self.sure(words)?;
        let (ok, text) = self.ask(&["plan", "--json", "--", words], QUICK).ok()?;
        if !ok {
            return None;
        }
        let plan: Value = serde_json::from_str(text.trim()).ok()?;
        if plan.get("action").and_then(Value::as_str) != Some(&name)
            || plan.get("ok") == Some(&Value::Bool(false))
        {
            return None;
        }
        let title = plan
            .get("title")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty() && t.len() <= 200);
        Some((name, title.unwrap_or(words.trim()).to_owned()))
    }

    /// Run an action and give back what it said.
    /// # Errors
    /// Returns an error with its own words when it did not work.
    pub fn run(&self, action: &ShellAction, values: &[String]) -> Result<String> {
        for value in values {
            check(
                value.len() <= 1_000 && !value.contains(['\n', '{', '}']),
                "Use one line without braces.",
            )?;
        }
        let words = action
            .request(values)
            .ok_or_else(|| invalid("Fill in every field first."))?;
        // Use the same route as the composer when the words resolve exactly.
        if self.sure(&words).as_deref() == Some(&action.name) {
            return self.apply(&words, &action.name);
        }
        let pairs: Vec<String> = action
            .slots
            .iter()
            .zip(values)
            .map(|(slot, value)| format!("{}={}", slot.name, value.trim()))
            .collect();
        let mut command = vec!["act", action.name.as_str()];
        command.extend(pairs.iter().map(String::as_str));
        said(self.ask(&command, RUN)?, &action.name)
    }

    /// Do what these words are sure to mean.
    /// # Errors
    /// Returns an error when they are not certain or it did not work.
    pub fn run_words(&self, words: &str) -> Result<String> {
        let name = self
            .sure(words)
            .ok_or_else(|| invalid("ActionShell is no longer sure what that means."))?;
        self.apply(words, &name)
    }

    /// Run only the match the composer showed.
    /// # Errors
    /// Refuses a changed match and reports failures from the action.
    pub fn run_match(&self, words: &str, name: &str) -> Result<String> {
        check(
            self.sure(words).as_deref() == Some(name),
            "The action match changed.",
        )?;
        self.apply(words, name)
    }

    fn apply(&self, words: &str, name: &str) -> Result<String> {
        let plan = || {
            let (ok, text) = self.ask(&["plan", "--json", "--", words], QUICK).ok()?;
            if !ok {
                return None;
            }
            serde_json::from_str::<Value>(text.trim()).ok()
        };
        let initial = plan();
        check(
            initial
                .as_ref()
                .and_then(|p| p.get("action"))
                .and_then(Value::as_str)
                .is_some_and(|actual| actual == name)
                && initial.as_ref().and_then(|p| p.get("ok")) != Some(&Value::Bool(false)),
            "The action plan changed.",
        )?;
        let expected = initial
            .as_ref()
            .and_then(|p| p.get("command"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let initial = initial.filter(|p| single_home_call(p, name));
        let first = self.apply_once(words, name, expected.as_deref());
        if initial.is_none() || !busy(&first) {
            return first;
        }
        // Only a refused single Home call can be replayed. A larger action
        // may already have performed some of its steps.
        for delay in [250, 500, 1000, 2000, 4000] {
            std::thread::sleep(Duration::from_millis(delay));
            if plan() != initial {
                return first;
            }
            let result = self.apply_once(words, name, expected.as_deref());
            if !busy(&result) {
                return result;
            }
        }
        Err(invalid(
            "OpenAir is still busy. Try again when the current operation finishes.",
        ))
    }

    fn apply_once(&self, words: &str, name: &str, expected: Option<&str>) -> Result<String> {
        let mut command = self.command(&self.program);
        command
            .args(["apply", "--json", "--", words])
            .env("BS_EXPECT_ACTION", name);
        if let Some(preview) = expected {
            command.env("BS_PREVIEW", preview);
        }
        let (ok, text) = finish(command, RUN)?;
        let answer: Value = serde_json::from_str(text.trim())
            .map_err(|_| invalid("ActionShell gave no answer that could be read."))?;
        let field = |key: &str| {
            answer
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        if ok && answer.get("ok").and_then(Value::as_bool) == Some(true) {
            return Ok(field("said"));
        }
        let why = field("why");
        Err(invalid(if why.is_empty() {
            "The action did not work."
        } else {
            &why
        }))
    }

    /// Take back the last action that can be.
    /// # Errors
    /// Returns an error when there is nothing to take back.
    pub fn undo(&self) -> Result<String> {
        said(self.ask(&["undo"], RUN)?, "undo")
    }

    /// Add an action to the shared list, or change one that was made here.
    /// # Errors
    /// Returns an error when `ActionShell` does not accept it. The list is
    /// then as it was.
    pub fn save(&self, name: Option<&str>, say: &str, run: &str) -> Result<String> {
        let (say, run) = (say.trim(), run.trim());
        check(!say.is_empty() && !run.is_empty(), "Fill in both fields.")?;
        check(
            say.len() <= 1_000 && run.len() <= 4_000 && !say.contains('\n') && !run.contains('\n'),
            "Use one line for each field.",
        )?;
        let fresh = slug(say);
        check(!fresh.is_empty(), "Say it in words.")?;
        let name = if let Some(name) = name {
            name.to_owned()
        } else {
            let (taken, _) = self.ask(&["actions", &fresh], QUICK)?;
            check(!taken, "There is an action for that already.")?;
            fresh
        };
        let record = format!("{name}\n  say {say}\n  tag boocode\n  run {run}\n");
        let mut text = without(&self.own(), &name);
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&record);
        self.replace(&text)?;
        Ok(name)
    }

    /// Forget an action that was made here.
    /// # Errors
    /// Returns an error when the file cannot be written.
    pub fn remove(&self, name: &str) -> Result<()> {
        self.replace(&without(&self.own(), name))
    }

    /// Put the file in place, and the one before it back if it has mistakes.
    fn replace(&self, text: &str) -> Result<()> {
        let file = self.own_file();
        let before = std::fs::read(&file).ok();
        let problems = |report: &str| {
            report
                .lines()
                .find(|l| l.contains(OWN))
                .map(|l| l.rsplit_once(": ").map_or(l, |(_, why)| why).to_owned())
        };
        std::fs::create_dir_all(self.data.join("actions"))?;
        let next = self.data.join("actions/.boocode.new");
        std::fs::write(&next, text)?;
        std::fs::rename(&next, &file)?;
        let (_, report) = self.ask(&["actions", "check"], QUICK)?;
        let Some(why) = problems(&report) else {
            return Ok(());
        };
        match before {
            Some(bytes) => std::fs::write(&file, bytes)?,
            None => std::fs::remove_file(&file)?,
        }
        Err(invalid(&format!("ActionShell cannot read that: {why}")))
    }
}

impl Store {
    /// Note in a thread that a shared action ran, or that it could not.
    pub fn tell_shell(&self, thread: i64, title: &str, outcome: &Result<String>) {
        let (title, detail) = match outcome {
            Ok(said) => (format!("Ran {title}"), said.clone()),
            Err(e) => (format!("Could not run {title}"), e.to_string()),
        };
        // It already happened, so a missing note must not turn it into a failure.
        let _kept = self.tell(thread, Kind::ActionRan, &title, &detail);
    }
}

/// The file without one record.
fn without(text: &str, name: &str) -> String {
    let mut keep = true;
    let mut out = String::new();
    for line in text.lines() {
        if !line.starts_with(char::is_whitespace) && !line.trim().is_empty() {
            keep = line.trim() != name;
        }
        if keep {
            out.push_str(line);
            out.push('\n');
        }
    }
    let kept = out.trim_end();
    if kept.is_empty() {
        String::new()
    } else {
        format!("{kept}\n")
    }
}

fn slug(say: &str) -> String {
    let first = phrases(say).into_iter().next().unwrap_or_default();
    let words: String = plain_slots(&first)
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' })
        .collect();
    words
        .split_whitespace()
        .take(5)
        .collect::<Vec<_>>()
        .join("-")
}

fn said((ok, text): (bool, String), name: &str) -> Result<String> {
    let text = text.trim();
    let lead = format!("{name}: ");
    let clean: Vec<&str> = text
        .lines()
        .map(|l| l.strip_prefix(&lead).unwrap_or(l).trim_end())
        .collect();
    let clean = clean.join("\n");
    if ok {
        return Ok(clean);
    }
    Err(invalid(if clean.is_empty() {
        "The action did not work."
    } else {
        &clean
    }))
}

fn single_home_call(plan: &Value, name: &str) -> bool {
    plan.get("action").and_then(Value::as_str) == Some(name)
        && plan.get("confirm").and_then(Value::as_bool) == Some(false)
        && plan
            .pointer("/effects/rollback")
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
        && matches!(plan.pointer("/effects/steps").and_then(Value::as_array).map(Vec::as_slice),
            Some([step]) if step.get("mcp").and_then(Value::as_str) == Some("openair")
                && step.get("tool").and_then(Value::as_str) == Some("openair_home"))
}

fn busy(outcome: &Result<String>) -> bool {
    let Err(err) = outcome else { return false };
    let text = err.to_string();
    let Some((_, detail)) = text.split_once("openair openair_home: tool error: ") else {
        return false;
    };
    let Some(start) = detail.find('{') else {
        return false;
    };
    detail
        .get(start..)
        .and_then(|json| serde_json::from_str::<Value>(json.trim()).ok())
        .is_some_and(|v| {
            v.get("ok").and_then(Value::as_bool) == Some(false)
                && v.get("error").and_then(Value::as_str)
                    == Some("Another operation is still running")
        })
}

/// Run a command to its end, or stop it and everything it started.
pub(crate) fn finish(mut command: Command, limit: Duration) -> Result<(bool, String)> {
    let mut child = command
        .process_group(0)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let read = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut bytes = vec![];
            if let Some(pipe) = pipe {
                let _short = pipe.take(MAX_OUTPUT).read_to_end(&mut bytes);
            }
            bytes
        })
    };
    let out = read(child.stdout.take().map(|p| Box::new(p) as _));
    let err = read(child.stderr.take().map(|p| Box::new(p) as _));
    let started = Instant::now();
    let mut pause = Duration::from_millis(1);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if started.elapsed() >= limit {
            if let Some(group) = i32::try_from(child.id())
                .ok()
                .and_then(rustix::process::Pid::from_raw)
            {
                let _gone =
                    rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
            }
            let _reaped = child.wait();
            return Err(invalid("The action took too long and was stopped."));
        }
        std::thread::sleep(pause);
        pause = pause.saturating_mul(2).min(Duration::from_millis(50));
    };
    let mut text = String::from_utf8_lossy(&out.join().unwrap_or_default()).into_owned();
    if !status.success() || text.trim().is_empty() {
        text.push_str(&String::from_utf8_lossy(&err.join().unwrap_or_default()));
    }
    Ok((status.success(), text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const RECORDS: &str = "tv-volume\n  say (turn|set) [my] tv volume to {percent} | tv volume {percent}\n  tag tv\n  run tv volume \"$percent\"\n  check true\n\nlight-power\n  say (turn|switch) {state:onoff} the {light} lights\n  run lamp \"$light\" \"$state\"\n  list light printf 'a\\tDesk\\nb\\tHall\\n'\n  undo lamp back\n";

    /// A stand-in that keeps the records and writes down what it is asked.
    fn shell(dir: &Path) -> Result<ActionShell> {
        let bin = dir.join("bin");
        let data = dir.join("data");
        std::fs::create_dir_all(&bin)?;
        std::fs::create_dir_all(data.join("actions"))?;
        std::fs::write(dir.join("seed"), RECORDS)?;
        let program = bin.join("actionshell");
        let script = r#"#!/bin/sh
here=$(dirname "$(dirname "$0")")
own="$here/data/actions/boocode.act"
case "$1 $2" in
"actions check") grep -q BROKEN "$own" && echo "$own: line 3: no such key"; echo "2 actions" ;;
"actions near") [ "$3" = "turn on the Desk lights" ] && echo "sure: light-power  lamp" || echo "nothing close" ;;
"actions ") cat "$here/seed" "$own" | grep '^[a-z]' ;;
"actions "*) cat "$here/seed" "$own" | awk -v n="$2" '/^[a-z]/{on=$0==n} on' | grep . ;;
"plan "*) echo '{"ok":true,"action":"light-power"}' ;;
"act "*) echo "$@" >> "$here/log"; echo "$2: done" ;;
"apply "*) echo "$@" >> "$here/log"; echo '{"ok":true,"said":"Desk is on"}' ;;
*) exit 1 ;;
esac
"#;
        std::fs::write(&program, script)?;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))?;
        ActionShell::at(&bin, data).ok_or_else(|| invalid("no shell"))
    }

    #[test]
    fn a_confident_playback_guess_cannot_run_a_placement_request() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let shell = shell(dir.path())?;
        std::fs::write(
            &shell.program,
            r#"#!/bin/sh
case "$1" in
actions) printf 'sure: tv-play\ttitle=%s\n' "$3" ;;
plan) echo '{"ok":true,"action":"tv-play"}' ;;
apply) echo called >> "$(dirname "$0")/../log" ;;
esac
"#,
        )?;
        for words in [
            "Put model context in the three dots in the sidebar at the bottom",
            "Put model context in the three dots in the sidebar at the bottom left sidebar",
            "put the button on the bottom left",
            "open settings",
            "start a new thread",
            "watch the other thread",
            "stream the test results",
            "play around with the icons",
        ] {
            assert_eq!(shell.means(words), None, "{words}");
            assert!(shell.run_match(words, "tv-play").is_err());
            assert!(shell.run_words(words).is_err());
        }
        assert!(!dir.path().join("log").exists());
        for words in [
            "put the sixth sense on my tv",
            "play silicon valley on my tv",
            "put on the bear from hulu",
            "paly seinfield on my tv",
        ] {
            assert_eq!(shell.sure(words).as_deref(), Some("tv-play"), "{words}");
        }
        Ok(())
    }

    #[test]
    fn rename_only_the_original_starter_actions() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let shell = shell(dir.path())?;
        for kept in ["", &ORIGINAL_STARTERS.replace("open", "show")] {
            std::fs::write(shell.own_file(), kept)?;
            shell.greet();
            assert_eq!(shell.own(), kept);
        }
        std::fs::write(shell.own_file(), ORIGINAL_STARTERS)?;
        shell.greet();
        assert_eq!(shell.own(), STARTERS);
        Ok(())
    }

    #[test]
    fn one_list_serves_both_and_actions_made_here_join_it() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let shell = shell(dir.path())?;
        let list = shell.list()?;
        let names: Vec<&str> = list.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(
            names,
            ["tv-volume", "light-power", "boocode-open", "boocode-prompt"]
        );
        let volume = list.first().ok_or_else(|| invalid("volume"))?;
        assert_eq!(volume.title(), "Turn my tv volume to percent…");
        assert!(!volume.own);

        let name = shell.save(None, "say hello to {who:text}", "echo \"$who\"")?;
        assert_eq!(name, "say-hello-to-who");
        assert!(
            shell
                .save(None, "say hello to {who:text}", "true")
                .is_err_and(|e| e.to_string().contains("already"))
        );
        let list = shell.list()?;
        let made = list
            .iter()
            .find(|a| a.name == name)
            .ok_or_else(|| invalid("made"))?;
        assert!(made.own);
        assert_eq!(made.steps, ["echo \"$who\""]);

        let kept = shell.own();
        assert!(shell.save(Some(&name), "BROKEN", "true").is_err());
        assert_eq!(shell.own(), kept);
        shell.remove(&name)?;
        assert!(shell.list()?.iter().all(|a| a.name != name));
        Ok(())
    }

    #[test]
    fn an_action_runs_with_its_words_and_can_be_taken_back_when_it_says_so() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let shell = shell(dir.path())?;
        let list = shell.list()?;
        let find = |name: &str| {
            list.iter()
                .find(|a| a.name == name)
                .ok_or_else(|| invalid("action"))
        };
        assert!(
            shell
                .run_match("turn on the Desk lights", "tv-volume")
                .is_err()
        );
        assert!(!dir.path().join("log").exists());
        let volume = find("tv-volume")?;
        assert!(shell.run(volume, &[String::new()]).is_err());
        assert_eq!(shell.run(volume, &["20%".into()])?, "done");
        let lights = find("light-power")?;
        let light = lights.slots.get(1).ok_or_else(|| invalid("slot"))?;
        assert_eq!(
            shell.choices(light),
            [
                ("Desk".into(), "Desk".into()),
                ("Hall".into(), "Hall".into())
            ]
        );
        assert_eq!(
            shell.run(lights, &["on".into(), "Desk".into()])?,
            "Desk is on"
        );
        assert_eq!(shell.sure("fix the login bug"), None);
        let log = std::fs::read_to_string(dir.path().join("log"))?;
        assert_eq!(
            log,
            "act tv-volume percent=20%\napply --json -- turn on the Desk lights\n"
        );
        Ok(())
    }

    #[test]
    fn a_busy_home_call_waits_but_a_partial_action_never_replays() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let tool = shell(dir.path())?;
        let script = r#"#!/bin/sh
here=$(dirname "$(dirname "$0")")
case "$1" in
actions) echo 'sure: home' ;;
plan) cat "$here/plan" ;;
apply)
    echo call >> "$here/calls"
    if [ "$(wc -l < "$here/calls")" = 1 ]; then
        printf '%s\n' '{"ok":false,"why":"It did not work (exit status 1).\nopenair openair_home: tool error: busy: {\"ok\":false,\"error\":\"Another operation is still running\"}"}'
    else
        printf '%s\n' '{"ok":true,"said":"Done"}'
    fi ;;
esac
"#;
        std::fs::write(&tool.program, script)?;
        let step = serde_json::json!({"mcp":"openair","tool":"openair_home"});
        let plan = |steps: Vec<Value>| {
            std::fs::write(dir.path().join("plan"),
            serde_json::json!({"action":"home","confirm":false,"effects":{"steps":steps,"rollback":[]}}).to_string())
        };
        let calls = dir.path().join("calls");
        plan(vec![step.clone(), step.clone()])?;
        assert!(tool.run_words("home").is_err());
        assert_eq!(std::fs::read_to_string(&calls)?, "call\n");
        std::fs::remove_file(&calls)?;
        plan(vec![step])?;
        assert_eq!(tool.run_words("home")?, "Done");
        assert_eq!(std::fs::read_to_string(calls)?, "call\ncall\n");
        Ok(())
    }

    #[test]
    fn a_step_that_hangs_is_stopped() {
        let mut command = Command::new("sh");
        command.args(["-c", "sleep 30 & sleep 30"]);
        let started = Instant::now();
        assert!(finish(command, Duration::from_millis(80)).is_err());
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
