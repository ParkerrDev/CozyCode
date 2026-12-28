//! A read-only look at this machine: runs both scanners and prints counts and
//! sizes, never paths. Nothing is removed.
//!
//!   cargo run -p caches --example scan

#![expect(clippy::print_stdout, reason = "an example's whole job is to print")]

use reclaim::{Context, Findings, Scanner};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let home = PathBuf::from(std::env::var("HOME")?);
    let now = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs(),
    )?;
    let mut context = Context::under(&home, now)?;
    let tmp = std::env::temp_dir();
    context.guard = context.guard.with_root(&tmp);
    let rules = caches::Rules::load(&context.config_home.join("steward/caches.toml"))?;
    let roots = caches::ProjectScanner::default_roots(&home);
    let started = std::time::Instant::now();
    let project = caches::ProjectScanner::new(rules.clone(), roots).scan(&context);
    summary("caches.project", &project, started.elapsed());
    let started = std::time::Instant::now();
    let global = caches::GlobalScanner::new(rules).scan(&context);
    summary("caches.global", &global, started.elapsed());
    for candidate in &global.candidates {
        println!(
            "  {} items={} {:.1} MiB risk={:?}",
            candidate.id,
            candidate.items.len(),
            mib(candidate.bytes),
            candidate.risk
        );
    }
    for refused in &global.refused {
        if refused.what.starts_with("rule ") {
            println!("  refused {}: {}", refused.what, refused.why);
        }
    }
    Ok(())
}

#[expect(clippy::cast_precision_loss, reason = "a rough figure for people")]
fn mib(bytes: u64) -> f64 {
    bytes as f64 / 1_048_576.0
}

fn summary(name: &str, findings: &Findings, took: std::time::Duration) {
    let bytes = findings
        .candidates
        .iter()
        .fold(0_u64, |sum, candidate| sum.saturating_add(candidate.bytes));
    let items: usize = findings
        .candidates
        .iter()
        .map(|candidate| candidate.items.len())
        .sum();
    println!(
        "{name}: {} candidates, {items} items, {:.1} MiB, {} refused, {} notes, {:.1} s",
        findings.candidates.len(),
        mib(bytes),
        findings.refused.len(),
        findings.notes.len(),
        took.as_secs_f64()
    );
    let mut reasons: BTreeMap<String, usize> = BTreeMap::new();
    for refused in &findings.refused {
        let head: String = refused
            .why
            .split([':', '(', ','])
            .next()
            .unwrap_or_default()
            .trim()
            .to_owned();
        let count = reasons.entry(head).or_default();
        *count = count.saturating_add(1);
    }
    for (why, count) in reasons {
        println!("  refused x{count}: {why}");
    }
}
