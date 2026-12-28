//! Which running processes use a path, read from Linux's `/proc`.
//!
//! A process uses a path when it runs an executable from it, has a file open
//! or a library mapped under it, works in it, has it as its root, or names it
//! on its command line. A virtual environment's `bin/python` is a link to the
//! base interpreter, so a process started from it shows the interpreter as
//! its executable, and only its command line names the environment.
//!
//! What this cannot see: a service that is stopped right now, a timer or a
//! cron job, a process that starts after the look, and the open files of
//! another user's processes, which `/proc` does not show to this one.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

/// The most processes read.
const MAX_PROCESSES: usize = 100_000;
/// The most open files read for one process.
const MAX_FDS: usize = 65_536;
/// The most lines read from one process's memory map.
const MAX_MAP_LINES: usize = 200_000;
/// The most words read from one command line.
const MAX_WORDS: usize = 4_096;
/// The most folders above a used path that are matched.
const MAX_ANCESTORS: usize = 256;

/// How a process uses a path, from the most to the least specific.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Use {
    /// It runs an executable from the path.
    Runs,
    /// It has a file open, or a library mapped, under the path.
    Open,
    /// It works in the path.
    Cwd,
    /// It has the path as its root folder.
    Root,
    /// It names the path on its command line.
    Args,
}

/// One running process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    pub name: String,
    pub user: String,
    /// The paths it uses, and how.
    pub files: Vec<(Use, PathBuf)>,
}

/// A process that uses a path, and what ties it to the path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessUse {
    pub pid: u32,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub user: String,
    /// Its most specific use of the path.
    #[serde(rename = "use")]
    pub how: Use,
    /// The path it uses, at or below the path asked about.
    pub path: PathBuf,
}

/// Why the processes could not be listed.
#[derive(Debug, thiserror::Error)]
pub enum ProcsError {
    #[error("cannot read {0}: {1}")]
    Read(PathBuf, std::io::Error),
}

/// The processes at one moment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub processes: Vec<Process>,
}

/// The processes that use `path` now, ordered by pid, leaving out this one.
///
/// # Errors
/// When `/proc` cannot be read, in which case anything may be in use.
pub fn users_of(path: &Path) -> Result<Vec<ProcessUse>, ProcsError> {
    let snapshot = Snapshot::read(Path::new("/proc"), std::process::id())?;
    let mut found = snapshot.find(&[path.to_path_buf()]);
    Ok(found.remove(path).unwrap_or_default())
}

impl Snapshot {
    /// Reads every process under `proc_root` (normally `/proc`) except
    /// `self_pid`. A process that ends while it is read, or a file this user
    /// may not read, is left out without an error.
    ///
    /// # Errors
    /// When `proc_root` itself cannot be listed.
    pub fn read(proc_root: &Path, self_pid: u32) -> Result<Self, ProcsError> {
        let entries = std::fs::read_dir(proc_root)
            .map_err(|error| ProcsError::Read(proc_root.to_path_buf(), error))?;
        let users = user_names();
        let processes = entries
            .take(MAX_PROCESSES)
            .flatten()
            .filter_map(|entry| {
                let pid: u32 = entry.file_name().to_str()?.parse().ok()?;
                (pid != self_pid).then(|| read_process(&entry.path(), pid, &users))?
            })
            .collect();
        Ok(Self { processes })
    }

    /// For each of `paths`, the processes that use it, ordered by pid, each
    /// once with its most specific use. A path also matches through where it
    /// resolves to, when it is or lies inside a link. Paths nobody uses are
    /// left out.
    #[must_use]
    pub fn find(&self, paths: &[PathBuf]) -> BTreeMap<PathBuf, Vec<ProcessUse>> {
        let mut keys: HashMap<PathBuf, Vec<&PathBuf>> = HashMap::new();
        for path in paths {
            keys.entry(path.clone()).or_default().push(path);
            if let Ok(real) = std::fs::canonicalize(path)
                && real != *path
            {
                keys.entry(real).or_default().push(path);
            }
        }
        let mut out: BTreeMap<PathBuf, Vec<ProcessUse>> = BTreeMap::new();
        for process in &self.processes {
            let mut best: BTreeMap<&PathBuf, ProcessUse> = BTreeMap::new();
            for (how, used) in &process.files {
                for folder in used.ancestors().take(MAX_ANCESTORS) {
                    for asked in keys.get(folder).into_iter().flatten() {
                        let better = best.get(asked).is_none_or(|known| *how < known.how);
                        if better {
                            best.insert(
                                asked,
                                ProcessUse {
                                    pid: process.pid,
                                    name: process.name.clone(),
                                    user: process.user.clone(),
                                    how: *how,
                                    path: used.clone(),
                                },
                            );
                        }
                    }
                }
            }
            for (asked, found) in best {
                out.entry(asked.clone()).or_default().push(found);
            }
        }
        for uses in out.values_mut() {
            uses.sort_by_key(|found| found.pid);
        }
        out
    }
}

