//! What a press on a chip opens: a card about a skill or a model, a page that
//! shows a file, an enlarged image, a thread or a pull request.
use super::{look::Place, whole};
use crate::{
    Action, Studio,
    controls::{CAPTION, CODE, Icon, LABEL, TITLE, scroll, small},
    find::Marks,
    pictures,
    settings::rows::outline,
};
use omarchycode::{
    Attachment, DraftFile, Store,
    mentions::{Kind, base, chip},
};
use rune::{Align, El, ScrollSpec, Side, Tx, col, el, row, text};
use std::{io::Read, path::PathBuf};

/// The most of a file that is shown.
const SHOWN: u64 = 192 * 1024;
const POINT: &str = "chip-point";
const CARD: f32 = 320.;

/// Where a chip was pressed, in points of the window.
pub type Spot = [f32; 4];

#[derive(Clone)]
pub enum Input {
    /// A chip in the prompt or in a message, by pane, message, id and place.
    Press(u8, Option<i64>, String, Spot),
    CloseCard,
    /// The instructions of a skill, or any other file.
    Read(PathBuf),
    ClosePage,
    /// A file that goes along with a message.
    Preview(Source),
    /// Open what the page shows in its own program.
    Outside(PathBuf),
}

/// Where the words of a page come from.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Disk(PathBuf),
    Draft(DraftFile),
    Sent(i64, String),
}

impl Source {
    fn name(&self) -> &str {
        match self {
            Self::Disk(path) => path.file_name().and_then(|n| n.to_str()).unwrap_or("File"),
            Self::Draft(file) => &file.name,
            Self::Sent(_, name) => name,
        }
    }

    fn read(&self, store: &Store) -> omarchycode::Result<Words> {
        let (mut data, whole) = match self {
            Self::Disk(path) => {
                let mut data = Vec::new();
                let file = std::fs::File::open(path)?;
                let size = file.metadata()?.len();
                file.take(SHOWN).read_to_end(&mut data)?;
                (data, size <= SHOWN)
            }
            Self::Draft(file) => (file.content(store)?, true),
            Self::Sent(id, _) => (store.attachment_content(*id)?, true),
        };
        let most = usize::try_from(SHOWN).unwrap_or(usize::MAX);
        let whole = whole && data.len() <= most;
        data.truncate(most);
        Ok(words(&data, whole))
    }
}

/// What a file holds, as far as a person can read it here.
pub enum Words {
    Text(String, bool),
    /// Not text.
    Other,
}

fn words(data: &[u8], whole: bool) -> Words {
    let readable = match std::str::from_utf8(data) {
        Ok(text) => Some(text),
        // Only the last letter was cut.
        Err(error) if !whole && data.len().saturating_sub(error.valid_up_to()) < 4 => data
            .get(..error.valid_up_to())
            .and_then(|part| std::str::from_utf8(part).ok()),
        Err(_) => None,
    };
    match readable.filter(|text| !text.contains('\0')) {
        Some(text) => Words::Text(text.to_owned(), whole),
        None => Words::Other,
    }
}

/// Something without a look where a chip was pressed, for its card to follow.
fn at_spot([x, y, w, h]: Spot) -> El {
    let point = el().key(POINT).w(w.max(1.)).h(h.max(1.));
    point.pin(Some(x), Some(y), None, None)
}

/// A chip whose card is open.
pub struct Card {
    kind: Kind,
    pane: u8,
    spot: Spot,
}

/// A file that is shown.
pub struct Page {
    source: Source,
    words: Option<Words>,
}

/// Markdown whose header, as skills have one, is a block of its own.
fn headed(words: &str) -> String {
    let rest = words.strip_prefix("---\n");
    match rest.and_then(|rest| rest.split_once("\n---\n")) {
        Some((head, body)) if !head.contains("```") => format!("```yaml\n{head}\n```\n{body}"),
        _ => words.to_owned(),
    }
}

/// The file as Markdown: as it is, or as one block of code.
fn document(name: &str, words: &str) -> String {
    let ending = name.rsplit_once('.').map_or("", |(_, end)| end);
    if ["md", "markdown", "mdx"].contains(&ending.to_ascii_lowercase().as_str()) {
        return headed(words);
    }
    let mut longest = 0_usize;
    let mut run = 0_usize;
    for c in words.chars() {
        run = if c == '`' { run.saturating_add(1) } else { 0 };
        longest = longest.max(run);
    }
    let fence = "`".repeat(longest.saturating_add(1).max(3));
    format!("{fence}{ending}\n{}\n{fence}", words.trim_end())
}

