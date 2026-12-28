use super::Input;
use crate::{
    Action, Pane, Panel, Studio,
    controls::{CAPTION, Icon, LABEL, button, over_row, scroll, small},
};
use omarchycode::drafts::{Draft, DraftOp, PAGE};
use rune::{Align, El, Side, col, row, text};

/// The longest a saved prompt runs on its row, as in T3 Code.
const SNIPPET: usize = 90;
/// How much of a prompt the larger view shows.
const LINES: usize = 5;

impl super::Shelf {
    pub(super) fn clamp_highlight(&mut self) {
        let count = self.rows.len().saturating_add(self.local_rows.len());
        self.highlight = self.highlight.min(count.saturating_sub(1));
        if count == 0 {
            self.open = None;
        }
    }
}

impl Studio {
    /// Reads the saved prompts of a project once it becomes the active one.
    pub fn sync_stash(&mut self) {
        let project = self.active.target.project;
        if self.worker.is_none() || self.shelf.pending || self.shelf.asked == project {
            return;
        }
        self.shelf.asked = project;
        self.shelf.open = None;
        self.run_draft(project, None, 0, DraftOp::List { before: 0 });
    }

    fn stashed(&self) -> Vec<&Draft> {
        if self.shelf.project != self.active.target.project {
            return Vec::new();
        }
        let mut rows: Vec<_> = self
            .shelf
            .local_rows
            .iter()
            .chain(&self.shelf.rows)
            .collect();
        rows.sort_by_key(|d| std::cmp::Reverse(d.seq));
        rows
    }

    fn stash_matches(&self) -> impl Iterator<Item = (usize, &Draft)> {
        let words = omarchycode::fuzzy::words(&self.field.text);
        self.stashed()
            .into_iter()
            .enumerate()
            .filter(move |(_, draft)| {
                omarchycode::fuzzy::distance(&words, &draft.body.to_lowercase()).is_some()
            })
    }

    pub(crate) fn first_stash_match(&self) -> Option<String> {
        self.stash_matches()
            .next()
            .map(|(_, draft)| draft.id.clone())
    }

    /// A single tab opens the drawer. Before the first save it also offers
    /// a mouse target for the keyboard shortcut.
    pub fn stash_tab(&self, pane: &Pane) -> Option<El> {
        let c = self.data.colors;
        let n = pane.number;
        if n != self.active.number || pane.organizing() || self.menu_over(n) {
            return None;
        }
        let count = self.stashed().len();
        let (key, label, help, action) = if count > 0 {
            (
                "stashed",
                format!("Stashed prompts: {count}. Open stash"),
                "Open stash",
                Input::Menu(Some(n)),
            )
        } else if !pane.draft.text.trim().is_empty() || !pane.files.is_empty() {
            (
                "save-draft",
                "Stash this prompt".into(),
                "Save this prompt for later",
                Input::Save(n),
            )
        } else {
            return None;
        };
        let tab = button(format!("pane-{n}/{key}"), label, c, Action::Drafts(action))
            .h(23.)
            .px(9.)
            .gap(6.)
            .radius(c.round(12.))
            .fill(c.surface)
            .border(1., c.text.alpha(0.08))
            .help(self.keys.hint(help, "stash"))
            .disabled(self.shelf.pending || self.pending.write)
            .child(Icon::Bookmark.draw(12., c.muted))
            .child(text("Stash").font(CAPTION).color(c.muted))
            .children((count > 0).then(|| {
                row()
                    .h(15.)
                    .min_w(16.)
                    .px(4.)
                    .center()
                    .radius(c.round(8.))
                    .fill(c.text.alpha(0.06))
                    .child(text(count.to_string()).font(CAPTION).color(c.muted))
            }));
        Some(
            row()
                .key(format!("pane-{n}/stash"))
                .shrink_by(0.)
                .child(tab),
        )
    }

