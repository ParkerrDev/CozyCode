//! The freedesktop Trash: moving into it, and putting back out of it.
//!
//! Only the home Trash (`$XDG_DATA_HOME/Trash`) is used, and only by rename,
//! so a path on another filesystem is refused rather than copied. The
//! `.trashinfo` file is created first and exclusively, as the specification
//! asks, so two trashings never claim one name.

use std::fmt::Write as _;
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The most names tried for one item before giving up.
const MAX_NAMES: u32 = 10_000;

/// Where a trashed item went.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Trashed {
    /// Where it was.
    pub original: PathBuf,
    /// Where it is now, under `Trash/files`.
    pub file: PathBuf,
    /// Its `.trashinfo`, under `Trash/info`.
    pub info: PathBuf,
}

/// Why trashing or restoring failed.
#[derive(Debug, thiserror::Error)]
pub enum TrashError {
    #[error("{0} is on another filesystem than the Trash; it would have to be copied")]
    OtherFilesystem(PathBuf),
    #[error("no free name in the Trash for {0}")]
    NoName(PathBuf),
    #[error("{0} is in the way: something is there again")]
    Occupied(PathBuf),
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> TrashError + '_ {
    move |source| TrashError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// The home Trash under this data directory.
#[must_use]
pub fn home_trash(data_home: &Path) -> PathBuf {
    data_home.join("Trash")
}

/// Moves `path` into `trash`. The caller has asked the guard first.
///
/// # Errors
/// When it is on another filesystem, no name is free, or a step fails.
pub fn trash(path: &Path, trash: &Path) -> Result<Trashed, TrashError> {
    let files = trash.join("files");
    let infos = trash.join("info");
    std::fs::create_dir_all(&files).map_err(io(&files))?;
    std::fs::create_dir_all(&infos).map_err(io(&infos))?;
    let item = std::fs::symlink_metadata(path).map_err(io(path))?;
    let home = std::fs::metadata(&files).map_err(io(&files))?;
    if item.dev() != home.dev() {
        return Err(TrashError::OtherFilesystem(path.to_path_buf()));
    }
    let base = path
        .file_name()
        .map_or_else(|| "item".into(), |name| name.to_string_lossy().into_owned());
    let (name, info) = claim_name(&infos, &base, path)?;
    let file = files.join(&name);
    if let Err(source) = std::fs::rename(path, &file) {
        let _removed = std::fs::remove_file(&info);
        return Err(TrashError::Io {
            path: path.to_path_buf(),
            source,
        });
    }
    Ok(Trashed {
        original: path.to_path_buf(),
        file,
        info,
    })
}

/// Creates `info/<name>.trashinfo` exclusively for the first free name.
fn claim_name(infos: &Path, base: &str, original: &Path) -> Result<(String, PathBuf), TrashError> {
    let text = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        encode(original),
        jiff::Zoned::now().strftime("%Y-%m-%dT%H:%M:%S")
    );
    for attempt in 1..=MAX_NAMES {
        let name = if attempt == 1 {
            base.to_owned()
        } else {
            format!("{base}.{attempt}")
        };
        let info = infos.join(format!("{name}.trashinfo"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&info)
        {
            Ok(mut file) => {
                file.write_all(text.as_bytes()).map_err(io(&info))?;
                return Ok((name, info));
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(source) => return Err(TrashError::Io { path: info, source }),
        }
    }
    Err(TrashError::NoName(original.to_path_buf()))
}

/// Puts a trashed item back where it was, if nothing is there now.
///
/// # Errors
/// When something is at the original path, or a step fails.
pub fn restore(trashed: &Trashed) -> Result<(), TrashError> {
    if std::fs::symlink_metadata(&trashed.original).is_ok() {
        return Err(TrashError::Occupied(trashed.original.clone()));
    }
    if let Some(parent) = trashed.original.parent() {
        std::fs::create_dir_all(parent).map_err(io(parent))?;
    }
    std::fs::rename(&trashed.file, &trashed.original).map_err(io(&trashed.file))?;
    let _removed = std::fs::remove_file(&trashed.info);
    Ok(())
}

/// Percent-encodes a path the way `.trashinfo` wants it: everything but
/// unreserved characters and the slash.
fn encode(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut text = String::new();
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte) {
            text.push(char::from(byte));
        } else {
            let _written = write!(text, "%{byte:02X}");
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_goes_to_the_trash_with_its_info_and_comes_back() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("Trash");
        let shot = dir.path().join("my shot.png");
        std::fs::write(&shot, b"png").unwrap();

        let trashed = trash(&shot, &bin).unwrap();
        assert!(!shot.exists());
        assert_eq!(std::fs::read(&trashed.file).unwrap(), b"png");
        let info = std::fs::read_to_string(&trashed.info).unwrap();
        assert!(
            info.contains("Path=") && info.contains("my%20shot.png"),
            "{info}"
        );
        assert!(info.contains("DeletionDate="));

        restore(&trashed).unwrap();
        assert_eq!(std::fs::read(&shot).unwrap(), b"png");
        assert!(!trashed.info.exists());
    }

    #[test]
    fn two_items_of_one_name_get_two_names_and_a_restore_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("Trash");
        let file = dir.path().join("a");
        std::fs::write(&file, b"1").unwrap();
        let first = trash(&file, &bin).unwrap();
        std::fs::write(&file, b"2").unwrap();
        let second = trash(&file, &bin).unwrap();
        assert_ne!(first.file, second.file);

        std::fs::write(&file, b"3").unwrap();
        assert!(matches!(restore(&first), Err(TrashError::Occupied(_))));
        assert_eq!(std::fs::read(&first.file).unwrap(), b"1");
    }
}
