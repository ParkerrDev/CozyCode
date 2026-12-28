//! Files in the prompt and in messages that were sent, as T3 Code draws them.
use super::{Input, Studio};
use crate::{
    Action, Pane, PaneAction,
    chips::{self, file_icon},
    controls::{BODY, CAPTION, Icon, TITLE, button, small},
    theme::Colors,
};
use omarchycode::{Attachment, DraftFile, MAX_FILES, Message, mentions};
use rune::{El, ScrollSpec, TextStyle, Tx, col, el, icon, row, text};
use std::collections::BTreeSet;

/// With more cards than this, one fewer shows and the rest fold.
const FOLDS: usize = 4;
const CARD: f32 = 256.;

/// `bytes` in a larger unit, to the nearest `part` of it.
fn nearest(bytes: u64, part: u64, unit: u64) -> u64 {
    let half = unit.checked_div(2).unwrap_or(0);
    let whole = bytes.saturating_mul(part).saturating_add(half);
    whole.checked_div(unit).unwrap_or(bytes)
}

/// `812 B`, `1.4 KB`, `25 MB`: one digit after the point below ten.
pub fn size(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * 1024;
    let written = |unit: u64| {
        let tenths = nearest(bytes, 10, unit);
        if tenths < 100 {
            format!("{}.{}", tenths / 10, tenths % 10)
        } else {
            nearest(bytes, 1, unit).to_string()
        }
    };
    if bytes < KIB {
        format!("{bytes} B")
    } else if nearest(bytes, 1, KIB) < 1024 {
        format!("{} KB", written(KIB))
    } else {
        format!("{} MB", written(MIB))
    }
}

/// `PDF` from `report.pdf`, or `File` when the name says nothing.
fn ending(name: &str) -> String {
    let end = name.rsplit_once('.').map_or("", |(_, end)| end);
    let plain = (1..=8).contains(&end.len()) && end.bytes().all(|b| b.is_ascii_alphanumeric());
    if plain {
        end.to_ascii_uppercase()
    } else {
        "File".into()
    }
}

fn pasted(name: &str) -> bool {
    name.strip_suffix(".txt")
        .is_some_and(|stem| stem.starts_with("pasted-text"))
}

/// A name on one line, with a line under it while its group is hovered.
fn name(words: &str, style: TextStyle, c: Colors) -> El {
    row().w_full().min_w(0.).child(
        col()
            .min_w(0.)
            .shrink()
            .child(text(words.to_owned()).font(style).color(c.text).truncate())
            .child(
                el().w_full()
                    .h(1.)
                    .pin(Some(0.), None, None, Some(2.))
                    .fill(c.text)
                    .group_opacity(0., 1.),
            ),
    )
}

fn named_in(pane: &Pane) -> BTreeSet<String> {
    let ids = pane.draft.pills();
    ids.filter_map(|(_, id)| match mentions::chip::of(id)?.0 {
        mentions::Kind::Image(id) | mentions::Kind::File(id) => Some(id),
        _ => None,
    })
    .collect()
}

/// Whether the prompt of a pane names a file that goes along.
pub fn names(pane: &Pane, file: &DraftFile) -> bool {
    named_in(pane).contains(file.reference())
}

/// The icon, the name and what is known of a sent file.
fn card_face(file: &Attachment, c: Colors) -> El {
    let detail = match (file.available, pasted(&file.name)) {
        (false, _) => "Unavailable".to_owned(),
        (_, true) => size(file.bytes.unsigned_abs()),
        _ => format!(
            "{} · {}",
            ending(&file.name),
            size(file.bytes.unsigned_abs())
        ),
    };
    let tile = row()
        .w(36.)
        .h(36.)
        .shrink_by(0.)
        .center()
        .radius(c.soft(8.))
        .fill(c.background.alpha(0.6))
        .child(icon(file_icon(&file.name, c.dark()), 16.).color(c.muted));
    let words = col()
        .grow(1.)
        .min_w(0.)
        .shrink()
        .child(name(&file.name, TITLE, c))
        .child(text(detail).font(CAPTION).color(c.muted));
    row()
        .key(format!("file-card-{}", file.id))
        .grow(1.)
        .min_w(0.)
        .shrink()
        .gap(12.)
        .center_y()
        .radius(c.soft(12.))
        .child(tile)
        .child(words)
}

impl Studio {
    /// The images of a draft as tiles, then the files its text does not name.
    pub fn draft_files(&self, pane: &Pane) -> Option<El> {
        let n = pane.number;
        let tiles = self.draft_pictures(pane);
        let drawn: Vec<usize> = tiles.iter().map(|(i, _)| *i).collect();
        let named = named_in(pane);
        let rows: Vec<El> = pane
            .files
            .iter()
            .enumerate()
            .take(MAX_FILES)
            .filter(|(i, file)| !drawn.contains(i) && !named.contains(file.reference()))
            .map(|(i, file)| self.unnamed_row(n, i, file))
            .collect();
        let pending = self.preparing_images(pane);
        if tiles.is_empty() && pending.is_empty() && rows.is_empty() {
            return None;
        }
        let strip = (!tiles.is_empty() || !pending.is_empty()).then(|| {
            let tiles = tiles.into_iter().map(|(_, tile)| tile);
            row()
                .gap(8.)
                .flex_wrap()
                .w_full()
                .children(tiles)
                .children(pending)
        });
        Some(
            col()
                .key(format!("pane-{n}/files"))
                .w_full()
                .max_h((self.stage_height(pane) / 4.).clamp(64., 320.))
                .gap(4.)
                .scroll(ScrollSpec::default())
                .children(strip)
                .children(rows),
        )
    }

