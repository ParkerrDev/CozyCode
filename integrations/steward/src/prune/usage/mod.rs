//! The usage-evidence suggesters: apps, games, packages, screenshots,
//! downloads and large files that the person has not touched.
//!
//! Every claim carries a number and a date. Times come from three places:
//! steward's own record of which app was in front (which starts on the
//! first day it recorded, so "never" is always "never since that day"), the
//! access times of files (`/` and `/home` are mounted `relatime`, so an
//! access time is at most a day behind), and what the tools themselves keep
//! (Steam's `LastPlayed`, pacman's install date). Where the evidence is too
//! thin to offer anything, a note says so instead.

pub mod apps;
pub mod downloads;
pub mod files;
pub mod games;
pub mod machine;
pub mod packages;
pub mod pacman;
pub mod screenshots;

pub use machine::{Machine, Sources};

use reclaim::{Action, Evidence, Item};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

/// Seconds in a day.
pub const DAY: i64 = 86_400;
/// An access this close to the last write is the write itself, not a read.
pub const SAME_MOMENT: i64 = 60;
/// The most entries one walk visits.
pub const MAX_WALK: usize = 200_000;
/// The deepest one walk goes.
pub const MAX_WALK_DEPTH: usize = 12;

/// The bar a suggester holds candidates to: how many days unused, how big,
/// and, when the person's decisions moved it, a sentence saying so.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bar {
    /// Days without use before anything is offered.
    pub days: u64,
    /// The smallest size offered, in bytes.
    pub min_bytes: u64,
    /// Why the bar is where it is, when it was learned.
    pub learned: Option<String>,
}

impl Bar {
    /// A bar of `days` and `min_bytes`, not learned.
    #[must_use]
    pub fn new(days: u64, min_bytes: u64) -> Self {
        Self {
            days,
            min_bytes,
            learned: None,
        }
    }

    /// The moment before which a thing counts as unused.
    #[must_use]
    pub fn cutoff(&self, now: i64) -> i64 {
        let days = i64::try_from(self.days).unwrap_or(i64::MAX);
        now.saturating_sub(days.saturating_mul(DAY))
    }

    /// The evidence that says which threshold applied, and why.
    #[must_use]
    pub fn evidence(&self, what: &str) -> Evidence {
        match &self.learned {
            Some(learned) => Evidence::fact(learned.clone()),
            None => Evidence::fact(format!(
                "Threshold: {what} unused for {} days or more",
                self.days
            )),
        }
    }
}

/// The times of one file that the evidence is made of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Times {
    /// Last read, by the access time.
    pub accessed: i64,
    /// Last written.
    pub modified: i64,
    /// When it arrived here: the later of its write and its inode change, so
    /// a download whose server time was kept still counts from its download.
    pub arrived: i64,
    /// Its size in bytes.
    pub bytes: u64,
}

impl Times {
    /// The times of `meta`.
    #[must_use]
    pub fn of(meta: &std::fs::Metadata) -> Self {
        let modified = meta.mtime();
        Self {
            accessed: meta.atime(),
            modified,
            arrived: modified.max(meta.ctime()),
            bytes: meta.len(),
        }
    }

    /// Whether it has not been read since it arrived.
    #[must_use]
    pub fn never_opened(&self) -> bool {
        self.accessed <= self.arrived.saturating_add(SAME_MOMENT)
    }

    /// Whole days from `at` to `now`, never below zero.
    #[must_use]
    pub fn days_since(at: i64, now: i64) -> i64 {
        now.saturating_sub(at).max(0) / DAY
    }
}

/// A day as people write it, `2026-10-11`, in the machine's time zone.
#[must_use]
pub fn day_label(seconds: i64) -> String {
    jiff::Timestamp::from_second(seconds).map_or_else(
        |_| seconds.to_string(),
        |at| {
            at.to_zoned(jiff::tz::TimeZone::system())
                .strftime("%Y-%m-%d")
                .to_string()
        },
    )
}

/// The month an instant falls in, `2026-10`.
#[must_use]
pub fn month_label(seconds: i64) -> String {
    let day = day_label(seconds);
    day.get(..7).unwrap_or(&day).to_owned()
}

/// A size as people say it: `1.4 GiB`.
#[must_use]
pub fn human(bytes: u64) -> String {
    sweep::human(bytes)
}