impl Studio {
    pub fn chip_input(&mut self, input: Input, tx: &mut Tx) {
        match input {
            Input::Press(n, message, id, spot) => self.press_chip((n, message), &id, spot, tx),
            Input::CloseCard => self.chips.card = None,
            Input::Read(path) => {
                self.chips.card = None;
                self.show_page(Source::Disk(path));
            }
            Input::Preview(source) => self.show_page(source),
            Input::ClosePage => {
                let page = self.chips.page.take();
                let editing = matches!(page.map(|p| p.source), Some(Source::Draft(f))
                    if self.inplace.as_ref().is_some_and(|e| e.files.selected.contains(&f)));
                if editing {
                    tx.focus(crate::inplace::FIELD, false);
                } else {
                    self.focus_editor(tx);
                }
            }
            Input::Outside(path) => {
                if let Err(error) = tx.open_path(&path) {
                    self.note = Some(error.to_string());
                }
            }
        }
    }

    fn press_chip(&mut self, (n, message): (u8, Option<i64>), id: &str, spot: Spot, tx: &mut Tx) {
        let Some((kind, _)) = chip::of(id) else {
            return;
        };
        match kind {
            Kind::Thread(_) => self.open_link(id, tx),
            Kind::Pull(url) => self.browse_to(&url, tx),
            Kind::Path(path) => self.open_mentioned(n, &path, tx),
            Kind::Skill(_) | Kind::Model(..) => {
                self.chips.card = Some(Card {
                    kind,
                    pane: n,
                    spot,
                });
            }
            Kind::Image(reference) | Kind::File(reference) => {
                self.open_attached(n, message, &reference, tx);
            }
            Kind::Machine(_) => (),
        }
    }

    fn open_mentioned(&mut self, n: u8, path: &str, tx: &mut Tx) {
        let Some(pane) = self.pane(n) else { return };
        if self.is_away(pane) {
            self.note = Some("This file is on the computer the thread runs on.".into());
            return;
        }
        let folder = self.chip_folder(pane);
        let Some(whole) = whole(path, folder.as_deref()) else {
            return;
        };
        if self.seen(path, folder.as_deref()).folder {
            self.chip_input(Input::Outside(whole.into()), tx);
        } else {
            self.show_page(Source::Disk(whole.into()));
        }
    }

    /// Enlarges an image or shows a file that goes along with a message.
    fn open_attached(&mut self, n: u8, message: Option<i64>, reference: &str, tx: &mut Tx) {
        let found = match message {
            None => self.pane(n).and_then(|pane| {
                let file = pane.files.iter().find(|f| f.reference() == reference)?;
                Some((
                    pictures::draft_group(&pane.files, file),
                    Source::Draft(file.clone()),
                ))
            }),
            Some(id) => self.sent_message(n, id).and_then(|files| {
                let named = |f: &&Attachment| f.reference == reference;
                let file = files.iter().find(named)?;
                Some((
                    pictures::sent_group(files, file),
                    Source::Sent(file.id, file.name.clone()),
                ))
            }),
        };
        match found {
            Some((Some((group, at)), _)) => {
                self.act(Action::Picture(pictures::Input::Open(group, at)), tx);
            }
            Some((None, source)) => self.show_page(source),
            None => self.note = Some("This file is no longer here.".into()),
        }
    }

    pub(super) fn sent_message(&self, n: u8, id: i64) -> Option<&[Attachment]> {
        let thread = self.pane(n)?.target.thread?;
        let history = self.data.histories.get(&thread)?;
        let message = history.messages.iter().find(|m| m.id == id)?;
        Some(&message.attachments)
    }

    fn show_page(&mut self, source: Source) {
        self.chips.page = Some(Page {
            source: source.clone(),
            words: None,
        });
        self.ask_still(
            {
                let source = source.clone();
                move |store| source.read(store)
            },
            move |s, answer, _| {
                let Some(page) = s.chips.page.as_mut().filter(|p| p.source == source) else {
                    return;
                };
                match answer {
                    Ok(words) => page.words = Some(words),
                    Err(error) => {
                        s.chips.page = None;
                        s.note = Some(format!("Could not open {}. {error}", source.name()));
                    }
                }
            },
        );
    }

    /// The card and the page, over everything else.
    pub fn with_chips(&self, root: El, width: f32, height: f32) -> El {
        let root = root
            .children(self.chip_card())
            .children(self.chip_page(width, height));
        self.with_file_question(root, width, height)
    }

    fn chip_card(&self) -> Vec<El> {
        let opened = self.chips.card.as_ref();
        let Some((card, pane)) = opened.and_then(|c| Some((c, self.pane(c.pane)?))) else {
            return Vec::new();
        };
        let c = self.data.colors;
        let point = at_spot(card.spot);
        let look = self.chip_look(&card.kind, "", pane, Place::Prompt);
        let line = |words: String| text(words).font(LABEL).color(c.text).wrap();
        let body = match &card.kind {
            Kind::Skill(name) => {
                let skill = self.pane_skill(pane, name);
                let about = skill.map_or_default(|s| s.detail.trim().to_owned());
                let about = if about.is_empty() {
                    "No description is available for this skill.".into()
                } else {
                    about
                };
                col()
                    .gap(12.)
                    .child(text(look.label).font(TITLE).color(c.text))
                    .child(
                        col()
                            .key("chip-about")
                            .w_full()
                            .max_h(240.)
                            .scroll(ScrollSpec::default())
                            .child(line(about)),
                    )
                    .children(skill.and_then(|s| s.path.clone()).map(|path| {
                        row().child(outline(
                            "chip-instructions".to_owned(),
                            "View instructions",
                            c,
                            Action::Chip(Input::Read(path)),
                        ))
                    }))
            }
            Kind::Model(account, model) => col()
                .gap(4.)
                .child(text(look.label).font(TITLE).color(c.text))
                .child(text(account.clone()).font(LABEL).color(c.muted))
                .child(
                    text(omarchycode::mentions::model_word(account, model))
                        .font(CODE)
                        .color(c.muted)
                        .wrap_anywhere(),
                ),
            _ => return vec![point],
        };
        let surface = c
            .popover(col().key("chip-card").role("dialog").w(CARD).padding(12.))
            .modal_tx(true, |s: &mut Self, tx| s.chip_input(Input::CloseCard, tx))
            .child(body);
        vec![
            point,
            self.follow_anchor(surface, POINT, (Side::Top, Align::Start, 6.)),
        ]
    }

