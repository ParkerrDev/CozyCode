//! `usage.packages`: packages installed on purpose whose programs are never
//! run.
//!
//! Only packages installed explicitly, that nothing installed depends on,
//! that Omarchy's lists do not name, and that have no desktop entry (those
//! are `usage.apps`'). Of those, one installed before the install bar whose
//! programs under `/usr/bin` were all last run (by access time; `/` is
//! `relatime`) before the bar is offered for `pacman -Rns`, through pkexec.

use super::machine::Machine;
use super::pacman::Package;
use super::{Bar, DAY, Times, day_label, human};
use reclaim::{
    Action, Candidate, Confidence, Context, Evidence, Findings, Item, Kind, Refused, Risk, Scanner,
};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The scanner's name.
pub const NAME: &str = "usage.packages";

/// The `usage.packages` suggester.
#[derive(Debug, Clone)]
pub struct Packages {
    pub machine: Arc<Machine>,
    pub bar: Bar,
    /// Days since installing before a package may be offered.
    pub installed_days: u64,
}

/// When each program was last run, the latest first; a program that cannot
/// be looked at is left out.
fn runs(package: &Package) -> Vec<(i64, PathBuf)> {
    let mut out: Vec<(i64, PathBuf)> = package
        .programs
        .iter()
        .filter_map(|program| {
            let meta = std::fs::metadata(program).ok()?;
            Some((meta.atime(), PathBuf::from(program)))
        })
        .collect();
    out.sort_by_key(|run| std::cmp::Reverse(run.0));
    out
}

/// How sure: never run since installing, or not for twice the bar, is high.
fn confidence(last: i64, installed: i64, cutoff: i64, bar_days: u64) -> Confidence {
    let bar = i64::try_from(bar_days)
        .unwrap_or(i64::MAX)
        .saturating_mul(DAY);
    let far = cutoff.saturating_sub(bar);
    if last <= installed.saturating_add(super::SAME_MOMENT) || last < far {
        Confidence::High
    } else {
        Confidence::Medium
    }
}

impl Packages {
    /// Why `package` is not even looked at, when it is not.
    fn skipped(package: &Package, installed_cutoff: i64) -> bool {
        !package.explicit
            || !package.desktop.is_empty()
            || package.programs.is_empty()
            || package.installed >= installed_cutoff
    }

    fn judge(&self, package: &Package, context: &Context, findings: &mut Findings) {
        let cutoff = self.bar.cutoff(context.now);
        let runs = runs(package);
        let Some((last, program)) = runs.first() else {
            return;
        };
        if *last >= cutoff {
            return;
        }
        let refuse = |why: String| Refused {
            what: package.name.clone(),
            why,
        };
        if self.machine.protected().contains(&package.name) {
            let why = "never offered: the system or Omarchy needs it".to_owned();
            findings.refused.push(refuse(why));
            return;
        }
        if self.machine.pacman().is_ok_and(|p| p.needed(&package.name)) {
            let why = "another installed package depends on it".to_owned();
            findings.refused.push(refuse(why));
            return;
        }
        if let Some((_, running)) = runs.iter().find(|(_, p)| self.machine.running().has(p)) {
            findings
                .refused
                .push(refuse(format!("{} is running now", running.display())));
            return;
        }
        let candidate = self.candidate(package, (*last, program), runs.len(), context.now);
        findings.candidates.push(candidate);
    }

    fn candidate(
        &self,
        package: &Package,
        last: (i64, &Path),
        programs: usize,
        now: i64,
    ) -> Candidate {
        let (atime, program) = last;
        let cutoff = self.bar.cutoff(now);
        let evidence = vec![
            Evidence::at(
                format!(
                    "None of its {programs} programs run since {} ({} days ago); the latest was {}",
                    day_label(atime),
                    Times::days_since(atime, now),
                    program.display()
                ),
                atime,
            ),
            Evidence::at(
                format!(
                    "Installed on purpose on {} ({} days ago), and nothing depends on it",
                    day_label(package.installed),
                    Times::days_since(package.installed, now)
                ),
                package.installed,
            ),
            Evidence::fact(format!("{} installed", human(package.size))),
            self.bar.evidence("packages"),
        ];
        Candidate {
            id: format!("{NAME}:{}", package.name),
            source: NAME.to_owned(),
            kind: Kind::Package,
            title: package.name.clone(),
            detail: format!(
                "The pacman package {} {}; removing it asks for your password",
                package.name, package.version
            ),
            bytes: package.size,
            risk: Risk::Medium,
            confidence: confidence(atime, package.installed, cutoff, self.bar.days),
            evidence,
            items: vec![Item {
                key: format!("package:{}", package.name),
                label: format!("pacman -Rns {}", package.name),
                bytes: package.size,
                modified: None,
                action: Action::Root {
                    verb: "remove-packages".to_owned(),
                    args: vec![package.name.clone()],
                },
            }],
        }
    }
}

impl Scanner for Packages {
    fn name(&self) -> &'static str {
        NAME
    }

    fn scan(&self, context: &Context) -> Findings {
        let mut findings = Findings::default();
        if let Some(note) = super::atime_note(&self.machine, Path::new("/usr/bin")) {
            findings.notes.push(note);
            return findings;
        }
        let pacman = match self.machine.pacman() {
            Ok(pacman) => pacman,
            Err(why) => {
                findings.notes.push(format!("No packages to judge: {why}"));
                return findings;
            }
        };
        let days = i64::try_from(self.installed_days).unwrap_or(i64::MAX);
        let installed_cutoff = context.now.saturating_sub(days.saturating_mul(DAY));
        let cutoff = self.bar.cutoff(context.now);
        if let Some(oldest) = pacman.packages.values().map(|p| p.installed).min()
            && oldest > cutoff
        {
            findings.notes.push(format!(
                "The oldest package was installed on {}, {} days ago, and a package must go unrun for {} days: none can be offered yet",
                day_label(oldest),
                Times::days_since(oldest, context.now),
                self.bar.days
            ));
        }
        for package in pacman.packages.values() {
            if !Self::skipped(package, installed_cutoff) {
                self.judge(package, context, &mut findings);
            }
        }
        findings
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_run_since_installing_is_sure_and_lately_is_less_so() {
        let cutoff = 100 * DAY;
        assert_eq!(confidence(10, 10, cutoff, 90), Confidence::High);
        assert_eq!(confidence(99 * DAY, 10, cutoff, 90), Confidence::Medium);
        assert_eq!(confidence(DAY, 0, cutoff, 90), Confidence::High);
    }

    #[test]
    fn only_explicit_packages_with_programs_and_no_launcher_are_looked_at() {
        let mut package = Package {
            name: "x".into(),
            explicit: true,
            installed: 0,
            programs: vec!["/usr/bin/x".into()],
            ..Package::default()
        };
        assert!(!Packages::skipped(&package, 10));
        package
            .desktop
            .push("/usr/share/applications/x.desktop".into());
        assert!(Packages::skipped(&package, 10));
        package.desktop.clear();
        package.installed = 20;
        assert!(Packages::skipped(&package, 10));
    }
}
