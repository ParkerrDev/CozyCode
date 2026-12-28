//! `usage.games`: games in Steam's libraries that have not been played.
//!
//! Each library in `libraryfolders.vdf` has an `appmanifest_<id>.acf` per
//! game with its name, `SizeOnDisk` and `LastPlayed`. A game not played
//! since the bar (or never since it was installed), and not in front in
//! steward's record either (Steam games show as `steam_app_<id>`), is
//! offered. Uninstalling goes through Steam itself (`steam://uninstall/<id>`),
//! which asks the person. Lutris and Heroic are reported only.

use super::machine::Machine;
use super::{Bar, Times, day_label, human};
use reclaim::{
    Action, Candidate, Confidence, Context, Evidence, Findings, Item, Kind, Risk, Scanner,
};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The scanner's name.
pub const NAME: &str = "usage.games";
/// The most manifests read from one library.
const MAX_MANIFESTS: usize = 4_000;
/// The most libraries read.
const MAX_LIBRARIES: usize = 32;
/// Steam's own tools, which are not games and which games need.
const TOOLS: [&str; 5] = [
    "Proton",
    "Steam Linux Runtime",
    "Steamworks Common",
    "Steamworks Shared",
    "Redistributable",
];

/// The `usage.games` suggester.
#[derive(Debug, Clone)]
pub struct Games {
    pub machine: Arc<Machine>,
    pub bar: Bar,
}

/// The quoted pairs of a Valve key-values file, flattened: the first value
/// of each key wins, and nesting is ignored, which is enough for manifests.
#[must_use]
pub fn pairs(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in text.lines().take(100_000) {
        let parts: Vec<&str> = line.split('"').collect();
        if let (Some(key), Some(value)) = (parts.get(1), parts.get(3)) {
            out.push(((*key).to_owned(), (*value).to_owned()));
        }
    }
    out
}

/// One installed game.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Game {
    pub appid: String,
    pub name: String,
    pub bytes: u64,
    pub last_played: i64,
    pub updated: i64,
    pub manifest: PathBuf,
}

/// The game a manifest describes.
#[must_use]
pub fn parse_manifest(path: &Path, text: &str) -> Option<Game> {
    let fields: BTreeMap<String, String> = pairs(text).into_iter().rev().collect();
    let number = |key: &str| fields.get(key).and_then(|value| value.parse::<i64>().ok());
    let appid = fields.get("appid")?.clone();
    if appid.is_empty() || !appid.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(Game {
        name: fields.get("name").cloned().unwrap_or_else(|| appid.clone()),
        bytes: fields
            .get("SizeOnDisk")
            .and_then(|value| value.parse().ok())
            .unwrap_or(0),
        last_played: number("LastPlayed").unwrap_or(0),
        updated: number("LastUpdated").unwrap_or(0),
        manifest: path.to_path_buf(),
        appid,
    })
}

/// Steam's libraries: the main one, and every `path` its
/// `libraryfolders.vdf` names.
fn libraries(context: &Context) -> Vec<PathBuf> {
    let main = context.data_home.join("Steam");
    let mut found = vec![main.clone()];
    if let Ok(text) = super::read_small(&main.join("steamapps/libraryfolders.vdf"), 1 << 20) {
        for (key, value) in pairs(&text) {
            let path = PathBuf::from(value);
            if key == "path" && path.is_absolute() && !found.contains(&path) {
                found.push(path);
            }
        }
    }
    found.truncate(MAX_LIBRARIES);
    found
}

fn games_in(library: &Path) -> Vec<Game> {
    let Ok(read) = std::fs::read_dir(library.join("steamapps")) else {
        return Vec::new();
    };
    read.flatten()
        .take(MAX_MANIFESTS)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("appmanifest_"))
        })
        .filter_map(|path| {
            let text = super::read_small(&path, 1 << 20).ok()?;
            parse_manifest(&path, &text)
        })
        .filter(|game| !TOOLS.iter().any(|tool| game.name.contains(tool)))
        .collect()
}

impl Games {
    fn evidence(&self, game: &Game, focus: Option<(i64, i64)>, now: i64) -> Vec<Evidence> {
        let mut evidence = Vec::new();
        if game.last_played > 0 {
            evidence.push(Evidence::at(
                format!(
                    "Last played on {} ({} days ago, by Steam)",
                    day_label(game.last_played),
                    Times::days_since(game.last_played, now)
                ),
                game.last_played,
            ));
        } else {
            evidence.push(Evidence::at(
                format!(
                    "Never played since it was installed or last updated ({})",
                    day_label(game.updated)
                ),
                game.updated,
            ));
        }
        let first = self.machine.record().first;
        match (focus, first) {
            (Some((last, millis)), _) => evidence.push(Evidence::at(
                format!(
                    "Last in front on {}, {} minutes in all",
                    day_label(last),
                    millis / 60_000
                ),
                last,
            )),
            (None, Some(first)) => evidence.push(Evidence::at(
                format!("Never in front since {}", day_label(first)),
                first,
            )),
            (None, None) => {}
        }
        evidence.push(Evidence::fact(format!("{} on disk", human(game.bytes))));
        evidence.push(Evidence::fact(
            "Steam does the uninstalling, and asks you itself".to_owned(),
        ));
        evidence.push(self.bar.evidence("games"));
        evidence
    }

