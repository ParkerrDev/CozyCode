//! Chips in a prompt that is being written. A word that names a skill, a
//! model or a file becomes one once it is finished, as in T3 Code.
use super::{Look, look::Place};
use crate::{Action, Pane, Studio};
use omarchycode::{
    DraftFile,
    mentions::{self, Kind, Mention, chip},
};
use rune::{El, Link, Mark, MarkRange, PillStyle, Pixels, Span, TextEdit};
use std::{collections::BTreeMap, ops::Range};

/// Chips one draft can hold.
pub const MOST: usize = 256;

/// What the chips of a draft depend on.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Basis {
    text: String,
    provider: String,
    abilities: u64,
    models: usize,
    files: usize,
    chips: usize,
}

/// The draft as it is sent and saved, with the words that stand for its chips.
pub fn markdown_in(edit: &TextEdit, part: Range<usize>) -> String {
    let text = &edit.text;
    let mut out = String::with_capacity(part.len());
    let mut at = part.start;
    for (range, id) in edit.pills().take(MOST) {
        if range.start < part.start || range.end > part.end {
            continue;
        }
        let (Some(before), Some(label)) = (text.get(at..range.start), text.get(range.clone()))
        else {
            continue;
        };
        let Some(words) = chip::written(id, label) else {
            continue;
        };
        out.push_str(before);
        out.push_str(&words);
        at = range.end;
    }
    out.push_str(text.get(at..part.end).unwrap_or_default());
    out
}

/// What a chip shows of a mention that names itself.
pub fn chip_label(kind: &Kind, name: &str) -> String {
    let label = match kind {
        Kind::Image(_) | Kind::File(_) => chip::shortened(name),
        Kind::Path(path) => mentions::base(path).to_owned(),
        _ => name.to_owned(),
    };
    let flat: String = label
        .chars()
        .take(256)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let flat = flat.trim();
    if flat.is_empty() {
        "Thread".into()
    } else {
        flat.to_owned()
    }
}

/// A saved draft back in the editor. Skills and models follow once the agent
/// said which it has.
pub fn restore(text: &str, workspace: Option<u128>) -> TextEdit {
    let mut plain = String::with_capacity(text.len());
    let mut marks = Vec::new();
    let mut at = 0;
    for found in mentions::find(text, false).into_iter().take(MOST) {
        let fits = match &found.kind {
            Kind::Skill(_) | Kind::Model(..) => false,
            Kind::Thread(link) => Some(link.workspace) == workspace,
            _ => true,
        };
        let Some(before) = text.get(at..found.range.start).filter(|_| fits) else {
            continue;
        };
        plain.push_str(before);
        let start = plain.len();
        plain.push_str(&chip_label(&found.kind, &found.label));
        marks.push(MarkRange {
            start,
            end: plain.len(),
            mark: Mark::Pill(chip::id(&found.kind, &found.label)),
        });
        at = found.range.end;
    }
    plain.push_str(text.get(at..).unwrap_or_default());
    let mut edit = TextEdit::new(plain);
    if !marks.is_empty() {
        edit.set_marks(marks);
    }
    edit
}

/// Where `at` is after `range` got `length` letters instead.
fn moved(at: usize, range: &Range<usize>, length: usize) -> usize {
    if at >= range.end {
        at.saturating_sub(range.len()).saturating_add(length)
    } else if at > range.start {
        range.start.saturating_add(length)
    } else {
        at
    }
}

/// Puts one chip over its words. The caret stays where it was in the text.
fn place(draft: &mut TextEdit, range: Range<usize>, id: String, label: &str) {
    let (anchor, focus) = (draft.anchor, draft.focus);
    draft.replace_with_pill(range.clone(), id, label);
    let made = draft
        .pills()
        .find(|(pill, _)| pill.start == range.start)
        .map_or(label.len(), |(pill, _)| pill.len());
    draft.set_selection(moved(anchor, &range, made), moved(focus, &range, made));
}

