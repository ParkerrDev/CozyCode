//! How well a name answers a query. A lower score is a better match.

/// The score of each way to match, best first.
struct Bases {
    exact: u32,
    prefix: u32,
    boundary: u32,
    includes: u32,
    fuzzy: Option<u32>,
    /// What a word can follow inside the value.
    marks: &'static [char],
}

const WORDS: &[char] = &[' ', '-', '_', '/'];
const PARTS: &[char] = &[' ', '-', '_', '/', ':', '.'];
const NAMES: &[char] = &['-', '_', '/'];

const NAME: Bases = Bases {
    exact: 0,
    prefix: 2,
    boundary: 4,
    includes: 6,
    fuzzy: Some(100),
    marks: NAMES,
};
/// The name a skill shows, just after the one it is called by.
const TITLE: Bases = Bases {
    exact: 1,
    prefix: 3,
    boundary: 5,
    includes: 7,
    fuzzy: Some(110),
    marks: WORDS,
};
/// A file's name, where a dot parts words too.
const FILE: Bases = Bases {
    marks: PARTS,
    ..NAME
};
const DETAIL: Bases = Bases {
    exact: 30,
    prefix: 32,
    boundary: 34,
    includes: 36,
    fuzzy: None,
    marks: WORDS,
};
const COMMAND_DETAIL: Bases = Bases {
    exact: 20,
    prefix: 22,
    boundary: 24,
    includes: 26,
    fuzzy: None,
    marks: WORDS,
};
const ORIGIN: Bases = Bases {
    exact: 40,
    prefix: 42,
    boundary: 44,
    includes: 44,
    fuzzy: None,
    marks: WORDS,
};
const FOLDER: Bases = Bases {
    exact: 70,
    prefix: 72,
    boundary: 74,
    includes: 76,
    fuzzy: Some(300),
    marks: PARTS,
};

