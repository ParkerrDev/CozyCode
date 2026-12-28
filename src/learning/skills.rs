//! Use ActionShell's skill checks and undo ledger. Only revise skills we own.
use super::{Result, check, invalid};
use actionshellengine::{craft, guard};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
};

const LIMIT: usize = 2400;
const MARK: &str = "origin: cozycode-review";
const PREFIX: &str = "cozy-";
pub(super) type Library = BTreeMap<String, String>;

pub(super) fn names() -> Vec<String> {
    craft::names(&craft::own_dir())
        .into_iter()
        .filter(|n| craft::valid_name(n))
        .take(48)
        .collect()
}

fn now() -> u64 {
    u64::try_from(crate::mcp::now()).unwrap_or_default()
}

fn checked(name: &str) -> Result<String> {
    check(craft::valid_name(name), "Invalid skill name")?;
    let dir = craft::own_dir().join(name);
    let file = dir.join("SKILL.md");
    check(
        !dir.is_symlink()
            && !file.is_symlink()
            && file.is_file()
            && file.metadata()?.len() <= 24_000,
        "Missing or oversized skill",
    )?;
    let text = fs::read_to_string(file)?;
    check(
        guard::blocked(&text, guard::Scope::Context).is_empty(),
        "Check the skill before use",
    )?;
    Ok(text)
}

pub(super) fn read(name: &str) -> Result<String> {
    let text = checked(name)?;
    craft::opened(&craft::own_dir().join(name), now());
    Ok(text)
}

fn relevance(name: &str, query: &str) -> Option<usize> {
    let stem = name.strip_prefix(PREFIX).unwrap_or(name);
    let words: Vec<_> = stem
        .split(['-', '_'])
        .filter(|part| part.len() >= 3)
        .collect();
    let hits = words
        .iter()
        .filter(|part| {
            query
                .split(|c: char| !c.is_alphanumeric())
                .any(|word| word == **part)
        })
        .count();
    (stem.len() >= 5
        && hits > 0
        && (hits == words.len() || hits >= 2 && hits.saturating_add(1) == words.len()))
    .then_some(hits)
}

pub(super) fn matching(asked: &str) -> String {
    let query = asked.to_lowercase();
    names()
        .into_iter()
        .filter_map(|name| Some((relevance(&name, &query)?, name)))
        .max_by_key(|(score, _)| *score)
        .and_then(|(_, name)| {
            let text = read(&name).ok()?;
            (text.len() <= LIMIT).then(|| format!("\nRelevant procedure\n{text}"))
        })
        .unwrap_or_default()
}

pub(super) fn library() -> Library {
    names()
        .into_iter()
        .filter(|n| n.starts_with(PREFIX))
        .filter_map(|name| {
            let text = checked(&name).ok()?;
            (text.len() <= LIMIT).then_some((name, text))
        })
        .take(8)
        .collect()
}

pub(super) fn save(
    name: &str,
    description: &str,
    body: &str,
    seen: &Library,
) -> Result<Option<String>> {
    let owned = format!("{PREFIX}{}", name.strip_prefix(PREFIX).unwrap_or(name));
    let name = owned.as_str();
    check(
        name.len() > PREFIX.len() && craft::valid_name(name) && name.len() <= 54,
        "Use a short cozy- skill name",
    )?;
    check(
        !description.contains(['\n', '\r']) && !body.contains("---") && body.len() >= 30,
        "Invalid procedure",
    )?;
    let text = format!("---\nname: {name}\ndescription: {description}\n{MARK}\n---\n{body}\n");
    check(text.len() <= LIMIT, "Consolidate the procedure first")?;
    let dir = craft::own_dir();
    fs::create_dir_all(&dir)?;
    let lock = fs::File::create(dir.join(".cozy.lock"))?;
    lock.lock()?;
    let mut viewed = HashSet::new();
    let verb = if dir.join(name).try_exists()? {
        let current = checked(name)?;
        check(
            seen.get(name) == Some(&current) && current.lines().take(4).any(|s| s == MARK),
            "Read the current procedure first",
        )?;
        if current.trim() == text.trim() {
            return Ok(None);
        }
        viewed.insert(name.to_owned());
        "Updated"
    } else {
        check(
            !seen.contains_key(name)
                && !dir.join(name).is_symlink()
                && craft::names(&dir)
                    .iter()
                    .filter(|name| name.starts_with(PREFIX))
                    .count()
                    < 8,
            "Review existing skills first",
        )?;
        "Created"
    };
    let by = craft::By {
        review: true,
        viewed: &viewed,
        now: now(),
    };
    let outcome = craft::manage(&dir, &format!("write {name}\n{text}"), &[], &by)
        .ok_or_else(|| invalid("Invalid skill"))?;
    check(outcome.starts_with("skill "), &outcome)?;
    Ok(Some(format!("{verb} skill {name}")))
}

#[cfg(test)]
mod tests {
    #[test]
    fn short_matches_still_require_specific_words() {
        assert_eq!(
            super::relevance("cozy-invoice-export-batch", "prepare the invoice export"),
            Some(2)
        );
        assert_eq!(
            super::relevance("cozy-invoice-export-batch", "export a meeting"),
            None
        );
        assert_eq!(super::relevance("cozy-invoice", "invoices"), None);
    }
}
