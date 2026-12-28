//! Locate bundled helpers even after an update replaces a running binary.
use std::{env, io, path::PathBuf};

/// Directory containing the running app and its sibling programs.
///
/// Linux resolves symlinks for `current_exe`, but appends " (deleted)" when
/// an installer replaces the file. Only the directory needs to exist.
///
/// # Errors
/// Returns an error when the executable or its directory cannot be located.
pub fn install_dir() -> io::Result<PathBuf> {
    let app = env::current_exe()?;
    #[cfg(not(target_os = "linux"))]
    let app = app.canonicalize()?;
    app.parent()
        .ok_or_else(|| io::Error::other("Missing application directory"))?
        .canonicalize()
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::install_dir;
    use crate::Store;
    use std::{env, fs, process::Command};

    #[test]
    fn send_helpers_survive_replacement() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let exe = env::current_exe()?;
        let name = "install::tests::send_helpers_survive_replacement";
        if let Some(path) = env::var_os("COZYCODE_TEST_REPLACE") {
            let root = std::path::PathBuf::from(path);
            let copy = root.join("running-test");
            anyhow::ensure!(exe == copy && root.join("replacement").is_file());
            fs::rename(root.join("replacement"), copy)?;
            assert!(!env::current_exe()?.exists());
            assert_eq!(install_dir()?, root);
            fs::write(
                dir.path().join("providers.json"),
                r#"[{"name":"Echo","command":"cat","args":[]}]"#,
            )?;
            let store = Store::at(dir.path())?;
            let _shims = store.shims()?;
            let id = store.thread(1, "Echo", None)?;
            let cancel = std::sync::atomic::AtomicBool::new(false);
            store.run(id, "after update", &cancel, |_| {})?;
            let messages = store.messages(id)?;
            assert!(
                messages
                    .last()
                    .is_some_and(|m| m.role == "assistant" && m.body.contains("after update"))
            );
            return Ok(());
        }
        let root = dir.path().canonicalize()?;
        let copy = root.join("running-test");
        fs::copy(exe, &copy)?;
        fs::write(root.join("replacement"), b"new build")?;
        let result = Command::new(copy)
            .args(["--exact", name])
            .env("COZYCODE_TEST_REPLACE", root)
            .output()?;
        anyhow::ensure!(result.status.success(), "{result:?}");
        Ok(())
    }
}