    fn unnamed_row(&self, n: u8, at: usize, file: &DraftFile) -> El {
        let c = self.data.colors;
        let look = Action::Chip(chips::Input::Preview(chips::Source::Draft(file.clone())));
        let remove = small(
            format!("pane-{n}/remove-{at}"),
            "Remove file",
            Icon::X,
            c,
            Action::InPane(n, PaneAction::File(Input::Remove(at))),
        );
        row()
            .key(format!("pane-{n}/file-{at}"))
            .w_full()
            .h(28.)
            .px(4.)
            .gap(8.)
            .center_y()
            .child(icon(file_icon(&file.name, c.dark()), 16.).color(c.muted))
            .child(
                name(&file.name, BODY, c)
                    .key(format!("pane-{n}/preview-{at}"))
                    .hover_group()
                    .grow(1.)
                    .shrink()
                    .role("button")
                    .label(format!("Preview {}", file.name))
                    .focusable(true)
                    .on_press(move |s: &mut Self, tx: &mut Tx| s.act(look.clone(), tx)),
            )
            .child(
                text(size(u64::from(file.bytes)))
                    .font(CAPTION)
                    .color(c.muted),
            )
            .child(remove.help(format!("Remove {}", file.name)))
    }

    /// The images of a message, then a card for every other file.
    pub fn sent_files(&self, n: u8, message: &Message) -> El {
        let user = message.role == "user";
        let tiles = self.sent_pictures(n, message);
        let drawn: Vec<i64> = tiles.iter().map(|(id, _)| *id).collect();
        let others = message.attachments.iter().take(128);
        let others: Vec<&Attachment> = others.filter(|f| !drawn.contains(&f.id)).collect();
        let open = self.files_ui.open.contains(&message.id);
        let folds = others.len() > FOLDS;
        let shown = if folds && !open {
            FOLDS.saturating_sub(1)
        } else {
            others.len()
        };
        let hidden = others.len().saturating_sub(shown);
        let fold = folds.then(|| self.fold_button(message.id, hidden));
        let cards = others.into_iter().take(shown);
        let strip = (!tiles.is_empty()).then(|| {
            let tiles = tiles.into_iter().map(|(_, tile)| tile);
            let strip = row().flex_wrap().gap(6.).w_full().children(tiles);
            if user { strip.justify_end() } else { strip }
        });
        let list = col()
            .gap(4.)
            .children(cards.map(|file| self.sent_card(n, file)))
            .children(fold);
        let list = if user { list.items_end() } else { list };
        col().w_full().gap(6.).children(strip).child(
            row()
                .w_full()
                .child(if user { el().grow(1.) } else { el() })
                .child(list),
        )
    }

    fn fold_button(&self, message: i64, hidden: usize) -> El {
        let c = self.data.colors;
        let words = if hidden == 0 {
            "Show less".to_owned()
        } else {
            format!("Show {hidden} more")
        };
        button(
            format!("files-more-{message}"),
            words.clone(),
            c,
            Action::InPane(self.active.number, PaneAction::File(Input::More(message))),
        )
        .h(24.)
        .child(text(words).font(CAPTION).color(c.muted))
    }

    fn sent_card(&self, n: u8, file: &Attachment) -> El {
        let c = self.data.colors;
        let id = file.id;
        let face = card_face(file, c);
        let card = row()
            .w(CARD)
            .py(8.)
            .pl(8.)
            .pr(4.)
            .gap(4.)
            .center_y()
            .radius(c.round(16.))
            .fill(c.bubble);
        if !file.available {
            return card.child(face);
        }
        let look = Action::Chip(chips::Input::Preview(chips::Source::Sent(
            id,
            file.name.clone(),
        )));
        let face = face
            .hover_group()
            .role("button")
            .label(format!("Preview {}", file.name))
            .focusable(true)
            .on_press(move |s: &mut Self, tx: &mut Tx| s.act(look.clone(), tx));
        let save = small(
            format!("save-{id}"),
            "Download",
            Icon::Download,
            c,
            Action::InPane(n, PaneAction::File(Input::Save(id))),
        );
        let save = save.w(24.).h(24.).help(format!("Download {}", file.name));
        card.child(face).child(save)
    }
}

#[cfg(test)]
mod tests {
    use super::{ending, size};

    #[test]
    fn a_card_says_what_a_file_is_and_how_large() {
        assert_eq!(ending("report.pdf"), "PDF");
        assert_eq!(ending("Makefile"), "File");
        assert_eq!(size(812), "812 B");
        assert_eq!(size(1434), "1.4 KB");
        assert_eq!(size(40 * 1024), "40 KB");
        assert_eq!(size(25 * 1024 * 1024), "25 MB");
    }
}