/// Whether access times are kept on the filesystem holding `path`: not when
/// it is mounted `noatime`. Read from `mountinfo`, the longest mount point
/// that holds `path` deciding.
#[must_use]
pub fn atime_kept(path: &Path, mountinfo: &str) -> bool {
    let mut best: Option<(usize, bool)> = None;
    for line in mountinfo.lines().take(10_000) {
        let mut fields = line.split(' ');
        let (Some(point), Some(options)) = (fields.nth(4), fields.next()) else {
            continue;
        };
        let point = point.replace("\\040", " ");
        if !path.starts_with(&point) {
            continue;
        }
        let kept = !options.split(',').any(|option| option == "noatime");
        if best.is_none_or(|(length, _)| point.len() >= length) {
            best = Some((point.len(), kept));
        }
    }
    best.is_none_or(|(_, kept)| kept)
}

/// One file a walk found.
#[derive(Clone, Debug)]
pub struct Found {
    pub path: PathBuf,
    pub times: Times,
}

/// The plain files under `root`, at most `depth` folders down and
/// [`MAX_WALK`] entries in all, never following a link or leaving the
/// filesystem `root` is on. Hidden entries are passed over.
#[must_use]
pub fn walk_files(root: &Path, depth: usize) -> Vec<Found> {
    let Ok(top) = std::fs::symlink_metadata(root) else {
        return Vec::new();
    };
    let device = top.dev();
    let mut found = Vec::new();
    let mut pending = vec![(root.to_path_buf(), 0_usize)];
    let mut visited = 0_usize;
    for _ in 0..MAX_WALK {
        let Some((folder, level)) = pending.pop() else {
            break;
        };
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            visited = visited.saturating_add(1);
            if visited > MAX_WALK {
                return found;
            }
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if meta.dev() != device {
                continue;
            }
            if meta.is_dir() && level < depth {
                pending.push((entry.path(), level.saturating_add(1)));
            } else if meta.is_file() {
                found.push(Found {
                    path: entry.path(),
                    times: Times::of(&meta),
                });
            }
        }
    }
    found
}

/// An item that moves one file to the Trash.
#[must_use]
pub fn trash_item(found: &Found) -> Item {
    Item {
        key: found.path.to_string_lossy().into_owned(),
        label: found
            .path
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
        bytes: found.times.bytes,
        modified: Some(found.times.modified),
        action: Action::Trash {
            path: found.path.clone(),
        },
    }
}

/// The sum of the items' bytes.
#[must_use]
pub fn total(items: &[Item]) -> u64 {
    items
        .iter()
        .fold(0_u64, |sum, item| sum.saturating_add(item.bytes))
}

/// A small text file, at most `limit` bytes of it.
///
/// # Errors
///
/// When it cannot be opened or read.
pub fn read_small(path: &Path, limit: u64) -> std::io::Result<String> {
    use std::io::Read as _;
    let mut text = String::new();
    std::fs::File::open(path)?
        .take(limit)
        .read_to_string(&mut text)?;
    Ok(text)
}

/// A folder from `user-dirs.dirs` (`XDG_PICTURES_DIR="$HOME/Pictures"`),
/// read from `config_home`, or `fallback` under the home when it is not
/// named there. A folder that is the home itself is no folder of its own,
/// and is `None`.
#[must_use]
pub fn user_dir(home: &Path, config_home: &Path, name: &str, fallback: &str) -> Option<PathBuf> {
    let key = format!("XDG_{name}_DIR=");
    let text = read_small(&config_home.join("user-dirs.dirs"), 64 * 1024).unwrap_or_default();
    let named = text
        .lines()
        .take(200)
        .map(str::trim)
        .find_map(|line| line.strip_prefix(&key))
        .map(|value| {
            let value = value.trim_matches('"');
            let home_text = home.to_string_lossy();
            PathBuf::from(value.replacen("$HOME", &home_text, 1))
        })
        .filter(|path| path.is_absolute());
    let dir = named.unwrap_or_else(|| home.join(fallback));
    let plain = dir.components().collect::<PathBuf>();
    (plain != home && plain.starts_with(home)).then_some(plain)
}

/// What a file is, by its extension, for grouping: `images`, `videos` and
/// the rest, or `other`.
#[must_use]
pub fn file_type(path: &Path) -> &'static str {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let ends = |endings: &[&str]| endings.iter().any(|ending| name.ends_with(ending));
    if ends(&[
        ".appimage",
        ".deb",
        ".rpm",
        ".exe",
        ".msi",
        ".dmg",
        ".pkg.tar.zst",
        ".flatpak",
        ".run",
        ".iso",
        ".img",
    ]) {
        "installers"
    } else if ends(&[
        ".zip", ".tar", ".tgz", ".gz", ".xz", ".zst", ".bz2", ".7z", ".rar",
    ]) {
        "archives"
    } else if ends(&[
        ".png", ".jpg", ".jpeg", ".gif", ".webp", ".heic", ".svg", ".bmp", ".avif", ".tiff",
    ]) {
        "images"
    } else if ends(&[
        ".pdf", ".doc", ".docx", ".odt", ".txt", ".md", ".rtf", ".xls", ".xlsx", ".ods", ".csv",
        ".ppt", ".pptx", ".odp", ".epub", ".json", ".html",
    ]) {
        "documents"
    } else if ends(&[
        ".mp4", ".mkv", ".webm", ".mov", ".avi", ".m4v", ".mp3", ".flac", ".wav", ".ogg", ".m4a",
        ".opus",
    ]) {
        "videos"
    } else {
        "other"
    }
}

