//! Updates for an app that was built here: the checkout it came from is
//! compared with what `bin/install` recorded, and built again when asked.
use super::{Offer, Source};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

/// Sources saved more recently than this are still being worked on.
const SETTLED: u64 = 600;

#[derive(Deserialize)]
struct Record {
    path: PathBuf,
    /// What `bin/source-id` printed when the build was made.
    build: String,
}

/// The hash and the newest change `bin/source-id` prints.
fn reading(text: &str) -> Option<(&str, u64)> {
    let (hash, newest) = text.trim().split_once(' ')?;
    (hash.len() == 32).then_some((hash, newest.parse().ok()?))
}

impl Source {
    fn record(&self) -> Option<Record> {
        let file = std::fs::File::open(
            self.home
                .as_ref()?
                .join(".local/share/omarchycode/install.json"),
        )
        .ok()?;
        let mut raw = String::new();
        file.take(8_192).read_to_string(&mut raw).ok()?;
        serde_json::from_str(&raw).ok()
    }

    /// Whether the checkout this app was built from has moved on. `None` for
    /// an app that came as a release, or whose checkout is gone.
    pub(super) fn checkout(&self, asked: bool) -> Result<Option<(Offer, bool)>> {
        let Some(record) = self.record() else {
            return Ok(None);
        };
        let probe = record.path.join("bin/source-id");
        if !probe.is_file() || !record.path.join("bin/install").is_file() {
            return Ok(None);
        }
        let out = Command::new(&probe).stdin(Stdio::null()).output()?;
        ensure!(out.status.success(), "Could not read the source checkout.");
        let text = String::from_utf8(out.stdout)?;
        let (hash, newest) = reading(&text).context("Could not read the source checkout.")?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        let changed = hash != record.build;
        let newer = changed && (asked || now.saturating_sub(newest) >= SETTLED);
        let offer = Offer {
            settling: changed && !newer,
            checkout: Some(record.path),
            ..Offer::default()
        };
        Ok(Some((offer, newer)))
    }

    /// Build the checkout and put it in place. The build that is running
    /// stays until this has finished.
    pub(super) fn build(&self, checkout: &Path) -> Result<PathBuf> {
        let home = self.home.as_ref().context("Missing home folder")?;
        let log = home.join(".local/share/omarchycode/update.log");
        let report = tempfile::NamedTempFile::new_in(log.parent().context("Missing data folder")?)?;
        let out = report.reopen()?;
        let mut path = std::ffi::OsString::from(home.join(".cargo/bin"));
        path.push(":");
        path.push(std::env::var_os("PATH").unwrap_or_default());
        let status = Command::new("nice")
            .args(["-n", "10"])
            .arg(checkout.join("bin/install"))
            .current_dir(checkout)
            .env("HOME", home)
            .env("PATH", path)
            .stdin(Stdio::null())
            .stderr(out.try_clone()?)
            .stdout(out)
            .status()?;
        if status.code() == Some(75) {
            bail!("Another installation is running. Wait for it to finish.");
        }
        report.persist(&log)?;
        if !status.success() {
            let reason = last_line(&log).unwrap_or_default();
            bail!("{reason} See {}.", log.display());
        }
        Ok(super::installed_desktop(home))
    }
}

fn last_line(path: &Path) -> Option<String> {
    use std::io::{Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let start = file.metadata().ok()?.len().saturating_sub(2048);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut text = String::new();
    file.take(2048).read_to_string(&mut text).ok()?;
    Some(text.lines().next_back()?.chars().take(240).collect())
}

/// macOS moves a running app into the backup directory during installation.
/// Remember the original file before the bundle can be renamed.
#[cfg(target_os = "macos")]
static RUNNING: std::sync::OnceLock<(PathBuf, u64, u64)> = std::sync::OnceLock::new();

pub(crate) fn record_running() {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::MetadataExt;
        if let Some(home) = std::env::var_os("HOME")
            && let Ok(path) = std::env::current_exe()
            && path == super::installed_desktop(Path::new(&home))
            && let Ok(metadata) = path.metadata()
        {
            let _ = RUNNING.set((path, metadata.dev(), metadata.ino()));
        }
    }
}

#[cfg(target_os = "macos")]
pub(super) fn replaced() -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let (path, dev, ino) = RUNNING.get()?;
    let _lock = super::handoff::install_lock(path).ok()?;
    let next = path.symlink_metadata().ok()?;
    (next.is_file() && (next.dev(), next.ino()) != (*dev, *ino)).then(|| path.clone())
}

#[cfg(not(target_os = "macos"))]
/// The new build when the file this process started from was replaced.
pub(super) fn replaced() -> Option<PathBuf> {
    let now = std::env::current_exe().ok()?;
    let path = PathBuf::from(now.to_str()?.strip_suffix(" (deleted)")?);
    let _lock = super::handoff::install_lock(&path).ok()?;
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        let running = std::fs::metadata("/proc/self/exe").ok()?;
        let candidate = path.metadata().ok()?;
        if (running.dev(), running.ino()) == (candidate.dev(), candidate.ino()) {
            return None;
        }
    }
    path.is_file().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::tests::script;

    #[test]
    fn a_checkout_that_moved_on_is_offered_once_it_has_settled() -> Result<()> {
        let home = tempfile::tempdir()?;
        let tree = tempfile::tempdir()?;
        let data = home.path().join(".local/share/omarchycode");
        std::fs::create_dir_all(&data)?;
        std::fs::create_dir_all(tree.path().join("bin"))?;
        let source = Source {
            home: Some(home.path().into()),
            ..Source::default()
        };
        assert!(source.checkout(false)?.is_none());
        let old = "a".repeat(32);
        let new = "b".repeat(32);
        std::fs::write(
            data.join("install.json"),
            serde_json::json!({"path": tree.path(), "build": old}).to_string(),
        )?;
        script(&tree.path().join("bin/install"), "echo built\n")?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        for (hash, at, offered) in [(&old, 5, false), (&new, now, false), (&new, 5, true)] {
            script(
                &tree.path().join("bin/source-id"),
                &format!("echo {hash} {at}\n"),
            )?;
            let found = source.checkout(false)?.context("a source install")?;
            assert_eq!(found.1, offered, "{hash} {at}");
            let manual = source.checkout(true)?.context("manual check")?;
            assert_eq!(manual.1, hash == &new);
        }
        assert!(source.build(tree.path())?.ends_with("omarchycode-desktop"));
        script(&tree.path().join("bin/install"), "exit 1\n")?;
        assert!(source.build(tree.path()).is_err());
        Ok(())
    }
}