/// Why a process in `uses` keeps `path`, such as "in use by node (PID 911),
/// which has esbuild/bin/esbuild open, and 2 more".
#[must_use]
pub fn reason(path: &Path, uses: &[ProcessUse]) -> String {
    let Some(first) = uses.first() else {
        return "in use".to_owned();
    };
    let what = match first.path.strip_prefix(path) {
        Ok(rel) if rel.as_os_str().is_empty() => "it".to_owned(),
        Ok(rel) => rel.display().to_string(),
        Err(_) => first.path.display().to_string(),
    };
    let how = match first.how {
        Use::Runs => format!("which runs {what}"),
        Use::Open => format!("which has {what} open"),
        Use::Cwd => format!("which works in {what}"),
        Use::Root => format!("whose root folder is {what}"),
        Use::Args => format!("whose command line names {what}"),
    };
    let more = uses.len().saturating_sub(1);
    let tail = if more > 0 {
        format!(", and {more} more")
    } else {
        String::new()
    };
    format!("in use by {} (PID {}), {how}{tail}", first.name, first.pid)
}

fn read_process(dir: &Path, pid: u32, users: &HashMap<u32, String>) -> Option<Process> {
    let name = std::fs::read_to_string(dir.join("comm"))
        .ok()?
        .trim()
        .to_owned();
    let user = process_uid(dir)
        .map(|uid| users.get(&uid).cloned().unwrap_or_else(|| uid.to_string()))
        .unwrap_or_default();
    let mut files = Vec::new();
    let link = |name: &str| -> Option<PathBuf> {
        let target = std::fs::read_link(dir.join(name)).ok()?;
        target.is_absolute().then(|| trim_deleted(&target))
    };
    if let Some(exe) = link("exe") {
        files.push((Use::Runs, exe));
    }
    let cwd = link("cwd");
    if let Some(cwd) = &cwd {
        files.push((Use::Cwd, cwd.clone()));
    }
    if let Some(root) = link("root").filter(|root| root != Path::new("/")) {
        files.push((Use::Root, root));
    }
    if let Ok(fds) = std::fs::read_dir(dir.join("fd")) {
        for fd in fds.take(MAX_FDS).flatten() {
            if let Ok(target) = std::fs::read_link(fd.path())
                && target.is_absolute()
            {
                files.push((Use::Open, trim_deleted(&target)));
            }
        }
    }
    files.extend(
        mapped_files(&dir.join("maps"))
            .into_iter()
            .map(|path| (Use::Open, path)),
    );
    if let Ok(cmdline) = std::fs::read(dir.join("cmdline")) {
        let words: Vec<String> = cmdline
            .split(|byte| *byte == 0)
            .filter(|word| !word.is_empty())
            .take(MAX_WORDS)
            .map(|word| String::from_utf8_lossy(word).into_owned())
            .collect();
        files.extend(
            arg_paths(&words, cwd.as_deref())
                .into_iter()
                .map(|path| (Use::Args, path)),
        );
    }
    Some(Process {
        pid,
        name,
        user,
        files,
    })
}

/// The distinct files in a `/proc/<pid>/maps` file.
fn mapped_files(path: &Path) -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut seen = std::collections::BTreeSet::new();
    for line in text.lines().take(MAX_MAP_LINES) {
        // The path is the last field, after the inode, and may hold spaces.
        if let Some(index) = line.find(" /") {
            let name = line
                .get(index.saturating_add(1)..)
                .unwrap_or_default()
                .trim();
            seen.insert(trim_deleted(Path::new(name)));
        }
    }
    seen.into_iter().collect()
}

/// The paths the words of a command line name: an absolute path, or a
/// relative one with a slash joined to the working folder. In a word with an
/// `=`, as in `--flag=path`, the text after the first `=` counts. Paths are
/// not resolved, because a link such as `bin/python` leads out of its folder.
fn arg_paths(words: &[String], cwd: Option<&Path>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for word in words {
        let mut forms: Vec<&str> = Vec::new();
        match word.split_once('=') {
            Some((_, after)) => {
                if word.starts_with('/') {
                    forms.push(word);
                }
                forms.push(after);
            }
            None => forms.push(word),
        }
        for form in forms {
            if form.starts_with('/') {
                out.push(clean(Path::new(form)));
            } else if form.contains('/')
                && let Some(cwd) = cwd
            {
                out.push(clean(&cwd.join(form)));
            }
        }
    }
    out
}