/// The note to give when access times are not kept where `dir` is.
#[must_use]
pub fn atime_note(machine: &Machine, dir: &Path) -> Option<String> {
    (!atime_kept(dir, machine.mountinfo())).then(|| {
        format!(
            "{} is on a filesystem mounted noatime: whether a file was opened cannot be told, so nothing there is offered",
            dir.display()
        )
    })
}

#[cfg(test)]
pub(crate) mod tests {
    #![expect(
        clippy::arithmetic_side_effects,
        reason = "tests add small known numbers"
    )]
    use super::*;

    /// `ahead` seconds after the real now.
    pub(crate) fn future(ahead: i64) -> i64 {
        crate::prune::places::now() + ahead
    }

    /// Sets a file's access and write times. The change time stays the real
    /// now, so tests set times after it for the write to be the arrival.
    pub(crate) fn set_times(path: &Path, accessed: i64, modified: i64) {
        let file = std::fs::File::options().write(true).open(path).unwrap();
        let at = |seconds: i64| {
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds.try_into().unwrap())
        };
        file.set_times(
            std::fs::FileTimes::new()
                .set_accessed(at(accessed))
                .set_modified(at(modified)),
        )
        .unwrap();
    }

    #[test]
    fn a_read_after_arriving_counts_and_the_write_itself_does_not() {
        let mut times = Times {
            accessed: 1_000,
            modified: 1_000,
            arrived: 1_000,
            bytes: 1,
        };
        assert!(times.never_opened());
        times.accessed = 1_030;
        assert!(times.never_opened());
        times.accessed = 5_000;
        assert!(!times.never_opened());
        assert_eq!(Times::days_since(0, 3 * DAY + 5), 3);
        assert_eq!(Times::days_since(10, 0), 0);
    }

    #[test]
    fn noatime_is_read_from_the_mount_that_holds_the_path() {
        let info = "22 1 0:21 / / rw,relatime shared:1 - btrfs /dev/x rw\n\
                    23 22 0:22 / /home rw,noatime shared:2 - btrfs /dev/x rw\n\
                    24 23 0:23 / /home/me/fast rw,relatime shared:3 - ext4 /dev/y rw\n";
        assert!(atime_kept(Path::new("/usr/bin/ls"), info));
        assert!(!atime_kept(Path::new("/home/me/Pictures"), info));
        assert!(atime_kept(Path::new("/home/me/fast/x"), info));
        assert!(atime_kept(Path::new("/anything"), ""));
    }

    #[test]
    fn user_dirs_are_read_and_the_home_itself_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let config = home.join(".config");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(
            config.join("user-dirs.dirs"),
            "XDG_DESKTOP_DIR=\"$HOME/\"\nXDG_PICTURES_DIR=\"$HOME/Pics\"\n",
        )
        .unwrap();
        assert_eq!(
            user_dir(home, &config, "PICTURES", "Pictures"),
            Some(home.join("Pics"))
        );
        assert_eq!(user_dir(home, &config, "DESKTOP", "Desktop"), None);
        assert_eq!(
            user_dir(home, &config, "MUSIC", "Music"),
            Some(home.join("Music"))
        );
        assert_eq!(file_type(Path::new("/a/b.tar.gz")), "archives");
        assert_eq!(file_type(Path::new("/a/b.AppImage")), "installers");
        assert_eq!(file_type(Path::new("/a/b")), "other");
    }

    #[test]
    fn a_walk_finds_plain_files_and_passes_over_hidden_ones() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("a/b")).unwrap();
        std::fs::write(dir.path().join("a/b/deep.txt"), "x").unwrap();
        std::fs::write(dir.path().join("top.txt"), "xy").unwrap();
        std::fs::write(dir.path().join(".hidden"), "x").unwrap();
        let mut names: Vec<String> = walk_files(dir.path(), 4)
            .iter()
            .map(|found| {
                found
                    .path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        assert_eq!(names, ["deep.txt", "top.txt"]);
        assert_eq!(walk_files(dir.path(), 0).len(), 1);
        assert_eq!(month_label(0).len(), 7);
    }
}
