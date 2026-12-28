//! The usage report or the audit of this machine as JSON, with the caches
//! in a folder given as the second argument (none keeps nothing and asks no
//! server).
//!
//!   cargo run --release -p harness --example report -- usage|audit [DIR]

#![expect(clippy::print_stdout, reason = "an example's whole job is to print")]

use reclaim::Context;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs();
    let context = Context::under(std::path::Path::new(&home), i64::try_from(now)?)?;
    let mut options = harness::Options::from_process();
    let dir = std::env::args().nth(2).map(std::path::PathBuf::from);
    options.ask_servers = dir.is_some();
    options.state_dir.clone_from(&dir);
    options.data_dir = dir;
    let (usage, audit) = harness::reports(&context, &options);
    if std::env::args().nth(1).as_deref() == Some("audit") {
        println!("{}", serde_json::to_string_pretty(&audit)?);
    } else {
        println!("{}", serde_json::to_string_pretty(&usage)?);
    }
    Ok(())
}
