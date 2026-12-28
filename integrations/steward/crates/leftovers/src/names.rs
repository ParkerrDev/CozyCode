//! The names a package's files and programs go by, from its package name.

use std::collections::BTreeSet;
use std::path::PathBuf;

/// The AUR suffixes that name a build, not the program.
const AUR_SUFFIXES: [&str; 5] = ["-bin", "-git", "-stable", "-dev", "-nightly"];

/// `name` without one AUR suffix: `steam-bin` is `steam`.
#[must_use]
pub fn strip_aur_suffix(name: &str) -> String {
    AUR_SUFFIXES
        .iter()
        .find_map(|suffix| name.strip_suffix(suffix))
        .filter(|stripped| !stripped.is_empty())
        .unwrap_or(name)
        .to_owned()
}

/// The names a package's folders are likely to have: the name with `-`, `_`
/// or nothing between its words, each also in Title-Case (`BraveSoftware`
/// style). `brave-origin-nightly` gives `brave-origin`, `brave_origin`,
/// `braveorigin`, `Brave-Origin`, `Brave_Origin` and `BraveOrigin`.
#[must_use]
pub fn variants(package: &str) -> BTreeSet<String> {
    let base = strip_aur_suffix(package);
    let words = base.replace('_', "-");
    let mut names = BTreeSet::new();
    for joiner in ["-", "_", ""] {
        names.insert(words.split('-').collect::<Vec<_>>().join(joiner));
        names.insert(title_case_join(&words, joiner));
    }
    names.insert(base);
    names.retain(|name| !name.is_empty());
    names
}

/// The programs a package is likely to have installed: its name, without an
/// AUR suffix, with `-`, `_` or nothing between words.
#[must_use]
pub fn executables(package: &str) -> BTreeSet<String> {
    let base = strip_aur_suffix(package);
    let mut names = BTreeSet::new();
    names.insert(base.replace('-', ""));
    names.insert(base.replace('_', "-"));
    names.insert(base.replace('-', "_"));
    names.insert(base);
    names.retain(|name| !name.is_empty());
    names
}

/// `s` split on `-`, each word's first letter in upper case, joined by
/// `joiner`.
fn title_case_join(s: &str, joiner: &str) -> String {
    s.split('-')
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect::<String>()
            })
        })
        .collect::<Vec<_>>()
        .join(joiner)
}

/// The folders `$PATH` names, for telling whether a program is still there.
#[must_use]
pub fn path_dirs() -> Vec<PathBuf> {
    std::env::var_os("PATH")
        .map(|path| {
            std::env::split_paths(&path)
                .take(256)
                .filter(|dir| dir.is_absolute())
                .collect()
        })
        .unwrap_or_default()
}

/// The first of `names` found as a program in one of `dirs`, if any is.
#[must_use]
pub fn found_on_path<'a>(
    names: impl IntoIterator<Item = &'a String>,
    dirs: &[PathBuf],
) -> Option<&'a String> {
    names.into_iter().take(64).find(|name| {
        !name.contains('/')
            && dirs
                .iter()
                .any(|dir| dir.join(name.as_str()).symlink_metadata().is_ok())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suffixes_go_and_variants_cover_the_common_spellings() {
        assert_eq!(strip_aur_suffix("steam-bin"), "steam");
        assert_eq!(strip_aur_suffix("neovim-git"), "neovim");
        assert_eq!(strip_aur_suffix("-bin"), "-bin");
        let names = variants("brave-origin-nightly");
        for expected in [
            "brave-origin",
            "Brave-Origin",
            "BraveOrigin",
            "brave_origin",
        ] {
            assert!(names.contains(expected), "{names:?}");
        }
        assert!(executables("foo-bar").contains("foobar"));
    }

    #[test]
    fn a_program_is_found_in_the_path_folders() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("here"), "").unwrap();
        let dirs = vec![dir.path().to_path_buf()];
        let names = ["gone".to_owned(), "here".to_owned()];
        assert_eq!(
            found_on_path(&names, &dirs).map(String::as_str),
            Some("here")
        );
        assert_eq!(found_on_path(&names[..1], &dirs), None);
    }
}