    pub fn stash_menu(&self) -> Option<El> {
        let n = self.shelf.open?;
        let rows = self.stashed();
        if n != self.active.number || self.panel.is_some() {
            return None;
        }
        let c = self.data.colors;
        let mut list = scroll("stash-list").gap(1.);
        if rows.is_empty() {
            list = list.child(
                text("Nothing stashed yet.")
                    .font(LABEL)
                    .color(c.muted)
                    .pl(12.),
            );
        }
        for (index, draft) in rows.iter().enumerate() {
            list = list.child(self.stash_row(draft, index));
        }
        let height =
            f32::from(u16::try_from(rows.len().clamp(1, 8)).unwrap_or(8)).mul_add(31., 43.);
        let [_, _, width, _] = self.suggest.card;
        let drawer = col()
            .key("stash-menu")
            .w((width - 44.).max(180.))
            .h(height)
            .padding(5.)
            .on_key_preview(Self::stash_key)
            .modal_tx(true, |s: &mut Self, tx| {
                s.shelf.open = None;
                s.focus_editor(tx);
            })
            .child(self.stash_head(rows.len()))
            .child(list);
        Some(self.follow_anchor(
            self.drawer(drawer),
            if self.has_task_strip(&self.active) {
                format!("pane-{n}/tasks")
            } else {
                format!("pane-{n}/card")
            },
            (Side::Top, Align::Center, 0.),
        ))
    }

    fn stash_head(&self, count: usize) -> El {
        let c = self.data.colors;
        let close = button(
            "stash-close",
            "Close stash",
            c,
            Action::Drafts(Input::Menu(None)),
        )
        .h(30.)
        .px(8.)
        .gap(10.)
        .grow(1.)
        .child(Icon::Bookmark.draw(14., c.muted))
        .child(text("Stash").font(LABEL).color(c.muted).grow(1.))
        .child(text(count.to_string()).font(LABEL).color(c.muted))
        .child(Icon::Up.draw(13., c.muted));
        let save = (!self.active.draft.text.trim().is_empty() || !self.active.files.is_empty())
            .then(|| {
                small(
                    "stash-save",
                    "Stash current prompt",
                    Icon::Bookmark,
                    c,
                    Action::Drafts(Input::Save(self.active.number)),
                )
                .disabled(self.shelf.pending)
            });
        row().center_y().child(close).children(save).child(
            small(
                "stash-expand",
                "Search and read them in full",
                Icon::Expand,
                c,
                Action::Show(Panel::Stash),
            )
            .w(28.)
            .h(26.),
        )
    }

    pub fn stash_key(&mut self, event: &rune::KeyEvent, tx: &mut rune::Tx) -> bool {
        use rune::Key;
        if self.shelf.open != Some(self.active.number) || self.panel.is_some() {
            return false;
        }
        let plain = event.mods == rune::Mods::NONE;
        let rows = self.stashed();
        let last = rows.len().saturating_sub(1);
        let at = self.shelf.highlight.min(last);
        let action = match event.key {
            Key::Escape if plain => Input::Menu(None),
            Key::Up | Key::Down if plain => {
                let next = match event.key {
                    Key::Up if at == 0 => last,
                    Key::Up => at.saturating_sub(1),
                    _ if at == last => 0,
                    _ => at.saturating_add(1),
                };
                self.shelf.highlight = next;
                tx.scroll_into_view(format!("stash-{next}"));
                return true;
            }
            Key::Enter if plain => {
                let Some(row) = rows.get(at) else {
                    return true;
                };
                Input::Restore(row.id.clone())
            }
            Key::Backspace
                if (event.mods.cmd || event.mods.ctrl) && !event.mods.shift && !event.mods.alt =>
            {
                let Some(row) = rows.get(at) else {
                    return true;
                };
                Input::Remove(row.id.clone())
            }
            Key::Enter => return true,
            _ => return false,
        };
        self.draft_input(action, tx);
        true
    }

