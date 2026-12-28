//! pacman's local database, read as the person: every installed package, its
//! install date, whether it was installed on purpose, what it depends on and
//! provides, and the files of it that the suggesters care about (its programs
//! and its desktop entries).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The most packages read.
pub const MAX_PACKAGES: usize = 50_000;
/// The most bytes of one `desc` or `files` read.
const MAX_FILE: u64 = 32 * 1024 * 1024;
/// The most lines of one `files` read.
const MAX_LINES: usize = 1_000_000;

/// One installed package.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Package {
    pub name: String,
    pub version: String,
    /// When it was installed or last upgraded, seconds since the epoch.
    pub installed: i64,
    /// Installed on purpose, not as a dependency.
    pub explicit: bool,
    /// Installed size in bytes.
    pub size: u64,
    /// The names it depends on, version constraints taken off.
    pub depends: Vec<String>,
    /// The names it provides, version constraints taken off.
    pub provides: Vec<String>,
    /// Its programs: files under `/usr/bin`, absolute.
    pub programs: Vec<String>,
    /// Its desktop entries: files under `/usr/share/applications`, absolute.
    pub desktop: Vec<String>,
}

/// Every installed package, and who needs whom.
#[derive(Clone, Debug, Default)]
pub struct Pacman {
    pub packages: BTreeMap<String, Package>,
    /// Every name some installed package depends on.
    needed: BTreeSet<String>,
    /// Which package owns each desktop entry.
    desktop_owner: BTreeMap<String, String>,
}

/// A name with any version constraint taken off: `glibc>=2.40` is `glibc`.
fn bare(name: &str) -> String {
    name.split(['<', '>', '=', ':'])
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned()
}

/// The sections of a `desc` file: `%NAME%` and the lines under it.
fn sections(text: &str) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut current: Option<String> = None;
    for line in text.lines().take(MAX_LINES) {
        let line = line.trim();
        if line.starts_with('%') && line.ends_with('%') && line.len() > 2 {
            current = Some(line.trim_matches('%').to_owned());
        } else if line.is_empty() {
            current = None;
        } else if let Some(name) = &current {
            out.entry(name.clone()).or_default().push(line.to_owned());
        }
    }
    out
}

/// One package from the text of its `desc` and `files`.
#[must_use]
pub fn parse(desc: &str, files: &str) -> Option<Package> {
    let desc = sections(desc);
    let first = |key: &str| desc.get(key).and_then(|lines| lines.first()).cloned();
    let list = |key: &str| -> Vec<String> {
        desc.get(key)
            .map(|lines| lines.iter().map(|line| bare(line)).collect())
            .unwrap_or_default()
    };
    let name = first("NAME")?;
    let mut package = Package {
        name,
        version: first("VERSION").unwrap_or_default(),
        installed: first("INSTALLDATE")
            .and_then(|date| date.parse().ok())
            .unwrap_or(0),
        explicit: first("REASON").is_none_or(|reason| reason == "0"),
        size: first("SIZE")
            .and_then(|size| size.parse().ok())
            .unwrap_or(0),
        depends: list("DEPENDS"),
        provides: list("PROVIDES"),
        ..Package::default()
    };
    for file in sections(files).remove("FILES").unwrap_or_default() {
        if let Some(program) = file.strip_prefix("usr/bin/") {
            if !program.is_empty() && !program.contains('/') {
                package.programs.push(format!("/{file}"));
            }
        } else if file.starts_with("usr/share/applications/")
            && Path::new(&file)
                .extension()
                .is_some_and(|ext| ext == "desktop")
        {
            package.desktop.push(format!("/{file}"));
        }
    }
    Some(package)
}

impl Pacman {
    /// The packages in `local` (`/var/lib/pacman/local`).
    ///
    /// # Errors
    ///
    /// When the folder cannot be read at all.
    pub fn load(local: &Path) -> std::io::Result<Self> {
        let mut packages = Vec::new();
        for entry in std::fs::read_dir(local)?.flatten().take(MAX_PACKAGES) {
            let dir = entry.path();
            let Ok(desc) = super::read_small(&dir.join("desc"), MAX_FILE) else {
                continue;
            };
            let files = super::read_small(&dir.join("files"), MAX_FILE).unwrap_or_default();
            if let Some(package) = parse(&desc, &files) {
                packages.push(package);
            }
        }
        Ok(Self::from_packages(packages))
    }

    /// The index over `packages`.
    #[must_use]
    pub fn from_packages(packages: Vec<Package>) -> Self {
        let mut index = Self::default();
        for package in packages {
            index.needed.extend(package.depends.iter().cloned());
            for entry in &package.desktop {
                index
                    .desktop_owner
                    .insert(entry.clone(), package.name.clone());
            }
            index.packages.insert(package.name.clone(), package);
        }
        index
    }

    /// Whether another installed package depends on `name`, by its name or
    /// by anything it provides.
    #[must_use]
    pub fn needed(&self, name: &str) -> bool {
        let Some(package) = self.packages.get(name) else {
            return false;
        };
        self.needed.contains(name)
            || package
                .provides
                .iter()
                .any(|provided| self.needed.contains(provided))
    }

    /// The package that owns the desktop entry at `path`.
    #[must_use]
    pub fn owner_of_entry(&self, path: &Path) -> Option<&Package> {
        let name = self.desktop_owner.get(&*path.to_string_lossy())?;
        self.packages.get(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DESC: &str = "%NAME%\nmpv\n\n%VERSION%\n1:0.41.0-6\n\n%INSTALLDATE%\n1791665857\n\n\
                        %SIZE%\n6656527\n\n%DEPENDS%\nffmpeg\nglibc>=2.40\n\n%PROVIDES%\nlibmpv.so=2-64\n";
    const FILES: &str = "%FILES%\nusr/\nusr/bin/\nusr/bin/mpv\nusr/share/applications/mpv.desktop\n\
                         usr/share/doc/mpv/x\n\n%BACKUP%\n";

    #[test]
    fn a_package_is_read_from_its_desc_and_files() {
        let package = parse(DESC, FILES).unwrap();
        assert_eq!(package.name, "mpv");
        assert_eq!(package.installed, 1_791_665_857);
        assert!(package.explicit);
        assert_eq!(package.size, 6_656_527);
        assert_eq!(package.depends, ["ffmpeg", "glibc"]);
        assert_eq!(package.provides, ["libmpv.so"]);
        assert_eq!(package.programs, ["/usr/bin/mpv"]);
        assert_eq!(package.desktop, ["/usr/share/applications/mpv.desktop"]);
        let dependency = parse(&format!("{DESC}\n%REASON%\n1\n"), "").unwrap();
        assert!(!dependency.explicit);
    }

    #[test]
    fn a_package_something_depends_on_is_needed_by_name_or_by_what_it_provides() {
        let mpv = parse(DESC, FILES).unwrap();
        let celluloid = Package {
            name: "celluloid".into(),
            depends: vec!["libmpv.so".into()],
            ..Package::default()
        };
        let lonely = Package {
            name: "lonely".into(),
            ..Package::default()
        };
        let index = Pacman::from_packages(vec![mpv, celluloid, lonely]);
        assert!(index.needed("mpv"));
        assert!(!index.needed("lonely"));
        assert!(!index.needed("missing"));
        let owner = index
            .owner_of_entry(Path::new("/usr/share/applications/mpv.desktop"))
            .unwrap();
        assert_eq!(owner.name, "mpv");
    }
}
