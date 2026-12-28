//! Names for apps, the way people say them.
//!
//! The compositor knows a window by its class: `brave-browser`,
//! `org.gnome.Nautilus`, `chrome-app.hey.com__-Default`. The database keeps
//! that, since it is exact and stable. For showing, the desktop entries
//! installed on the machine know better: `Name=Brave`, `Name=Files`. An app
//! with no entry is shown as its class.

use std::collections::HashMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};

/// A desktop entry is a few kilobytes; this is far more than any is.
const MAX_ENTRY_BYTES: u64 = 64 * 1024;
/// The most desktop entries read, in all.
const MAX_ENTRIES: usize = 8_000;

/// Display names for app classes.
#[derive(Clone, Debug, Default)]
pub struct Names {
    by_key: HashMap<String, String>,
}

impl Names {
    /// No names: every app is shown as its class.
    #[must_use]
    pub fn none() -> Self {
        Self::default()
    }

    /// The names in the desktop entries of this machine: the person's own,
    /// then the system's, as the XDG rules order them.
    #[must_use]
    pub fn installed() -> Self {
        let data_home = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| {
                std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
            });
        let data_dirs = std::env::var_os("XDG_DATA_DIRS")
            .filter(|dirs| !dirs.is_empty())
            .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        let mut dirs: Vec<PathBuf> = data_home.into_iter().collect();
        dirs.extend(std::env::split_paths(&data_dirs));
        let mut names = Self::none();
        let mut budget = MAX_ENTRIES;
        for dir in dirs {
            names.read_dir(&dir.join("applications"), &mut budget);
        }
        names
    }

    /// The name to show for `app`.
    #[must_use]
    pub fn display(&self, app: &str) -> String {
        self.by_key
            .get(&app.to_lowercase())
            .cloned()
            .unwrap_or_else(|| app.to_string())
    }

    fn read_dir(&mut self, dir: &Path, budget: &mut usize) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.filter_map(Result::ok) {
            if *budget == 0 {
                return;
            }
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "desktop") {
                continue;
            }
            *budget = budget.saturating_sub(1);
            let mut text = String::new();
            let read = std::fs::File::open(&path)
                .and_then(|file| file.take(MAX_ENTRY_BYTES).read_to_string(&mut text));
            if read.is_ok() {
                let stem = path.file_stem().and_then(|stem| stem.to_str());
                self.add_entry(stem, &text);
            }
        }
    }

    /// Learn from one desktop entry, `text`, whose file is named `stem`.
    /// Names already learnt win, since the person's own entries come first.
    pub fn add_entry(&mut self, stem: Option<&str>, text: &str) {
        let mut name = None;
        let mut class = None;
        let mut in_entry = false;
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') {
                in_entry = line == "[Desktop Entry]";
            } else if in_entry {
                if let Some(value) = line.strip_prefix("Name=") {
                    name.get_or_insert(value.trim());
                } else if let Some(value) = line.strip_prefix("StartupWMClass=") {
                    class.get_or_insert(value.trim());
                }
            }
        }
        let Some(name) = name.filter(|name| !name.is_empty()) else {
            return;
        };
        for key in [class, stem]
            .into_iter()
            .flatten()
            .filter(|k| !k.is_empty())
        {
            self.by_key
                .entry(key.to_lowercase())
                .or_insert_with(|| name.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BRAVE: &str = "[Desktop Entry]\nName=Brave\nName[de]=Mutig\nStartupWMClass=Brave-browser\n\
                         Exec=brave\n[Desktop Action new-window]\nName=New Window\n";

    #[test]
    fn an_app_is_shown_by_the_name_in_its_desktop_entry() {
        let mut names = Names::none();
        names.add_entry(Some("brave-browser"), BRAVE);
        names.add_entry(Some("org.gnome.Nautilus"), "[Desktop Entry]\nName=Files\n");
        // By the class the entry names, and by the entry's own file name, in
        // either case.
        assert_eq!(names.display("Brave-browser"), "Brave");
        assert_eq!(names.display("brave-browser"), "Brave");
        assert_eq!(names.display("org.gnome.nautilus"), "Files");
        // Only the main section's Name counts, and only the unlocalised one.
        assert_ne!(names.display("brave-browser"), "New Window");
        assert_ne!(names.display("brave-browser"), "Mutig");
    }

    #[test]
    fn an_app_with_no_entry_is_shown_as_its_class() {
        let names = Names::none();
        assert_eq!(
            names.display("chrome-app.hey.com__-Default"),
            "chrome-app.hey.com__-Default"
        );
    }

    #[test]
    fn the_first_entry_wins_so_the_persons_own_come_before_the_systems() {
        let mut names = Names::none();
        names.add_entry(Some("kitty"), "[Desktop Entry]\nName=My Kitty\n");
        names.add_entry(Some("kitty"), "[Desktop Entry]\nName=kitty\n");
        assert_eq!(names.display("kitty"), "My Kitty");
    }

    #[test]
    fn an_entry_with_no_name_teaches_nothing() {
        let mut names = Names::none();
        names.add_entry(Some("x"), "[Desktop Entry]\nExec=x\n");
        names.add_entry(Some("y"), "[Desktop Entry]\nName=\n");
        assert_eq!(names.display("x"), "x");
        assert_eq!(names.display("y"), "y");
    }

    #[test]
    fn entries_are_read_from_a_directory_of_them() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("brave-browser.desktop"), BRAVE).unwrap();
        std::fs::write(dir.path().join("notes.txt"), "[Desktop Entry]\nName=No\n").unwrap();
        let mut names = Names::none();
        let mut budget = 10;
        names.read_dir(dir.path(), &mut budget);
        assert_eq!(names.display("brave-browser"), "Brave");
        assert_eq!(names.display("notes"), "notes");
        assert_eq!(budget, 9);
        // With no budget left nothing is read.
        let mut none = Names::none();
        none.read_dir(dir.path(), &mut 0);
        assert_eq!(none.display("brave-browser"), "brave-browser");
    }
}