fn small(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn gap(value: &str, query: &str) -> u32 {
    small(value.len().saturating_sub(query.len())).min(64)
}

/// The query's letters in order, with a cost for every letter between them.
fn scattered(value: &str, query: &str) -> Option<u32> {
    let mut letters = value.char_indices();
    let mut first = None;
    let mut last: Option<usize> = None;
    let mut skipped = 0_usize;
    for wanted in query.chars() {
        let (at, _) = letters.find(|(_, c)| *c == wanted)?;
        if let Some(before) = last {
            skipped = skipped.saturating_add(at.saturating_sub(before));
        }
        first.get_or_insert(at);
        last = Some(at.saturating_add(wanted.len_utf8()));
    }
    // The letters between count three times and once more in the span.
    let start = small(first?).saturating_mul(2);
    Some(
        start
            .saturating_add(small(skipped).saturating_mul(4))
            .saturating_add(gap(value, query)),
    )
}

/// `value` and `query` are already lowercase.
fn score(value: &str, query: &str, bases: &Bases) -> Option<u32> {
    if value.is_empty() || query.is_empty() {
        return None;
    }
    if value == query {
        return Some(bases.exact);
    }
    let gap = gap(value, query);
    if value.starts_with(query) {
        return Some(bases.prefix.saturating_add(gap));
    }
    let mut inside = None;
    for (at, _) in value.match_indices(query).take(64) {
        let cost = small(at).saturating_mul(2).saturating_add(gap);
        let bounded = value
            .get(..at)
            .is_some_and(|before| before.ends_with(bases.marks));
        if bounded {
            return Some(bases.boundary.saturating_add(cost));
        }
        inside.get_or_insert(bases.includes.saturating_add(cost));
    }
    inside.or_else(|| {
        let base = bases.fuzzy?;
        Some(base.saturating_add(scattered(value, query)?))
    })
}

fn best(scores: impl IntoIterator<Item = Option<u32>>) -> Option<u32> {
    scores.into_iter().flatten().min()
}

/// The names of a model: its own, the short one, the maker's, the agent's,
/// the account's, and its slug.
pub type ModelNames = [String; 6];

/// Every word must begin a word of the model's names, so that a loose match
/// never pushes files out of the list.
fn names_all(names: &str, words: &[&str]) -> bool {
    words.iter().all(|word| {
        names.match_indices(word).take(64).any(|(at, _)| {
            let before = names.get(..at).and_then(|head| head.chars().next_back());
            before.is_none_or(|c| !c.is_alphanumeric())
        })
    })
}

/// How well a word answers one name, wherever it stands in it.
fn placed(name: &str, word: &str) -> Option<i64> {
    if name.is_empty() {
        None
    } else if name == word {
        Some(0)
    } else if name.starts_with(word) {
        Some(2)
    } else {
        let mut found = name.match_indices(word).take(64).peekable();
        found.peek()?;
        let bounded = |at: usize| name.get(..at).is_some_and(|before| before.ends_with(WORDS));
        Some(if found.any(|(at, _)| bounded(at)) {
            4
        } else {
            6
        })
    }
}

fn model_score(names: &ModelNames, words: &[&str]) -> Option<i64> {
    let [name, short, maker, agent, account, slug] = names;
    let whole = words.join(" ");
    if [name, short, slug].into_iter().any(|n| *n == whole) {
        return Some(-1000);
    }
    let all = [name, short, maker, agent, account]
        .into_iter()
        .filter(|n| !n.is_empty())
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(" ");
    let fields = [name, short, maker, agent, account, &all, slug];
    let mut score = 0_i64;
    for word in words {
        let best = fields
            .iter()
            .zip((0_i64..).step_by(10))
            .find_map(|(field, slot)| Some(placed(field, word)?.saturating_add(slot)))?;
        score = score.saturating_add(best);
    }
    Some(score)
}

/// The models an `@` word names, best first, by their place in `all`. One
/// letter names none. `:`, `/` and `-` part words, since a word has no space.
#[must_use]
pub fn models(all: &[ModelNames], query: &str) -> Vec<usize> {
    const SHOWN: usize = 8;
    let spaced = query.to_lowercase().replace([':', '/'], " ");
    let bare = spaced.replace('-', " ");
    if bare.chars().filter(|c| !c.is_whitespace()).count() < 2 {
        return Vec::new();
    }
    let all: Vec<ModelNames> = all
        .iter()
        .map(|names| names.each_ref().map(|n| n.trim().to_lowercase()))
        .collect();
    for asked in [&spaced, &bare] {
        let words: Vec<&str> = asked.split_whitespace().collect();
        let mut found: Vec<(i64, usize)> = all
            .iter()
            .enumerate()
            .filter(|(_, names)| names_all(&names.join(" "), &words))
            .filter_map(|(at, names)| Some((model_score(names, &words)?, at)))
            .collect();
        if !found.is_empty() {
            found.sort_unstable();
            found.truncate(SHOWN);
            return found.into_iter().map(|(_, at)| at).collect();
        }
    }
    Vec::new()
}

/// How well a skill answers what follows `$`. Everything answers nothing typed.
#[must_use]
pub fn skill(name: &str, detail: &str, origin: &str, query: &str) -> Option<u32> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Some(0);
    }
    best([
        score(&name.to_lowercase(), &query, &NAME),
        score(&detail.to_lowercase(), &query, &DETAIL),
        score(&origin.to_lowercase(), &query, &ORIGIN),
    ])
}

/// How well the shown name of a skill answers what follows `$`.
#[must_use]
pub fn title(title: &str, query: &str) -> Option<u32> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Some(0);
    }
    score(&title.to_lowercase(), &query, &TITLE)
}

/// How well a command answers what follows `/`.
#[must_use]
pub fn command(name: &str, detail: &str, query: &str) -> Option<u32> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Some(0);
    }
    best([
        score(&name.to_lowercase(), &query, &NAME),
        score(&detail.to_lowercase(), &query, &COMMAND_DETAIL),
    ])
}

/// How well a file or folder answers what follows `@`: by its own name before
/// the folders it stands in.
#[must_use]
pub fn entry(path: &str, query: &str) -> Option<u32> {
    let query = query
        .trim_start_matches("./")
        .trim_start_matches('/')
        .to_lowercase();
    if query.is_empty() {
        // Nothing typed: what stands at the top comes first.
        return Some(small(path.matches('/').count()));
    }
    let path = path.to_lowercase();
    let name = path.rsplit('/').next().unwrap_or(&path);
    best([score(name, &query, &FILE), score(&path, &query, &FOLDER)])
}

/// How well a pull request answers what follows `#`: its number, or every
/// word of the query somewhere in its title or branch.
#[must_use]
pub fn pull(number: u64, title: &str, query: &str) -> Option<u32> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Some(0);
    }
    if query.bytes().all(|b| b.is_ascii_digit()) {
        let wanted = query.trim_start_matches('0');
        let shown = number.to_string();
        return if shown == wanted {
            Some(0)
        } else {
            shown.contains(&query).then_some(1)
        };
    }
    let title = title.to_lowercase();
    query
        .split(['-', '_'])
        .all(|word| title.contains(word))
        .then_some(2)
}