/// Puts a chip in the place of `range`, with one space after it.
pub fn put(draft: &mut TextEdit, range: Range<usize>, (kind, name): (&Kind, &str), label: &str) {
    draft.replace_with_pill(range, chip::id(kind, name), &chip_label(kind, label));
    let rest = draft.text.get(draft.focus..);
    if rest.is_some_and(|rest| rest.starts_with(' ')) {
        let after = draft.focus.saturating_add(1);
        draft.set_selection(after, after);
    } else {
        draft.insert(" ");
    }
}

/// Names files in the text, in the place of `range`.
pub fn place_files(draft: &mut TextEdit, range: Range<usize>, files: &[DraftFile]) {
    let mut range = range;
    for file in files.iter().take(MOST) {
        let before = draft.text.get(..range.start).unwrap_or_default();
        if !before.is_empty() && !before.ends_with(char::is_whitespace) {
            draft.set_selection(range.start, range.end);
            draft.insert(" ");
            range = draft.focus..draft.focus;
        }
        let reference = file.reference().to_owned();
        let kind = if file.mime.starts_with("image/") {
            Kind::Image(reference)
        } else {
            Kind::File(reference)
        };
        put(draft, range, (&kind, &file.name), &file.name);
        range = draft.focus..draft.focus;
    }
}

/// Whether a draft says anything besides its chips.
pub fn worded(draft: &TextEdit) -> bool {
    let mut at = 0;
    for (range, _) in draft.pills().take(MOST) {
        let between = draft.text.get(at..range.start).unwrap_or_default();
        if !between.trim().is_empty() {
            return true;
        }
        at = range.end;
    }
    !draft.text.get(at..).unwrap_or_default().trim().is_empty()
}

impl Studio {
    /// Whether this can be a chip here: a word that names nothing stays one.
    pub fn known(&self, kind: &Kind, pane: &Pane) -> bool {
        match kind {
            Kind::Skill(name) => self.pane_skill(pane, name).is_some(),
            Kind::Model(account, model) => self
                .selector
                .available
                .get(account)
                .is_some_and(|all| all.iter().any(|m| m.covers(model))),
            _ => true,
        }
    }

    fn belongs(&self, mention: &Mention, pane: &Pane) -> bool {
        match &mention.kind {
            Kind::Thread(link) => Some(link.workspace) == self.data.workspace,
            Kind::Image(id) | Kind::File(id) => pane.files.iter().any(|f| f.reference() == id),
            kind => self.known(kind, pane),
        }
    }

    /// Turns finished words of a draft into chips.
    pub fn read_draft(&mut self, n: u8) -> bool {
        let Some(pane) = self.pane(n) else {
            return false;
        };
        let now = Basis {
            text: pane.draft.text.clone(),
            provider: pane.provider.clone(),
            abilities: self.abilities.revision,
            models: self.selector.available.len(),
            files: pane.files.len(),
            chips: pane.draft.pills().count(),
        };
        // An undo brings the plain word back, and it stays until more is typed.
        let undone = pane.draft.history_len().1 > 0;
        if undone || pane.draft.is_composing() || self.chips.read.get(&n) == Some(&now) {
            return false;
        }
        let taken: Vec<Range<usize>> = pane.draft.pills().map(|(range, _)| range).collect();
        let free = |r: &Range<usize>| taken.iter().all(|t| t.end <= r.start || r.end <= t.start);
        let found: Vec<(Range<usize>, String, String)> = mentions::find(&now.text, true)
            .into_iter()
            .filter(|m| free(&m.range) && self.belongs(m, pane))
            .take(MOST.saturating_sub(taken.len()))
            .map(|m| {
                let look = self.chip_look(&m.kind, &m.label, pane, Place::Prompt);
                let label = chip_label(&m.kind, &look.label);
                (m.range, chip::id(&m.kind, &m.label), label)
            })
            .collect();
        if now.text.contains('$') {
            self.ask_pane_abilities(n);
        }
        let Some(pane) = self.pane_mut(n) else {
            return false;
        };
        let changed = !found.is_empty();
        // From the end, so what comes first keeps its place.
        for (range, id, label) in found.into_iter().rev() {
            place(&mut pane.draft, range, id, &label);
        }
        let now = Basis {
            text: pane.draft.text.clone(),
            chips: pane.draft.pills().count(),
            ..now
        };
        self.chips.read.insert(n, now);
        changed
    }

