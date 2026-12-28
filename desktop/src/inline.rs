//! What a prompt will do, shown in its own words before it is sent. A goal,
//! a command of `CozyCode` and the request to organize threads each become a
//! chip with their icon. Words that run an action take its colour, with its
//! icon beside. What a prompt points to is in `chips`.

use crate::{Pane, Studio, controls::Icon, theme::Colors};
use rune::{Color, Mark, MarkRange, PillStyle, Span, TextEdit};
use std::{collections::BTreeMap, ops::Range};

/// Words read in one draft, and chips made from them.
const WORDS: usize = 4096;
const CHIPS: usize = 64;
const ORGANIZE: &str = "$organize-threads";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Organize,
    Command,
    Goal,
}

/// A word that does something.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Token {
    kind: Kind,
    range: Range<usize>,
    /// Something follows it, so it is no longer being typed.
    done: bool,
}

#[derive(Clone, Default, PartialEq, Eq)]
struct Basis {
    text: String,
    chips: usize,
}

#[derive(Default)]
pub struct State {
    basis: BTreeMap<u8, Basis>,
    /// The known word still being typed in a pane.
    open: BTreeMap<u8, Range<usize>>,
}

impl Kind {
    const fn mark(self) -> &'static str {
        match self {
            Self::Organize => "cozycode:organize",
            Self::Command => "cozycode:command",
            Self::Goal => "cozycode:goal",
        }
    }

    fn of(id: &str) -> Option<Self> {
        [Self::Organize, Self::Command, Self::Goal]
            .into_iter()
            .find(|k| k.mark() == id)
    }

    const fn icon(self) -> Icon {
        match self {
            Self::Organize => Icon::Organize,
            Self::Command => Icon::Terminal,
            Self::Goal => Icon::Goal,
        }
    }
}

/// Whether a chip only styles words that are sent as they are.
pub fn styled(id: &str) -> bool {
    Kind::of(id).is_some()
}

/// The colour of words that will do something when they are sent.
pub fn acting(c: Colors) -> Color {
    c.accent.mix(c.text, 0.42)
}

/// Words that act, as an icon and a colour like any other chip.
pub fn chip(id: &str, c: Colors) -> PillStyle {
    let style = PillStyle::new()
        .bg(Color::TRANSPARENT)
        .fg(acting(c))
        .pad_x(0.)
        .margin_x(0.);
    match Kind::of(id) {
        Some(kind) => style.icon(kind.icon().symbol()),
        None => style,
    }
}

fn kind(first: bool, word: &str) -> Option<Kind> {
    match word {
        _ if !first => None,
        ORGANIZE => Some(Kind::Organize),
        omarchycode::goal::COMMAND => Some(Kind::Goal),
        _ => omarchycode::local_prompt(word).then_some(Kind::Command),
    }
}

fn tokens(text: &str) -> Vec<Token> {
    let mut found = Vec::new();
    let mut from = 0_usize;
    let mut first = true;
    for piece in text.split_inclusive(char::is_whitespace).take(WORDS) {
        let start = from;
        from = from.saturating_add(piece.len());
        let word = piece
            .trim_end()
            .trim_end_matches([',', '.', ';', ':', '!', '?', ')']);
        if word.is_empty() {
            first &= piece.trim().is_empty();
            continue;
        }
        if let Some(kind) = kind(first, word) {
            let range = start..start.saturating_add(word.len());
            let done = range.end < text.len();
            found.push(Token { kind, range, done });
        }
        first = false;
        if found.len() >= CHIPS {
            break;
        }
    }
    found
}

/// Puts the chips on a draft without touching its words or other chips.
fn dress(draft: &mut TextEdit, tokens: &[Token]) -> bool {
    let theirs = |m: &MarkRange| m.mark.pill_id().is_some_and(styled);
    let before: Vec<MarkRange> = draft
        .marks()
        .iter()
        .filter(|m| theirs(m))
        .cloned()
        .collect();
    let mut kept: Vec<MarkRange> = draft
        .marks()
        .iter()
        .filter(|m| !theirs(m))
        .cloned()
        .collect();
    let free = |r: &Range<usize>| {
        kept.iter()
            .all(|m| m.mark.pill_id().is_none() || m.end <= r.start || r.end <= m.start)
    };
    let after: Vec<MarkRange> = tokens
        .iter()
        .filter(|t| t.done && free(&t.range))
        .map(|t| MarkRange::new(t.range.clone(), Mark::Pill(t.kind.mark().into())))
        .collect();
    if before == after {
        return false;
    }
    kept.extend(after);
    draft.set_marks(kept);
    true
}

impl Studio {
    /// Styles every open draft whose words, provider or known skills changed.
    pub fn style_drafts(&mut self) -> bool {
        let numbers: Vec<u8> = self.panes().map(|p| p.number).collect();
        let mut changed = false;
        for n in numbers.into_iter().take(16) {
            changed |= self.style_draft(n);
        }
        changed
    }

    fn style_draft(&mut self, n: u8) -> bool {
        let read = self.read_draft(n);
        let Some(pane) = self.pane_mut(n) else {
            return false;
        };
        let count = |draft: &TextEdit| draft.pills().filter(|(_, id)| styled(id)).count();
        let mut basis = Basis {
            text: pane.draft.text.clone(),
            chips: count(&pane.draft),
        };
        let found = tokens(&basis.text);
        let changed = dress(&mut pane.draft, &found);
        basis.chips = count(&pane.draft);
        let open = found.iter().find(|t| !t.done).map(|t| t.range.clone());
        if self.inline.basis.get(&n) == Some(&basis) {
            return read | changed;
        }
        self.inline.open.remove(&n);
        if let Some(open) = open {
            self.inline.open.insert(n, open);
        }
        self.inline.basis.insert(n, basis);
        read | changed
    }

    /// The colours words take before they are sent.
    pub fn draft_spans(&self, pane: &Pane) -> Vec<Span> {
        let c = self.data.colors;
        let text = &pane.draft.text;
        let mut spans = Self::chip_spans(pane);
        if self.shows_action(pane) {
            spans.push(Span::new(0, text.len()).color(acting(c)));
            return spans;
        }
        let open = self
            .inline
            .open
            .get(&pane.number)
            .filter(|r| r.end == text.len() && text.is_char_boundary(r.start))
            .map(|r| Span::new(r.start, r.end).color(acting(c)));
        spans.extend(open);
        spans
    }
}

#[cfg(test)]
mod tests;
