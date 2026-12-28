//! A read-only look at a home folder: what the report, the duplicates and the
//! backups find, as counts and sizes and no names.
//!
//! It takes two arguments: the home folder, and a state folder that holds the
//! scan cache and the hash cache for this run, so nothing in the home folder
//! is written to. Nothing anywhere is removed.

#![expect(clippy::print_stdout, reason = "an example prints its findings")]

use disk::{Backups, BackupsConfig, Cache, Duplicates, DuplicatesConfig, ReportOptions};
use reclaim::{Findings, Risk, Scanner};
use std::path::PathBuf;
use std::time::Instant;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let home = PathBuf::from(args.next().ok_or("give HOME")?);
    let state = PathBuf::from(args.next().ok_or("give STATE_DIR")?);
    let now = i64::try_from(disktree_scanner::unix_now())?;
    let context = reclaim::Context::under(&home, now)?;

    let started = Instant::now();
    let mut options = ReportOptions::new(&home);
    options.cache = Cache::At(state.join("scan-cache.redb"));
    options.depth = 1;
    let report = disk::report(&options)?;
    println!(
        "report: {} files, {} dirs, {} bytes, {} children listed, {} omitted, freshness {}, complete {}, {:.1?}",
        report.stats.files,
        report.stats.dirs,
        report.tree.bytes,
        report.tree.children.len(),
        report.tree.omitted,
        report.freshness.status,
        report.complete,
        started.elapsed()
    );
    for child in &report.tree.children {
        println!(
            "  {:?} {:?} {} bytes",
            child.category, child.reclaim, child.bytes
        );
    }

    let started = Instant::now();
    let duplicates = Duplicates::new(DuplicatesConfig {
        state_dir: Some(state.clone()),
        ..DuplicatesConfig::default()
    })
    .scan(&context);
    summary("duplicates", &duplicates, started);

    let started = Instant::now();
    let backups = Backups::new(BackupsConfig::default()).scan(&context);
    summary("backups", &backups, started);
    Ok(())
}

fn summary(name: &str, findings: &Findings, started: Instant) {
    let bytes: u64 = findings
        .candidates
        .iter()
        .map(|candidate| candidate.bytes)
        .sum();
    let items: usize = findings
        .candidates
        .iter()
        .map(|candidate| candidate.items.len())
        .sum();
    let high = findings
        .candidates
        .iter()
        .filter(|candidate| candidate.risk == Risk::High)
        .count();
    println!(
        "{name}: {} candidates ({high} high risk), {items} items, {bytes} bytes, {} refused, notes {:?}, {:.1?}",
        findings.candidates.len(),
        findings.refused.len(),
        findings.notes,
        started.elapsed()
    );
    let mut sizes: Vec<u64> = findings
        .candidates
        .iter()
        .map(|candidate| candidate.bytes)
        .collect();
    sizes.sort_unstable_by(|a, b| b.cmp(a));
    println!(
        "  largest five: {:?}",
        sizes.get(..5.min(sizes.len())).unwrap_or_default()
    );
}
