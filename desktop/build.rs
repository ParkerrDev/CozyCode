// The installer gives both targets one number. Standalone cargo builds use
// the same epoch and expose their own build time.
use std::{
    env,
    error::Error,
    io::Write,
    time::{SystemTime, UNIX_EPOCH},
};

fn main() -> Result<(), Box<dyn Error>> {
    let mut log = std::io::stdout().lock();
    for name in ["COZYCODE_BUILD", "COZYCODE_SIGNER"] {
        writeln!(log, "cargo:rerun-if-env-changed={name}")?;
    }
    for file in [
        "src",
        "../assets",
        "../src",
        "../remote/src",
        "../Cargo.lock",
        "Cargo.toml",
        "build.rs",
    ] {
        writeln!(log, "cargo:rerun-if-changed={file}")?;
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let number = env::var("COZYCODE_BUILD")
        .ok()
        .map(|v| v.parse::<u64>())
        .transpose()?
        .unwrap_or_else(|| now.saturating_sub(1_767_225_600).max(1));
    writeln!(log, "cargo:rustc-env=COZYCODE_BUILD={number}")?;
    Ok(())
}