    /// The larger view: a search, and enough of each prompt to tell it apart.
    pub(crate) fn stash_board(&self) -> El {
        let c = self.data.colors;
        let mut list = scroll("stash-board").gap(6.);
        let mut any = false;
        for (index, draft) in self.stash_matches() {
            list = list.child(self.stash_card(draft, index));
            any = true;
        }
        if !any {
            let words = if self.stashed().is_empty() {
                self.keys
                    .hint("Choose Stash above the composer to save a prompt", "stash")
            } else {
                "No matches. Try fewer words.".to_owned()
            };
            list = list.child(text(words).font(LABEL).color(c.muted).wrap().px(6.).py(5.));
        }
        if self.shelf.rows.len() == usize::from(PAGE)
            && let Some(last) = self.shelf.rows.last()
        {
            let older = Action::Drafts(Input::Load(last.seq));
            list = list.child(
                button("stash-older", "Older prompts", c, older)
                    .h(28.)
                    .child(text("Older prompts").font(LABEL).color(c.muted)),
            );
        }
        col()
            .w_full()
            .grow(1.)
            .min_h(0.)
            .padding(8.)
            .gap(8.)
            .child(
                row()
                    .center_y()
                    .gap(2.)
                    .child(self.finder("Search stashed prompts"))
                    .child(small("close-panel", "Close", Icon::X, c, Action::Dismiss)),
            )
            .child(list)
    }

    /// Tall enough for what is stashed, up to most of a small window.
    pub(crate) fn stash_height(&self) -> f32 {
        let cards: f32 = self
            .stash_matches()
            .map(|(_, d)| card_height(&d.body))
            .sum();
        (cards + 56.).clamp(110., 560.)
    }

    fn stash_card(&self, draft: &Draft, index: usize) -> El {
        let c = self.data.colors;
        let id = || draft.id.clone();
        let open = Action::Drafts(Input::Restore(id()));
        let tool = |key: &str, label, icon, input| {
            small(
                format!("{key}-{index}"),
                label,
                icon,
                c,
                Action::Drafts(input),
            )
            .w(26.)
            .h(26.)
        };
        let tools = row()
            .children(
                self.shelf
                    .files(&draft.id)
                    .is_empty()
                    .then(|| tool("stash-edit", "Edit", Icon::Edit, Input::Edit(id()))),
            )
            .child(tool(
                "stash-remove",
                "Delete",
                Icon::Trash,
                Input::Remove(id()),
            ));
        row()
            .key(format!("stash-card-{}", draft.id))
            .hover_group()
            .radius(c.round(9.))
            .fill(c.text.alpha(0.035))
            .hover(c.text.alpha(0.06))
            .child(
                row()
                    .key(format!("stash-open-{index}"))
                    .role("button")
                    .label(snippet(&draft.body))
                    .focusable(true)
                    .radius(c.round(9.))
                    .px(9.)
                    .on_press(move |s: &mut Self, tx: &mut rune::Tx| s.act(open.clone(), tx))
                    .grow(1.)
                    .shrink()
                    .min_w(0.)
                    .help("Put this prompt back in the composer")
                    .child(self.stash_icons(draft))
                    .child(self.card_words(draft)),
            )
            .child(over_row(tools, false, c))
    }

    fn card_words(&self, draft: &Draft) -> El {
        let c = self.data.colors;
        let words = draft.body.split_whitespace().count();
        let mut about = match words {
            1 => "1 word".to_owned(),
            n => format!("{n} words"),
        };
        let files = self.shelf.files(&draft.id);
        if !files.is_empty() {
            about = format!("{} attached · This window", files.len());
        }
        if draft.parallel {
            about.push_str(" · Parallel edit");
        }
        col()
            .grow(1.)
            .min_w(0.)
            .shrink()
            .px(2.)
            .py(8.)
            .gap(5.)
            .child(
                text(preview(&draft.body))
                    .font(LABEL)
                    .color(c.text)
                    .wrap_anywhere()
                    .max_lines(LINES),
            )
            .child(text(about).font(CAPTION).color(c.muted))
    }

