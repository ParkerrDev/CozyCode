//! A message that was sent, with the chips it had in the prompt.
use super::{
    Input, Look,
    look::{Place, attached_help},
};
use crate::{Action, Pane, Studio, find::Marks};
use omarchycode::mentions::{self, Kind, chip};
use rune::{El, Link, LinkPaint, Span, col, text};
use std::ops::Range;

struct Chip {
    /// Where it stands in the text as it is shown, and as it was sent.
    shown: Range<usize>,
    sent: Range<usize>,
    id: String,
    look: Look,
}

/// Words as they are shown, and where each part of them came from.
struct Said {
    text: String,
    chips: Vec<Chip>,
}

/// One side of the text and the other, for each chip.
fn across(at: usize, pairs: impl Iterator<Item = (Range<usize>, Range<usize>)>, up: bool) -> usize {
    let (mut from, mut to) = (0_usize, 0_usize);
    for (here, there) in pairs {
        if at <= here.start {
            break;
        }
        if at < here.end {
            return if up { there.end } else { there.start };
        }
        (from, to) = (here.end, there.end);
    }
    to.saturating_add(at.saturating_sub(from))
}

impl Said {
    /// A part of what was sent, in the text as it is shown.
    fn shown(&self, part: &Range<usize>) -> Range<usize> {
        let pairs = || self.chips.iter().map(|c| (c.sent.clone(), c.shown.clone()));
        across(part.start, pairs(), false)..across(part.end, pairs(), true)
    }
}

impl Studio {
    fn said(&self, source: &str, pane: &Pane, message: Option<i64>) -> Said {
        let mut said = Said {
            text: String::with_capacity(source.len()),
            chips: Vec::new(),
        };
        let sent = message.and_then(|id| self.sent_message(pane.number, id));
        let sent = sent.unwrap_or_default();
        let mut at = 0;
        for mention in mentions::find(source, false) {
            let Some(before) = source.get(at..mention.range.start) else {
                continue;
            };
            if !self.known(&mention.kind, pane) {
                continue;
            }
            let mut look = self.chip_look(&mention.kind, &mention.label, pane, Place::Bubble);
            if let Kind::Image(id) | Kind::File(id) = &mention.kind {
                let sent = sent.iter().find(|f| &f.reference == id);
                let bytes = sent.map(|f| f.bytes.unsigned_abs());
                look.help = attached_help(&mention.label, bytes);
            }
            if look.label.is_empty() {
                continue;
            }
            said.text.push_str(before);
            let start = said.text.len();
            said.text.push_str(&look.label);
            at = mention.range.end;
            said.chips.push(Chip {
                shown: start..said.text.len(),
                sent: mention.range,
                id: chip::id(&mention.kind, &mention.label),
                look,
            });
        }
        said.text.push_str(source.get(at..).unwrap_or_default());
        said
    }

    /// The words of a person's message: its chips, what a search marked, and
    /// what copying a part of it brings.
    pub fn said_words(
        &self,
        source: &str,
        marks: Marks<'_>,
        pane: &Pane,
        message: Option<i64>,
    ) -> El {
        let c = self.data.colors;
        let n = pane.number;
        let said = self.said(source, pane, message);
        let spans: Vec<Span> = said
            .chips
            .iter()
            .map(|p| Span::new(p.shown.start, p.shown.end).weight(500.))
            .collect();
        let mut words = text(said.text.clone())
            .font(self.message_style())
            .color(c.text)
            .wrap_anywhere()
            .selectable(true);
        if said.chips.is_empty() {
            return marks.plain(words, c.dark());
        }
        words = words.spans(spans);
        for chip in &said.chips {
            words = match &chip.look.image {
                Some(image) => {
                    words.pill_with_image(chip.shown.clone(), chip.look.style(), image.clone())
                }
                None => words.pill(chip.shown.clone(), chip.look.style()),
            };
            let link = Link::new(chip.shown.clone(), chip.id.clone())
                .role("button")
                .hover(LinkPaint::new().underline(chip.look.ink))
                .help(chip.look.help.clone());
            words = words.link(link);
        }
        words = words.on_link(move |s: &mut Self, id, tx| {
            let spot = tx.link_rect().unwrap_or([0., 0., 1., 1.]);
            let press = Input::Press(n, message, id.to_owned(), spot);
            s.act(Action::Chip(press), tx);
        });
        let words = marks.moved(words, c.dark(), |part| said.shown(part));
        let source = source.to_owned();
        let pairs: Vec<(Range<usize>, Range<usize>)> =
            said.chips.into_iter().map(|p| (p.shown, p.sent)).collect();
        // What is copied reads as it was sent, so it pastes back as chips.
        col()
            .min_w(0.)
            .shrink()
            .child(words)
            .selection_copy(move |picked| {
                let part = picked.texts().iter().find(|t| t.is_selected())?.range();
                let start = across(part.start, pairs.iter().cloned(), false);
                let end = across(part.end, pairs.iter().cloned(), true);
                source.get(start..end).map(str::to_owned)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::across;

    #[test]
    fn a_place_in_the_words_is_found_on_both_sides_of_a_chip() {
        // "a [b](p) c" is shown as "a b c".
        let pair = || std::iter::once((2..8, 2..3));
        assert_eq!(across(1, pair(), false), 1);
        assert_eq!(across(4, pair(), false), 2);
        assert_eq!(across(4, pair(), true), 3);
        assert_eq!(across(8, pair(), true), 3);
        assert_eq!(across(10, pair(), true), 5);
    }
}

#[cfg(test)]
#[test]
fn a_reopened_thread_draws_a_project_skill_without_editing_the_draft() -> anyhow::Result<()> {
    use crate::tests::{live_runtime, pump_until};
    use anyhow::Context;
    use std::{fs, sync::atomic::AtomicBool};

    let dir = tempfile::tempdir()?;
    let root = dir.path().join("project");
    let folder = root.join(".opencode/skills/tidy");
    fs::create_dir_all(&folder)?;
    fs::write(folder.join("SKILL.md"), "---\nname: tidy\n---\nTidy up")?;
    fs::write(
        dir.path().join("providers.json"),
        r#"[{"name":"Echo","command":"cat"}]"#,
    )?;
    let store = omarchycode::Store::at(dir.path())?;
    let project = store.project("Sample", &[root.display().to_string()])?;
    let id = store.thread(project, "Echo", None)?;
    store.run(id, "Please $tidy", &AtomicBool::new(false), |_| {})?;
    store.save_layout(&[id])?;
    let mut rt = live_runtime(&store);
    pump_until(&mut rt, |s| s.data.histories.contains_key(&id))?;
    // Load local files only. The test never starts a provider CLI.
    let profile = rt
        .state
        .data
        .profiles
        .iter_mut()
        .find(|p| p.name == "Echo")
        .context("profile")?;
    profile.command = "opencode".into();
    rt.state.library_ui.interactive = true;
    rt.state.read_message_skills();
    rt.state.library_ui.interactive = false;
    pump_until(&mut rt, |s| s.pane_skill(&s.active, "tidy").is_some())?;
    let shown = rt.state.said("Please $tidy", &rt.state.active, None);
    assert_eq!(shown.text, "Please tidy");
    assert_eq!(shown.chips.len(), 1);
    assert_eq!(rt.state.active.draft.text, "");
    Ok(())
}