    fn chip_page(&self, width: f32, height: f32) -> Option<El> {
        let c = self.data.colors;
        let page = self.chips.page.as_ref()?;
        let (w, h) = ((width - 48.).min(820.), (height - 80.).min(760.));
        let body = match &page.words {
            None => text("Reading…").font(LABEL).color(c.muted),
            Some(Words::Other) => text("This file has no preview.").font(LABEL).color(c.muted),
            Some(Words::Text(words, whole)) => col()
                .w_full()
                .gap(8.)
                .child(self.prose(
                    None,
                    &document(page.source.name(), words),
                    false,
                    Marks::default(),
                ))
                .children((!whole).then(|| {
                    text("Only the first part is shown.")
                        .font(CAPTION)
                        .color(c.muted)
                })),
        };
        let surface = c
            .popover(col().key("chip-page").role("dialog").w(w).h(h))
            .label(page.source.name().to_owned())
            .pin(Some((width - w) / 2.), Some((height - h) / 2.), None, None)
            .modal_tx(true, |s: &mut Self, tx| s.chip_input(Input::ClosePage, tx))
            .child(self.page_head(&page.source))
            .child(col().w_full().h(0.).grow(1.).child(
                scroll("chip-page-words").child(col().w_full().px(16.).pb(16.).child(body)),
            ));
        Some(self.pop_centred(surface))
    }

    /// What can be done with the file a page shows.
    fn page_tools(&self, source: &Source) -> Vec<El> {
        let c = self.data.colors;
        let file = |input| Action::InPane(self.active.number, crate::PaneAction::File(input));
        match source {
            Source::Disk(path) => vec![small(
                "chip-page-open",
                "Open in its own app",
                Icon::Out,
                c,
                Action::Chip(Input::Outside(path.clone())),
            )],
            // A sent file can go along with the next message too.
            Source::Sent(id, _) => vec![
                small(
                    "chip-page-again",
                    "Attach to the next message",
                    Icon::Add,
                    c,
                    file(crate::files::Input::Reuse(*id)),
                ),
                small(
                    "chip-page-save",
                    "Save a copy",
                    Icon::Download,
                    c,
                    file(crate::files::Input::Save(*id)),
                ),
            ],
            Source::Draft(_) => Vec::new(),
        }
    }

    fn page_head(&self, source: &Source) -> El {
        let c = self.data.colors;
        let help = match source {
            Source::Disk(path) => path.display().to_string(),
            _ => source.name().to_owned(),
        };
        row()
            .w_full()
            .h(44.)
            .pl(16.)
            .pr(8.)
            .gap(8.)
            .center_y()
            .child(rune::icon(
                super::file_icon(base(source.name()), c.dark()),
                16.,
            ))
            .child(
                text(source.name().to_owned())
                    .font(TITLE)
                    .color(c.text)
                    .truncate()
                    .min_w(0.)
                    .shrink()
                    .help(help),
            )
            .child(el().grow(1.))
            .children(self.page_tools(source))
            .child(small(
                "chip-page-close",
                "Close",
                Icon::X,
                c,
                Action::Chip(Input::ClosePage),
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::{Words, document, words};

    #[test]
    fn a_file_is_shown_as_text_or_not_at_all() {
        assert!(matches!(words(b"a\0b", true), Words::Other));
        assert!(matches!(words(&[0xff, 0xfe], true), Words::Other));
        let cut = "aé".as_bytes();
        let part = cut.get(..2).unwrap_or_default();
        assert!(matches!(words(part, false), Words::Text(t, false) if t == "a"));
    }

    #[test]
    fn code_is_fenced_past_its_own_fences() {
        assert_eq!(document("a.rs", "let a;\n"), "```rs\nlet a;\n```");
        assert_eq!(document("n.txt", "```"), "````txt\n```\n````");
        assert_eq!(document("n.md", "# Hi"), "# Hi");
        assert_eq!(
            document("n.md", "---\nname: a\n---\nHi"),
            "```yaml\nname: a\n```\nHi"
        );
    }
}