    fn stash_icons(&self, draft: &Draft) -> El {
        let files = self.shelf.files(&draft.id);
        if files.is_empty() {
            return Icon::File.draw(14., self.data.colors.muted);
        }
        let items = files
            .iter()
            .take(3)
            .map(|file| self.stash_thumbnail(file).help(file.name.clone()));
        let extra = files.len().saturating_sub(3);
        row()
            .gap(3.)
            .center_y()
            .children(items)
            .children((extra > 0).then(|| {
                text(format!("+{extra}"))
                    .font(CAPTION)
                    .color(self.data.colors.muted)
            }))
    }

    fn stash_row(&self, draft: &Draft, index: usize) -> El {
        let c = self.data.colors;
        let line = snippet(&draft.body);
        row()
            .key(format!("stash-row-{}", draft.id))
            .hover_group()
            .on_pointer_move_local(move |s: &mut Self, point, tx| {
                if point.pressing || s.shelf.highlight == index {
                    tx.live_only();
                } else {
                    s.shelf.highlight = index;
                }
            })
            .fill(c.text.alpha(if self.shelf.highlight == index {
                0.085
            } else {
                0.
            }))
            .radius(c.soft(8.))
            .center_y()
            .h(30.)
            .child(
                button(
                    format!("stash-{index}"),
                    format!("Restore stashed prompt: {line}"),
                    c,
                    Action::Drafts(Input::Restore(draft.id.clone())),
                )
                .on_focus_change(move |s: &mut Self, focused, _| {
                    if focused {
                        s.shelf.highlight = index;
                    }
                })
                .hover(c.text.alpha(0.))
                .grow(1.)
                .shrink()
                .min_w(0.)
                .help("Put this prompt back in the composer")
                .child(self.stash_icons(draft))
                .child(text(line).font(LABEL).color(c.text).shrink().truncate()),
            )
            .child(over_row(
                row().child(
                    small(
                        format!("unstash-{index}"),
                        "Delete saved prompt",
                        Icon::Trash,
                        c,
                        Action::Drafts(Input::Remove(draft.id.clone())),
                    )
                    .w(26.)
                    .h(24.),
                ),
                false,
                c,
            ))
    }
}

/// The start of a prompt with its own lines, without the blank ones.
fn preview(body: &str) -> String {
    let start: String = body.chars().take(900).collect();
    let lines = start.lines().map(str::trim_end).filter(|l| !l.is_empty());
    lines.take(LINES).collect::<Vec<_>>().join("\n")
}

/// About how tall a prompt's card is, for a popup that fits its cards.
fn card_height(body: &str) -> f32 {
    let lines = preview(body)
        .lines()
        .map(|line| line.chars().count().div_ceil(88).max(1))
        .sum::<usize>()
        .clamp(1, LINES);
    f32::from(u16::try_from(lines).unwrap_or(1)).mul_add(18., 46.)
}

fn snippet(body: &str) -> String {
    use unicode_segmentation::UnicodeSegmentation;
    let line = body
        .split_whitespace()
        .take(64)
        .collect::<Vec<_>>()
        .join(" ");
    if line.graphemes(true).nth(SNIPPET).is_none() {
        return line;
    }
    let mut short: String = line.graphemes(true).take(SNIPPET).collect();
    short.truncate(short.trim_end().len());
    short.push('…');
    short
}

#[cfg(test)]
mod tests {
    use super::snippet;
    use crate::{
        check::click,
        tests::{pump_until, workspace},
    };
    use anyhow::{Context, Result};

    #[test]
    fn a_saved_prompt_reads_as_one_short_line() {
        assert_eq!(snippet("One\n\n  two"), "One two");
        assert_eq!(
            snippet(&format!("{}👩🏽‍💻!", "a".repeat(89))),
            format!("{}👩🏽‍💻…", "a".repeat(89))
        );
        let long = snippet(&"word ".repeat(60));
        assert!(long.ends_with('…') && long.chars().count() <= 91);
    }