    fn candidate(&self, game: &Game, focus: Option<(i64, i64)>, now: i64) -> Candidate {
        let evidence = self.evidence(game, focus, now);
        Candidate {
            id: format!("{NAME}:steam:{}", game.appid),
            source: NAME.to_owned(),
            kind: Kind::Game,
            title: game.name.clone(),
            detail: format!("A Steam game (app {}); Steam uninstalls it", game.appid),
            bytes: game.bytes,
            risk: Risk::Medium,
            confidence: if game.last_played > 0 {
                Confidence::High
            } else {
                Confidence::Medium
            },
            evidence,
            items: vec![Item {
                key: format!("steam:{}", game.appid),
                label: format!("steam steam://uninstall/{}", game.appid),
                bytes: game.bytes,
                modified: None,
                action: Action::Run {
                    argv: vec![
                        "steam".to_owned(),
                        format!("steam://uninstall/{}", game.appid),
                    ],
                },
            }],
        }
    }

    fn focus(&self, appid: &str) -> Option<(i64, i64)> {
        let usage = self
            .machine
            .record()
            .apps
            .get(&format!("steam_app_{appid}"))?;
        let last = crate::time::Calendar::system().start_of(usage.last_day) / 1_000;
        Some((last, usage.millis))
    }
}

/// What other launchers have, said and not offered.
fn other_launchers(context: &Context, findings: &mut Findings) {
    let lutris = context.data_home.join("lutris/pga.db");
    if lutris.is_file() {
        findings.notes.push(format!(
            "Lutris keeps games in {}: they are not offered here, look in Lutris",
            lutris.display()
        ));
    }
    let heroic = context.config_home.join("heroic");
    if heroic.is_dir() {
        findings.notes.push(format!(
            "Heroic keeps games under {}: they are not offered here, look in Heroic",
            heroic.display()
        ));
    }
}

impl Scanner for Games {
    fn name(&self) -> &'static str {
        NAME
    }

    fn scan(&self, context: &Context) -> Findings {
        let mut findings = Findings::default();
        other_launchers(context, &mut findings);
        let cutoff = self.bar.cutoff(context.now);
        let mut seen = std::collections::BTreeSet::new();
        for library in libraries(context) {
            for game in games_in(&library) {
                if !seen.insert(game.appid.clone()) {
                    continue;
                }
                let played = game.last_played.max(if game.last_played == 0 {
                    game.updated
                } else {
                    0
                });
                let focus = self.focus(&game.appid);
                if played >= cutoff || focus.is_some_and(|(last, _)| last >= cutoff) {
                    continue;
                }
                if game.bytes < self.bar.min_bytes {
                    continue;
                }
                findings
                    .candidates
                    .push(self.candidate(&game, focus, context.now));
            }
        }
        findings
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = "\"AppState\"\n{\n\t\"appid\"\t\t\"264710\"\n\t\"name\"\t\t\"Subnautica\"\n\
                            \t\"LastUpdated\"\t\t\"1700000000\"\n\t\"LastPlayed\"\t\t\"1710000000\"\n\
                            \t\"SizeOnDisk\"\t\t\"7038266148\"\n\t\"InstalledDepots\"\n\t{\n\t\t\"264711\"\n\
                            \t\t{\n\t\t\t\"size\"\t\t\"1\"\n\t\t}\n\t}\n}\n";

    #[test]
    fn a_manifest_gives_the_game_and_the_first_value_of_each_key() {
        let game = parse_manifest(Path::new("/l/appmanifest_264710.acf"), MANIFEST).unwrap();
        assert_eq!(game.appid, "264710");
        assert_eq!(game.name, "Subnautica");
        assert_eq!(game.bytes, 7_038_266_148);
        assert_eq!(game.last_played, 1_710_000_000);
        assert!(parse_manifest(Path::new("/x"), "\"appid\" \"../x\"").is_none());
    }

    #[test]
    fn a_library_list_names_every_library_once() {
        let dir = tempfile::tempdir().unwrap();
        let context = Context::under(dir.path(), 0).unwrap();
        let apps = context.data_home.join("Steam/steamapps");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::write(
            apps.join("libraryfolders.vdf"),
            "\"libraryfolders\"\n{\n\"0\"\n{\n\"path\" \"/games/one\"\n}\n\"1\"\n{\n\"path\" \"/games/one\"\n}\n}\n",
        )
        .unwrap();
        std::fs::write(apps.join("appmanifest_264710.acf"), MANIFEST).unwrap();
        let tool = MANIFEST
            .replace("Subnautica", "Proton Experimental")
            .replace("264710", "1");
        std::fs::write(apps.join("appmanifest_1.acf"), tool).unwrap();
        assert_eq!(libraries(&context).len(), 2);
        let games = games_in(&context.data_home.join("Steam"));
        assert_eq!(games.len(), 1, "{games:?}");
    }
}
