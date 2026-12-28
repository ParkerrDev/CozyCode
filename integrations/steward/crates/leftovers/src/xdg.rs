//! The xdg-unused-data database: where hundreds of applications keep their
//! files, by executable.
//!
//! A snapshot is vendored in `data/` (see the crate's README for its source
//! and licence) and built into the program, together with pacrid's own
//! entries in `data/apps`. It is read into an ordinary map the first time it
//! is asked for. Nothing is fetched, at build time or at run time.

use reclaim::Context;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::LazyLock;

/// The upstream snapshot, one entry per application.
const UPSTREAM: &str = include_str!("../data/xdg-unused-data.json");
/// pacrid's own entries, for applications not yet upstream: (id, JSON).
const VENDORED: [(&str, &str); 1] = [("steam", include_str!("../data/apps/steam.json"))];
/// The most entries read from the snapshot.
const MAX_ENTRIES: usize = 10_000;

/// One application's known locations.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Entry {
    /// The file it came from, without `.json`: `0ad`, `steam`.
    #[serde(default)]
    pub id: String,
    /// Its name, for showing.
    pub name: String,
    /// The programs that mean it is still installed.
    pub executables: Vec<String>,
    /// Where it keeps files, with `$HOME` and the `$XDG_*_HOME` variables.
    #[serde(deserialize_with = "locations")]
    pub locations: Vec<String>,
}

/// A location is a string in the snapshot and `{"file": ...}` upstream.
#[derive(Deserialize)]
#[serde(untagged)]
enum Location {
    Plain(String),
    File { file: String },
}

fn locations<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Vec<String>, D::Error> {
    let raw: Vec<Location> = Vec::deserialize(input)?;
    Ok(raw
        .into_iter()
        .map(|location| match location {
            Location::Plain(file) | Location::File { file } => file,
        })
        .collect())
}

/// The database: entries by lowercase key (the file's id, the name and every
/// executable all lead to the entry).
static DATABASE: LazyLock<BTreeMap<String, Entry>> = LazyLock::new(build);

fn build() -> BTreeMap<String, Entry> {
    let mut entries: Vec<Entry> = serde_json::from_str(UPSTREAM).unwrap_or_default();
    entries.truncate(MAX_ENTRIES);
    for (id, json) in VENDORED {
        if let Ok(mut entry) = serde_json::from_str::<Entry>(json) {
            id.clone_into(&mut entry.id);
            entries.push(entry);
        }
    }
    let mut map = BTreeMap::new();
    // Ids first, so an id always wins over another entry's executable.
    for entry in &entries {
        map.insert(entry.id.to_lowercase(), entry.clone());
    }
    for entry in &entries {
        let names = std::iter::once(&entry.name).chain(entry.executables.iter());
        for key in names.take(64) {
            map.entry(key.to_lowercase())
                .or_insert_with(|| entry.clone());
        }
    }
    map
}

/// How many applications the database knows.
#[must_use]
pub fn len() -> usize {
    DATABASE.len()
}

/// The entry for a package, by its name, then its name without an AUR
/// suffix (`-bin`, `-git` and so on).
#[must_use]
pub fn lookup(package: &str) -> Option<&'static Entry> {
    let lower = package.to_lowercase();
    DATABASE
        .get(&lower)
        .or_else(|| DATABASE.get(&crate::names::strip_aur_suffix(&lower)))
}

/// A location with its variables put in from `context`, or `None` when it
/// uses a variable not known here (`$GOPATH`, `$WINEPREFIX`): those are
/// wherever the person set them, which this cannot know.
#[must_use]
pub fn expand(location: &str, context: &Context) -> Option<PathBuf> {
    let (variable, rest) = location.split_once('/').unwrap_or((location, ""));
    let base = match variable {
        "$HOME" => &context.home,
        "$XDG_CONFIG_HOME" => &context.config_home,
        "$XDG_CACHE_HOME" => &context.cache_home,
        "$XDG_DATA_HOME" => &context.data_home,
        "$XDG_STATE_HOME" => &context.state_home,
        _ => return None,
    };
    if rest.is_empty() || rest.contains('$') {
        return None;
    }
    Some(base.join(rest.trim_end_matches('/')))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_snapshot_and_the_vendored_entries_are_built_in() {
        assert!(len() > 300, "{}", len());
        let steam = lookup("steam").unwrap();
        assert_eq!(steam.name, "Steam");
        assert!(steam.locations.contains(&"$HOME/.steam".to_owned()));
        assert_eq!(lookup("0ad-git").unwrap().id, "0ad");
        assert!(lookup("no-such-package-at-all").is_none());
    }

    #[test]
    fn locations_are_expanded_only_from_known_variables() {
        let context = Context::under(std::path::Path::new("/home/me"), 0).unwrap();
        assert_eq!(
            expand("$XDG_CONFIG_HOME/foo/", &context),
            Some(PathBuf::from("/home/me/.config/foo"))
        );
        assert_eq!(
            expand("$HOME/.foorc", &context),
            Some(PathBuf::from("/home/me/.foorc"))
        );
        assert_eq!(expand("$GOPATH/pkg", &context), None);
        assert_eq!(expand("$HOME", &context), None);
    }
}
