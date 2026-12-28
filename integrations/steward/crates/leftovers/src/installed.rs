//! What is installed now, from pacman's local database
//! (`/var/lib/pacman/local`), which everyone can read.
//!
//! Each installed package is a folder named `NAME-VERSION-RELEASE`, and its
//! `files` lists what it owns, relative to `/`. Only what it owns under the
//! home folder matters here.

use crate::Error;
use std::collections::BTreeSet;
use std::io::BufRead;
use std::path::{Path, PathBuf};

/// The most packages read from the database.
pub const MAX_PACKAGES: usize = 50_000;
/// The most lines read from one package's `files`.
pub const MAX_FILE_LINES: usize = 1_000_000;

/// The installed packages, and the paths under the home folder they own.
#[derive(Debug, Clone, Default)]
pub struct Installed {
    /// Package names.
    pub names: BTreeSet<String>,
    /// Owned paths under the home folder, absolute, without a trailing slash.
    pub owned: BTreeSet<PathBuf>,
}

impl Installed {
    /// Reads the local database at `local`, keeping owned paths under `home`.
    ///
    /// # Errors
    /// When the database folder cannot be read, or holds no package at all
    /// (an empty database would make every package look removed).
    pub fn load(local: &Path, home: &Path) -> Result<Self, Error> {
        let entries = std::fs::read_dir(local).map_err(|source| Error::Io {
            path: local.to_path_buf(),
            source,
        })?;
        let mut installed = Self::default();
        for entry in entries.take(MAX_PACKAGES).flatten() {
            let folder = entry.file_name();
            let Some(name) = folder.to_str().and_then(name_of_entry) else {
                continue;
            };
            installed.names.insert(name.to_owned());
            installed.read_files(&entry.path().join("files"), home);
        }
        if installed.names.is_empty() {
            return Err(Error::NoPackages(local.to_path_buf()));
        }
        Ok(installed)
    }

    /// Adds the home paths one `files` list names. A list that cannot be read
    /// adds nothing: the name check still holds for that package.
    fn read_files(&mut self, files: &Path, home: &Path) {
        let Ok(file) = std::fs::File::open(files) else {
            return;
        };
        let reader = std::io::BufReader::new(file);
        for line in reader.lines().take(MAX_FILE_LINES).map_while(Result::ok) {
            let line = line.trim().trim_end_matches('/');
            if line.is_empty() || line.starts_with('%') {
                continue;
            }
            let path = Path::new("/").join(line);
            if path.starts_with(home) {
                self.owned.insert(path);
            }
        }
    }

    /// Whether a package of this name is installed.
    #[must_use]
    pub fn has(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    /// The installed package that owns `path` or something inside it, by
    /// path: whether any owned path is `path` or lies under it.
    #[must_use]
    pub fn owns_within(&self, path: &Path) -> Option<&Path> {
        self.owned
            .range(path.to_path_buf()..)
            .take(1)
            .map(PathBuf::as_path)
            .find(|owned| owned.starts_with(path))
    }
}

/// The package name in a database folder's name, `NAME-VERSION-RELEASE`:
/// neither the version nor the release has a `-` in it.
#[must_use]
pub fn name_of_entry(folder: &str) -> Option<&str> {
    let mut parts = folder.rsplitn(3, '-');
    let _release = parts.next()?;
    let _version = parts.next()?;
    let name = parts.next()?;
    plain_name(name).then_some(name)
}

/// Whether `name` is a plain package name: letters, digits and `@._+-`, not
/// starting with `-` or `.`, and no longer than 256 bytes.
#[must_use]
pub fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 256
        && !name.starts_with(['-', '.'])
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"@._+-".contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_name_gives_the_package_name() {
        assert_eq!(name_of_entry("abseil-cpp-20260817.0-2"), Some("abseil-cpp"));
        assert_eq!(name_of_entry("acl-2.4.0-1"), Some("acl"));
        assert_eq!(name_of_entry("acl-2.4.0"), None);
        assert!(!plain_name("a/b"));
        assert!(!plain_name("-x"));
    }

    #[test]
    fn the_database_names_packages_and_their_home_files() {
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("local");
        let pkg = local.join("foo-1.0-1");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(
            pkg.join("files"),
            "%FILES%\nusr/bin/foo\nhome/me/.config/foo/\nhome/me/.config/foo/rc\n\n%BACKUP%\n",
        )
        .unwrap();
        std::fs::write(local.join("ALPM_DB_VERSION"), "9").unwrap();
        let installed = Installed::load(&local, Path::new("/home/me")).unwrap();
        assert!(installed.has("foo"));
        assert_eq!(installed.names.len(), 1);
        assert!(
            installed
                .owns_within(Path::new("/home/me/.config"))
                .is_some()
        );
        assert!(
            installed
                .owns_within(Path::new("/home/me/.config/foo"))
                .is_some()
        );
        assert!(
            installed
                .owns_within(Path::new("/home/me/.cache"))
                .is_none()
        );
        let empty = dir.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert!(Installed::load(&empty, Path::new("/home/me")).is_err());
    }
}
