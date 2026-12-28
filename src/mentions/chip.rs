//! A mention as a chip in the prompt: one id says what it is, and brings the
//! words back that stand for it in the text.
use super::{Kind, decoded, file_link, image_link, machine_link, model_word, path_link};
use crate::thread_link::ThreadLink;

/// The longest name a chip shows whole, and what stays at its end.
const SHOWN: usize = 36;
const ENDING: usize = 14;

/// A long file name without its middle, so its ending stays in sight.
#[must_use]
pub fn shortened(name: &str) -> String {
    let count = name.chars().count();
    if count <= SHOWN {
        return name.to_owned();
    }
    let opening = SHOWN.saturating_sub(ENDING).saturating_sub(1);
    let mut short: String = name.chars().take(opening).collect();
    short.push('…');
    short.extend(name.chars().skip(count.saturating_sub(ENDING)));
    short
}

/// The id of a chip. Files that go along keep their whole name in it.
#[must_use]
pub fn id(kind: &Kind, name: &str) -> String {
    match kind {
        Kind::Path(path) => format!("file:{path}"),
        Kind::Skill(name) => format!("skill:{name}"),
        Kind::Model(account, model) => model_word(account, model),
        Kind::Thread(link) => link.url(),
        Kind::Pull(url) => url.clone(),
        Kind::Machine(name) => format!("machine:{name}"),
        Kind::Image(reference) => format!("image:{reference}/{name}"),
        Kind::File(reference) => format!("attached:{reference}/{name}"),
    }
}

/// What a chip's id stands for, and the name it keeps.
#[must_use]
pub fn of(id: &str) -> Option<(Kind, Option<String>)> {
    if id.starts_with("https://") {
        return Some((Kind::Pull(id.to_owned()), None));
    }
    if let Some(link) = ThreadLink::parse(id) {
        return Some((Kind::Thread(link), None));
    }
    let (what, rest) = id.split_once(':')?;
    let named = || {
        let (reference, name) = rest.split_once('/')?;
        Some((reference.to_owned(), Some(name.to_owned())))
    };
    Some(match what {
        "file" => (Kind::Path(rest.to_owned()), None),
        "skill" => (Kind::Skill(rest.to_owned()), None),
        "machine" => (Kind::Machine(rest.to_owned()), None),
        "model" => {
            let (account, model) = rest.split_once('/')?;
            (Kind::Model(decoded(account), model.to_owned()), None)
        }
        "image" => named().map(|(id, name)| (Kind::Image(id), name))?,
        "attached" => named().map(|(id, name)| (Kind::File(id), name))?,
        _ => return None,
    })
}

/// The words that stand for a chip in the text, as it is sent and saved.
#[must_use]
pub fn written(id: &str, label: &str) -> Option<String> {
    let (kind, name) = of(id)?;
    let name = name.as_deref().unwrap_or(label);
    Some(match &kind {
        Kind::Path(path) => path_link(path),
        Kind::Skill(name) => format!("${name}"),
        Kind::Model(account, model) => model_word(account, model),
        Kind::Thread(link) => link.markdown(label),
        Kind::Pull(url) => format!("[{label}]({url})"),
        Kind::Machine(name) => machine_link(name),
        Kind::Image(reference) => image_link(name, reference),
        Kind::File(reference) => file_link(name, reference),
    })
}
