//! A read-only look at this machine: what each module would offer, in counts
//! and sizes only (no file names), the plans of the root verbs, and the memory
//! view in numbers. Nothing is changed.
//!
//!   cargo run -p sweep --example survey

#![expect(
    clippy::print_stdout,
    reason = "an example's only output is what it prints"
)]

use std::sync::Arc;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs();
    let now = i64::try_from(now)?;
    let context = reclaim::Context::under(std::path::Path::new(&home), now)?;
    let guard = sweep::protect(context.guard.clone(), &context.cache_home);
    let context = reclaim::Context { guard, ..context };
    let system = Arc::new(sweep::System::real());
    let scanners = sweep::scanners(sweep::SweepConfig::default(), &system);
    let scan = sweep::scan_modules(&context, &scanners, None);
    for module in &scan.modules {
        println!(
            "{:<18} available={:<5} selected={:<5} items={:<4} {:>10}  refused={} notes={} {}",
            module.module.id,
            module.available,
            module.selected,
            module.count,
            sweep::human(module.bytes),
            module.findings.refused.len(),
            module.findings.notes.len(),
            module.reason,
        );
    }
    println!(
        "total {}  selected {}",
        sweep::human(scan.total_bytes),
        sweep::human(scan.selected_bytes)
    );
    for verb in sweep::root::ROOT_VERBS {
        let args: Vec<String> = match verb.args {
            "N" => vec!["2".into()],
            "NAME..." => vec!["linux".into()],
            _ => Vec::new(),
        };
        match sweep::root_argv(verb.verb, &args) {
            Ok(plan) => println!("root {:<16} {} command(s)", verb.verb, plan.len()),
            Err(error) => println!("root {:<16} refused: {error}", verb.verb),
        }
    }
    let protected =
        sweep::root::Protected::load(std::path::Path::new(sweep::root::OMARCHY_PACKAGE_LISTS));
    println!(
        "protected packages from Omarchy's lists: {}",
        protected.listed()
    );
    let memory = sweep::memory(10, now)?;
    let quittable = memory.apps.iter().filter(|app| app.quittable).count();
    println!(
        "memory: ram {} used of {}, cache {}, swap {} used; {} apps ({} of the top 10 quittable), {} stuck",
        sweep::human(memory.ram.used_bytes),
        sweep::human(memory.ram.total_bytes),
        sweep::human(memory.ram.cache_bytes),
        sweep::human(memory.swap.used_bytes),
        memory.apps_total,
        quittable,
        memory.stuck.len(),
    );
    Ok(())
}
