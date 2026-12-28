use super::{Repos, Source};
use crate::{
    Action, Panel, Studio, Target,
    controls::{CAPTION, Icon, LABEL, button, scroll},
    forge::github_mark,
    places::Input,
};
use rune::{El, Key, Tx, col, el, row, text, text_input};

#[derive(Clone, Copy, Debug)]
pub enum Choice {
    Existing(i64),
    Add(Source),
    Scratch,
}

struct Entry {
    key: String,
    label: String,
    folder: String,
    choice: Choice,
}

impl Repos {
    pub fn reset_choice(&mut self) {
        self.at = 0;
        self.move_draft = false;
    }
}

impl Studio {
    fn destinations(&self) -> Vec<Entry> {
        let query = self.field.text.to_lowercase();
        let matches = |label: &str, folder: &str| {
            let words = format!("{label} {folder}").to_lowercase();
            query.split_whitespace().all(|q| words.contains(q))
        };
        let mut list = Vec::new();
        for p in self
            .data
            .overview
            .projects
            .iter()
            .filter(|p| !self.scratch(p))
        {
            let folder = p.roots.first().cloned().unwrap_or_default();
            if matches(&p.name, &folder) {
                list.push(Entry {
                    key: format!("project-pick-{}", p.id),
                    label: p.name.clone(),
                    folder,
                    choice: Choice::Existing(p.id),
                });
            }
        }
        list.sort_by_key(|entry| {
            let current =
                matches!(entry.choice, Choice::Existing(id) if id == self.active.target.project);
            (
                !entry.label.to_lowercase().starts_with(query.trim()),
                !current,
            )
        });
        for (key, label, choice) in [
            ("new", "Create local project", Choice::Add(Source::Create)),
            ("folder", "Open folder", Choice::Add(Source::Local)),
            (
                "clone",
                "Clone GitHub repository",
                Choice::Add(Source::Clone),
            ),
            (
                "github",
                "Create GitHub repository",
                Choice::Add(Source::Github),
            ),
            ("scratch", "Start without a project", Choice::Scratch),
        ] {
            if matches(label, "") {
                list.push(Entry {
                    key: format!("start-{key}"),
                    label: label.into(),
                    folder: String::new(),
                    choice,
                });
            }
        }
        list
    }

    pub fn start_in(&mut self, project: i64, move_draft: bool, tx: &mut Tx) {
        self.panel = None;
        if move_draft && self.active.target == Target::blank(self.active.target.project) {
            self.active.target = Target::blank(project);
            self.refresh();
            self.draft_changed(tx);
            self.persist();
            self.focus_editor(tx);
        } else {
            self.select(Target::blank(project), tx);
        }
    }

    pub fn choose_destination(&mut self, choice: Choice, tx: &mut Tx) {
        if self.panel != Some(Panel::NewThread) || self.pending.write {
            return;
        }
        let moving = self.repos.move_draft;
        match choice {
            Choice::Existing(id) => {
                if self.data.overview.projects.iter().any(|p| p.id == id) {
                    self.start_in(id, moving, tx);
                }
            }
            Choice::Scratch => self.new_scratch(moving, tx),
            Choice::Add(mode) => {
                self.show_from(Panel::Project, mode, tx);
                self.repos.move_draft = moving;
            }
        }
    }

    fn destination_key(&mut self, key: &Key, tx: &mut Tx) -> bool {
        if !matches!(key, Key::Enter | Key::Up | Key::Down) {
            return false;
        }
        let rows = self.destinations();
        let last = rows.len().saturating_sub(1);
        let at = self.repos.at.min(last);
        self.repos.at = match key {
            Key::Up if at == 0 => last,
            Key::Up => at.saturating_sub(1),
            Key::Down if at == last => 0,
            Key::Down => at.saturating_add(1),
            _ => {
                if let Some(entry) = rows.get(at) {
                    self.choose_destination(entry.choice, tx);
                }
                return true;
            }
        };
        if let Some(entry) = rows.get(self.repos.at) {
            tx.scroll_into_view(entry.key.clone());
        }
        true
    }

    pub fn chooser_height(&self) -> f32 {
        let count = self
            .data
            .overview
            .projects
            .iter()
            .filter(|p| !self.scratch(p))
            .take(6)
            .count();
        294. + 36. * f32::from(u8::try_from(count).unwrap_or(6))
    }

    pub fn thread_chooser(&self) -> El {
        let c = self.data.colors;
        let search = text_input(&self.field, LABEL)
            .key("project-search")
            .single_line()
            .label("Search projects")
            .placeholder("Search projects or folders", c.muted)
            .color(c.text)
            .min_w(0.)
            .grow(1.)
            .on_edit(|s: &mut Self| {
                s.repos.at = 0;
                &mut s.field
            })
            .on_input_key(|s: &mut Self, e, tx| s.destination_key(&e.key, tx));
        let bar = row()
            .h(34.)
            .center_y()
            .px(9.)
            .gap(8.)
            .radius(c.round(7.))
            .fill(c.surface)
            .border(1., c.line)
            .child(Icon::Search.draw(15., c.muted))
            .child(search);
        let rows = self.destinations();
        let mut list = scroll("project-pick-list");
        let mut actions = col();
        if rows.is_empty() {
            list = list.child(
                text("No matching projects or actions")
                    .font(LABEL)
                    .color(c.muted)
                    .padding(10.),
            );
        }
        let at = self.repos.at.min(rows.len().saturating_sub(1));
        for (index, entry) in rows.into_iter().enumerate() {
            let project = matches!(entry.choice, Choice::Existing(_));
            let line = self.destination_row(entry, index == at);
            if project {
                list = list.child(line);
            } else {
                actions = actions.child(line);
            }
        }
        col()
            .grow(1.)
            .min_h(0.)
            .gap(4.)
            .child(bar)
            .child(list)
            .child(el().h(1.).fill(c.line))
            .child(actions)
    }