/// A path with `.` and `..` worked out by name, as Go's `filepath.Clean`.
fn clean(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::from("/");
    for part in path.components() {
        match part {
            Component::Normal(name) => out.push(name),
            Component::ParentDir => {
                out.pop();
            }
            Component::RootDir | Component::CurDir | Component::Prefix(_) => {}
        }
    }
    out
}

/// Removes the " (deleted)" Linux adds to a file removed while open.
fn trim_deleted(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    PathBuf::from(text.strip_suffix(" (deleted)").unwrap_or(&text))
}

fn process_uid(dir: &Path) -> Option<u32> {
    let status = std::fs::read_to_string(dir.join("status")).ok()?;
    let line = status
        .lines()
        .take(64)
        .find(|line| line.starts_with("Uid:"))?;
    line.split_whitespace().nth(1)?.parse().ok()
}

/// User names by uid, from `/etc/passwd`.
fn user_names() -> HashMap<u32, String> {
    let text = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
    text.lines()
        .take(100_000)
        .filter_map(|line| {
            let mut fields = line.split(':');
            let name = fields.next()?;
            let uid = fields.nth(1)?.parse().ok()?;
            Some((uid, name.to_owned()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_proc(root: &Path, pid: u32, name: &str, cmdline: &[&str]) -> PathBuf {
        let dir = root.join(pid.to_string());
        std::fs::create_dir_all(dir.join("fd")).unwrap();
        std::fs::write(dir.join("comm"), format!("{name}\n")).unwrap();
        std::fs::write(
            dir.join("status"),
            "Name:\tx\nUid:\t1000\t1000\t1000\t1000\n",
        )
        .unwrap();
        std::fs::write(dir.join("cmdline"), cmdline.join("\0")).unwrap();
        dir
    }

    #[test]
    fn a_fake_proc_tree_is_read_and_matched() {
        let dir = tempfile::tempdir().unwrap();
        let proc_root = dir.path().join("proc");
        let project = dir.path().join("app");
        std::fs::create_dir_all(project.join(".venv/bin")).unwrap();
        let python = fake_proc(
            &proc_root,
            42,
            "python3",
            &["python", "/x/app/.venv/bin/python"],
        );
        std::os::unix::fs::symlink(&project, python.join("cwd")).unwrap();
        std::fs::write(
            python.join("maps"),
            format!(
                "7f00-7f01 r-xp 0 08:01 5   {}/.venv/lib/x.so\n",
                project.display()
            ),
        )
        .unwrap();
        let other = fake_proc(&proc_root, 7, "node", &["node", "--require=.venv/hook.js"]);
        std::os::unix::fs::symlink("/", other.join("cwd")).unwrap();
        fake_proc(&proc_root, 99, "self", &[]);

        let snapshot = Snapshot::read(&proc_root, 99).unwrap();
        assert_eq!(snapshot.processes.len(), 2);
        let venv = project.join(".venv");
        let found = snapshot.find(&[venv.clone(), project.join("src")]);
        let uses = found.get(&venv).unwrap();
        assert_eq!(uses.len(), 1);
        assert_eq!(uses[0].pid, 42);
        assert_eq!(uses[0].how, Use::Open);
        assert_eq!(
            reason(&venv, uses),
            "in use by python3 (PID 42), which has lib/x.so open"
        );
        assert!(!found.contains_key(&project.join("src")));
    }

    #[test]
    fn command_lines_name_paths() {
        let words: Vec<String> = ["a", "/opt/x/../y", "--out=build/z", "rel/p"]
            .iter()
            .map(|word| (*word).to_owned())
            .collect();
        let paths = arg_paths(&words, Some(Path::new("/home/me")));
        assert_eq!(
            paths,
            vec![
                PathBuf::from("/opt/y"),
                PathBuf::from("/home/me/build/z"),
                PathBuf::from("/home/me/rel/p"),
            ]
        );
        assert_eq!(arg_paths(&words[2..], None).len(), 0);
    }

    #[test]
    fn this_process_reads_the_real_proc_without_error() {
        let found = users_of(Path::new("/nonexistent-for-test")).unwrap();
        assert_eq!(found.len(), 0);
    }
}