    /// Replaces a part of the active draft with a chip and a space after it.
    pub fn put_chip(&mut self, range: Range<usize>, kind: &Kind, name: &str) {
        let look = self.chip_look(kind, name, &self.active, Place::Prompt);
        put(&mut self.active.draft, range, (kind, name), &look.label);
    }

    /// The looks of the chips in a draft, by id.
    fn draft_looks(&self, pane: &Pane) -> BTreeMap<String, (Look, String)> {
        let text = &pane.draft.text;
        pane.draft
            .pills()
            .filter_map(|(range, id)| {
                let (kind, name) = chip::of(id)?;
                let label = text.get(range)?;
                let name = name.as_deref().unwrap_or(label);
                let look = self.chip_look(&kind, name, pane, Place::Prompt);
                Some((id.to_owned(), (look, chip::written(id, label)?)))
            })
            .take(MOST)
            .collect()
    }

    /// Chip names stand out a little from the words around them.
    pub fn chip_spans(pane: &Pane) -> Vec<Span> {
        let pills = pane.draft.pills().take(MOST);
        pills
            .map(|(range, _)| Span::new(range.start, range.end).weight(500.))
            .collect()
    }

    /// The prompt's field with its chips: how they look, what they copy as,
    /// and what a press on one opens.
    pub fn chip_field(&self, field: El, pane: &Pane) -> El {
        let n = pane.number;
        let c = self.data.colors;
        let looks = self.draft_looks(pane);
        let styles: BTreeMap<String, PillStyle> = looks
            .iter()
            .map(|(id, (look, _))| (id.clone(), look.style()))
            .collect();
        let images: BTreeMap<String, Pixels> = looks
            .iter()
            .filter_map(|(id, (look, _))| Some((id.clone(), look.image.clone()?)))
            .collect();
        let hints: Vec<Link> = pane
            .draft
            .pills()
            .take(MOST)
            .filter(|_| !pane.draft.is_composing())
            .filter_map(|(range, id)| {
                let (look, _) = looks.get(id).filter(|(look, _)| !look.help.is_empty())?;
                let hint = Link::new(range, id).role("button");
                Some(hint.help(look.help.as_str()))
            })
            .collect();
        let words: BTreeMap<String, String> = looks
            .into_iter()
            .map(|(id, (_, words))| (id, words))
            .collect();
        let field = field
            .pill_style(move |id| {
                let own = styles.get(id).copied();
                own.unwrap_or_else(|| crate::inline::chip(id, c))
            })
            .pill_image(move |id| images.get(id).cloned())
            .pill_copy_text(move |id| words.get(id).cloned())
            .on_input_paste(move |s: &mut Self, content, tx| {
                s.paste_files(n, content, tx) || s.paste_threads(n, content, tx)
            })
            .on_pill_press(move |s: &mut Self, id, press, tx| {
                let opens = chip::of(id).is_some_and(|(k, _)| !matches!(k, Kind::Machine(_)));
                if opens {
                    let spot = [press.x - 8., press.y - 10., 16., 20.];
                    let input = super::Input::Press(n, None, id.to_owned(), spot);
                    s.act(Action::Chip(input), tx);
                }
                opens
            });
        // Last, because a change to the look of the chips drops them.
        hints.into_iter().fold(field, El::link)
    }
}