    fn destination_row(&self, entry: Entry, selected: bool) -> El {
        let c = self.data.colors;
        let mark = match entry.choice {
            Choice::Existing(id) => self.project_mark(id, 16.),
            Choice::Add(Source::Local) => Icon::Folder.draw(16., c.muted),
            Choice::Add(Source::Create) => Icon::Add.draw(16., c.muted),
            Choice::Add(_) => github_mark(16., c),
            Choice::Scratch => Icon::Chat.draw(16., c.muted),
        };
        let action = Action::Place(Input::Choose(entry.choice));
        let mut line = button(entry.key, entry.label.clone(), c, action)
            .h(if matches!(entry.choice, Choice::Existing(_)) {
                36.
            } else {
                32.
            })
            .fill(c.text.alpha(if selected { 0.08 } else { 0. }))
            .child(mark)
            .child(
                text(entry.label)
                    .font(LABEL)
                    .color(c.text)
                    .truncate()
                    .min_w(0.)
                    .shrink(),
            );
        if !entry.folder.is_empty() {
            line = line.help(entry.folder.clone()).child(el().grow(1.)).child(
                text(entry.folder)
                    .font(CAPTION)
                    .color(c.muted)
                    .max_w(220.)
                    .min_w(0.)
                    .shrink()
                    .truncate(),
            );
        }
        line
    }

    pub(super) fn visibility(&self) -> El {
        let c = self.data.colors;
        let mut choices = row().gap(6.);
        for (public, label) in [(false, "Private"), (true, "Public")] {
            let selected = self.repos.public == public;
            let item = row()
                .key(format!("repo-{label}"))
                .label(label)
                .role("button")
                .focusable(true)
                .h(32.)
                .px(10.)
                .gap(6.)
                .center_y()
                .radius(c.round(7.))
                .fill(c.text.alpha(if selected { 0.1 } else { 0. }))
                .hover(c.text.alpha(0.07))
                .on_press(move |s: &mut Self| {
                    if !s.pending.write {
                        s.repos.public = public;
                    }
                })
                .children(selected.then(|| Icon::Check.draw(14., c.muted)))
                .child(text(label).font(LABEL).color(c.text));
            choices = choices.child(item);
        }
        choices
    }
}

#[cfg(test)]
mod tests {
    use crate::{Panel, check::click, projects::Source, tests::workspace};
    use anyhow::Result;
    use rune::{Key, KeyEvent, Mods};

    #[test]
    fn new_asks_first_and_changing_a_blank_chat_keeps_its_draft() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut rt = workspace(&dir, 1)?;
        let store = omarchycode::Store::at(dir.path())?;
        let other = store.project("Rocket", &[dir.path().display().to_string()])?;
        let projects = store.snapshot()?.projects;
        rt.update(|s, _| s.data.overview.projects = projects);
        click(&mut rt, "new")?;
        assert_eq!(rt.presented_focus_key(), Some("project-search"));
        assert_eq!(rt.state.active.target.thread, Some(1));
        click(&mut rt, "close-panel")?;
        assert_eq!(rt.state.active.target.thread, Some(1));
        click(&mut rt, "new")?;
        rt.paste("rocket");
        rt.frame(0.);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.);
        assert_eq!(rt.state.active.target, crate::Target::blank(other));
        rt.paste("Build this");
        rt.frame(0.);
        click(&mut rt, "pane-1/project-pick")?;
        click(&mut rt, "start-scratch")?;
        assert_ne!(rt.state.active.target.project, other);
        assert_eq!(rt.state.active.draft.text, "Build this");
        Ok(())
    }

    #[test]
    fn every_source_opens_its_form_without_submitting() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut rt = workspace(&dir, 1)?;
        for (key, mode) in [
            ("new", Source::Create),
            ("folder", Source::Local),
            ("clone", Source::Clone),
            ("github", Source::Github),
        ] {
            click(&mut rt, "new")?;
            click(&mut rt, &format!("start-{key}"))?;
            assert_eq!(rt.state.panel, Some(Panel::Project));
            assert_eq!(rt.state.source, mode);
            assert!(!rt.state.pending.write && !rt.state.repos.public);
            if mode == Source::Github {
                click(&mut rt, "repo-Public")?;
                assert!(rt.state.repos.public);
            }
            click(&mut rt, "cancel")?;
        }
        Ok(())
    }
}