    #[test]
    fn the_tab_shows_only_with_a_prompt_and_restores_what_it_saved() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut rt = workspace(&dir, 1)?;
        rt.update(|s, _| s.setup(std::sync::Arc::new(|| {})));
        pump_until(&mut rt, |s| !s.shelf.pending)?;
        rt.frame(0.);
        assert!(rt.find("pane-1/stash").is_none());
        rt.paste("Check the parser");
        rt.frame(0.);
        click(&mut rt, "pane-1/save-draft")?;
        pump_until(&mut rt, |s| !s.shelf.pending)?;
        rt.frame(0.);
        assert_eq!(rt.state.active.draft.text, "");
        assert!(rt.find("pane-1/save-draft").is_none());
        click(&mut rt, "pane-1/stashed")?;
        click(&mut rt, "stash-0")?;
        pump_until(&mut rt, |s| !s.shelf.pending)?;
        assert_eq!(rt.state.active.draft.text, "Check the parser");
        assert_eq!(rt.state.shelf.rows.len(), 0);
        rt.state.shelf.undo.as_ref().context("undo kept")?;
        Ok(())
    }

    #[test]
    fn enter_follows_the_pointer_and_arrows_take_over_without_moving_it() -> Result<()> {
        use rune::{Key, KeyEvent, Mods};
        let dir = tempfile::tempdir()?;
        let mut rt = workspace(&dir, 1)?;
        let store = rt.state.store.clone().context("store")?;
        let project = rt.state.active.target.project;
        for body in ["First", "Second", "Third"] {
            store.save_draft(project, body)?;
        }
        rt.update(|s, _| s.setup(std::sync::Arc::new(|| {})));
        pump_until(&mut rt, crate::Studio::shelf_ready)?;
        rt.frame(0.);
        click(&mut rt, "pane-1/stashed")?;
        let (x, y) = rt.find("stash-1").context("second row")?;
        rt.pointer_move(x, y);
        rt.frame(0.);
        assert_eq!(rt.state.shelf.highlight, 1);
        rt.key(KeyEvent {
            key: Key::Down,
            mods: Mods::NONE,
        });
        rt.frame(0.);
        assert_eq!(rt.state.shelf.highlight, 2);
        rt.pointer_move(x + 2., y);
        rt.frame(0.);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::NONE,
        });
        pump_until(&mut rt, crate::Studio::shelf_ready)?;
        assert_eq!(rt.state.active.draft.text, "Second");
        assert_eq!(store.project_drafts(project, 0)?.len(), 2);
        Ok(())
    }

    #[test]
    fn keyboard_restores_the_highlight_and_keeps_the_existing_prompt() -> Result<()> {
        use rune::{Key, KeyEvent, Mods};
        let dir = tempfile::tempdir()?;
        let mut rt = workspace(&dir, 1)?;
        let store = rt.state.store.clone().context("store")?;
        let project = rt.state.active.target.project;
        store.save_draft(project, "First")?;
        store.save_draft(project, "Second")?;
        rt.update(|s, _| s.setup(std::sync::Arc::new(|| {})));
        pump_until(&mut rt, crate::Studio::shelf_ready)?;
        rt.paste("Current");
        rt.frame(0.);
        click(&mut rt, "pane-1/stashed")?;
        for key in [Key::Up, Key::Enter] {
            rt.key(KeyEvent {
                key,
                mods: Mods::NONE,
            });
            rt.frame(0.);
        }
        pump_until(&mut rt, crate::Studio::shelf_ready)?;
        assert_eq!(rt.state.active.draft.text, "Current\n\nFirst");
        assert_eq!(rt.state.shelf.rows.len(), 1);
        click(&mut rt, "pane-1/stashed")?;
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::NONE,
        });
        rt.frame(0.);
        assert!(rt.state.shelf.open.is_none());
        assert_eq!(rt.state.active.draft.text, "Current\n\nFirst");
        assert_eq!(store.project_drafts(project, 0)?.len(), 1);
        Ok(())
    }
}
