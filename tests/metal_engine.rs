//! Check discovery beside an isolated copy of the actual CLI.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use anyhow::{Result, ensure};
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
fn engine_tracks_worker_availability() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let cli = dir.path().join("cozycode");
    fs::copy(env!("CARGO_BIN_EXE_omarchycode"), &cli)?;
    let bundle = dir.path().join("cozycode-metal");
    fs::create_dir(&bundle)?;
    let pin = bundle.join("revision");
    let worker = bundle.join("cozycode");
    let check = |mode: &str, engine: &str, version: &str| -> Result<()> {
        for (arg, expected) in [("engine", engine), ("--version", version)] {
            let result = Command::new(&cli)
                .env("COZYCODE_ENGINE", mode)
                .arg(arg)
                .output()?;
            ensure!(result.status.success(), "{result:?}");
            assert_eq!(String::from_utf8(result.stdout)?.trim(), expected);
        }
        Ok(())
    };
    let rust = env!("CARGO_PKG_VERSION");
    let metal = format!(
        "Metal {} (Rust for SQLite)",
        bundle.canonicalize()?.join("cozycode").display()
    );
    fs::write(&pin, include_str!("../kern/metal.rev"))?;
    check("auto", "Rust", rust)?;
    fs::write(&worker, "#!/bin/sh\necho native\n")?;
    fs::set_permissions(&worker, fs::Permissions::from_mode(0o600))?;
    check("auto", "Rust", rust)?;
    fs::set_permissions(&worker, fs::Permissions::from_mode(0o700))?;
    check("auto", &metal, "native")?;
    check("rust", "Rust", rust)?;
    fs::write(&pin, "obsolete\n")?;
    check("auto", "Rust", rust)
}
