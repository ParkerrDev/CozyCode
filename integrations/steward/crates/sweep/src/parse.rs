//! Reading what other tools print: sizes in their many spellings, paccache's
//! dry run, the journal's disk usage, `pacman -Qi`, `docker system df` and a
//! launcher's `Exec=` line.

/// The most lines of a tool's output that are read.
pub const MAX_LINES: usize = 100_000;

/// Bytes in a size as tools print it: `830.2 MiB` (paccache), `1.2GB` and
/// `12kB` (docker, decimal), `1.4G` and `512K` (journalctl, binary). Zero
/// for anything else.
#[must_use]
pub fn to_bytes(raw: &str) -> u64 {
    let text: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    let split = text
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let Some(multiplier) = multiplier(&unit.to_ascii_lowercase()) else {
        return 0;
    };
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    if whole.is_empty() || !whole.bytes().all(|b| b.is_ascii_digit()) {
        return 0;
    }
    if !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return 0;
    }
    let fraction: String = fraction.chars().take(6).collect();
    let scale = 10_u128.pow(u32::try_from(fraction.len()).unwrap_or(0));
    let Ok(whole) = whole.parse::<u128>() else {
        return 0;
    };
    let fraction = fraction.parse::<u128>().unwrap_or(0);
    let total = whole.saturating_mul(multiplier).saturating_add(
        fraction
            .saturating_mul(multiplier)
            .checked_div(scale)
            .unwrap_or(0),
    );
    u64::try_from(total).unwrap_or(u64::MAX)
}

fn multiplier(unit: &str) -> Option<u128> {
    Some(match unit {
        "" | "b" => 1,
        "kb" => 1_000,
        "k" | "kib" => 1 << 10,
        "mb" => 1_000_000,
        "m" | "mib" => 1 << 20,
        "gb" => 1_000_000_000,
        "g" | "gib" => 1 << 30,
        "tb" => 1_000_000_000_000,
        "t" | "tib" => 1 << 40,
        _ => return None,
    })
}

/// The bytes a paccache dry run says it would save, from its last line:
/// `==> finished dry run: 12 candidates (disk space saved: 830.2 MiB)`.
#[must_use]
pub fn paccache_saved(output: &str) -> u64 {
    let last = output.lines().take(MAX_LINES).last().unwrap_or_default();
    last.split_once("disk space saved: ")
        .and_then(|(_, rest)| rest.split_once(')'))
        .map_or(0, |(size, _)| to_bytes(size))
}

/// The bytes `journalctl --disk-usage` reports:
/// `Archived and active journals take up 1.2G in the file system.`
#[must_use]
pub fn journal_usage(output: &str) -> u64 {
    output
        .lines()
        .take(MAX_LINES)
        .find_map(|line| line.split_once("take up "))
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .map_or(0, to_bytes)
}

/// Each package's name and installed size from `pacman -Qi`.
#[must_use]
pub fn pacman_sizes(output: &str) -> Vec<(String, u64)> {
    let mut found = Vec::new();
    let mut name: Option<String> = None;
    for line in output.lines().take(MAX_LINES) {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        match key.trim() {
            "Name" => name = Some(value.trim().to_owned()),
            "Installed Size" => {
                if let Some(name) = name.take() {
                    found.push((name, to_bytes(value)));
                }
            }
            _ => {}
        }
    }
    found
}

/// Each type and its reclaimable bytes from
/// `docker system df --format '{{.Type}}\t{{.Reclaimable}}'`, volumes left
/// out: they are never touched.
#[must_use]
pub fn docker_reclaimable(output: &str) -> Vec<(String, u64)> {
    output
        .lines()
        .take(64)
        .filter_map(|line| line.split_once('\t'))
        .filter(|(kind, _)| kind.trim() != "Local Volumes")
        .map(|(kind, size)| {
            let size = size.split_whitespace().next().unwrap_or_default();
            (kind.trim().to_owned(), to_bytes(size))
        })
        .filter(|(_, bytes)| *bytes > 0)
        .collect()
}

/// The program a launcher runs: its first `Exec=` line's first word, past an
/// `env` and its `NAME=value` settings, without quotes. `TryExec` is left
/// alone, as Cleaner does: a failing `TryExec` only hides an entry.
#[must_use]
pub fn desktop_program(text: &str) -> Option<String> {
    let line = text
        .lines()
        .take(MAX_LINES)
        .find_map(|line| line.strip_prefix("Exec="))?;
    let mut words = line.split_whitespace().peekable();
    if words
        .peek()
        .is_some_and(|word| *word == "env" || word.ends_with("/env"))
    {
        words.next();
    }
    let program = words.find(|word| !word.contains('=') || word.starts_with('/'))?;
    let program = program.trim_matches('"');
    (!program.is_empty()).then(|| program.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_in_every_spelling() {
        assert_eq!(to_bytes("830.2 MiB"), 870_527_795);
        assert_eq!(to_bytes("1.2GB"), 1_200_000_000);
        assert_eq!(to_bytes("12kB"), 12_000);
        assert_eq!(to_bytes("1.5G"), 1_610_612_736);
        assert_eq!(to_bytes("512K"), 524_288);
        assert_eq!(to_bytes("42"), 42);
        assert_eq!(to_bytes("0B"), 0);
        assert_eq!(to_bytes("lots"), 0);
        assert_eq!(to_bytes("1.2.3G"), 0);
        assert_eq!(to_bytes("9 parsecs"), 0);
    }

    #[test]
    fn paccache_and_the_journal() {
        let dry = "==> candidate packages:\n/var/cache/pacman/pkg/a.pkg.tar.zst\n\
                   ==> finished dry run: 3 candidates (disk space saved: 1.5 GiB)\n";
        assert_eq!(paccache_saved(dry), 1_610_612_736);
        assert_eq!(
            paccache_saved("==> no candidate packages found for pruning\n"),
            0
        );
        let usage = "Archived and active journals take up 1.2G in the file system.\n";
        assert_eq!(journal_usage(usage), 1_288_490_188);
        assert_eq!(journal_usage("No journal files were found.\n"), 0);
    }

    #[test]
    fn pacman_and_docker() {
        let qi = "Name            : foo\nVersion         : 1\nInstalled Size  : 1.50 MiB\n\n\
                  Name            : bar\nInstalled Size  : 12.00 KiB\n";
        assert_eq!(
            pacman_sizes(qi),
            vec![("foo".into(), 1_572_864), ("bar".into(), 12_288)]
        );
        let df = "Images\t1.2GB (50%)\nContainers\t0B (0%)\nLocal Volumes\t9GB (100%)\nBuild Cache\t300MB\n";
        assert_eq!(
            docker_reclaimable(df),
            vec![
                ("Images".into(), 1_200_000_000),
                ("Build Cache".into(), 300_000_000)
            ]
        );
    }

    #[test]
    fn a_launchers_program() {
        assert_eq!(
            desktop_program("[Desktop Entry]\nExec=env A=1 B=2 \"/opt/x/app\" %U\n").as_deref(),
            Some("/opt/x/app")
        );
        assert_eq!(
            desktop_program("Exec=gimp %F\nExec=other").as_deref(),
            Some("gimp")
        );
        assert_eq!(desktop_program("Name=nothing\n"), None);
        assert_eq!(desktop_program("Exec=\n"), None);
    }
}
