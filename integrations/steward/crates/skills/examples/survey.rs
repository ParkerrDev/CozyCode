//! A read-only look at this machine: the inventory's counts and the
//! duplicates scanner's findings, or the whole inventory as JSON with
//! `--json`.
//!
//!   cargo run -p skills --example survey [-- --json]

#![expect(clippy::print_stdout, reason = "an example's whole job is to print")]

use reclaim::{Context, Scanner};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs();
    let context = Context::under(std::path::Path::new(&home), i64::try_from(now)?)?;
    let inventory = skills::inventory(&context);
    if std::env::args().any(|arg| arg == "--json") {
        println!("{}", serde_json::to_string_pretty(&inventory)?);
        return Ok(());
    }
    println!(
        "skills {}  plugins {}  mcp servers {}  notes {}",
        inventory.skills.len(),
        inventory.plugins.len(),
        inventory.mcp.len(),
        inventory.notes.len()
    );
    for total in &inventory.totals {
        println!(
            "  {:<9} skills {:>3}  loaded {:>3}  mcp {:>3}  ~{:>5} tok/turn  running {}",
            total.agent.as_str(),
            total.skills,
            total.loaded,
            total.mcp_servers,
            total.tokens_per_turn,
            total.running
        );
    }
    println!(
        "attention {}  synced skills {}  synced mcp {}",
        inventory.attention.len(),
        inventory.sync.skills.len(),
        inventory.sync.mcp.len()
    );
    duplicates(&context);
    Ok(())
}

fn duplicates(context: &Context) {
    let findings = skills::Duplicates::default().scan(context);
    let bytes: u64 = findings
        .candidates
        .iter()
        .map(|candidate| candidate.bytes)
        .sum();
    println!(
        "duplicates: {} candidates, {} items, {} bytes, {} refused",
        findings.candidates.len(),
        findings
            .candidates
            .iter()
            .map(|c| c.items.len())
            .sum::<usize>(),
        bytes,
        findings.refused.len()
    );
    for candidate in &findings.candidates {
        println!(
            "  {} ({} bytes, {:?}/{:?})",
            candidate.title, candidate.bytes, candidate.risk, candidate.confidence
        );
        for fact in &candidate.evidence {
            println!("    {}", fact.fact);
        }
    }
    for refused in &findings.refused {
        println!("  refused {}: {}", refused.what, refused.why);
    }
}
