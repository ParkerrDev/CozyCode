//! A project in the sidebar, as T3 Code draws one: its own icon, its whole
//! name, and what can be done with it on hover, on a double click and in the
//! menu. Nothing holds room for a button that is not there.
use super::{
    Input, Reply,
    art::Thumbnail,
    rows::{Tone, counted},
};
use crate::{
    Action, Studio, Target,
    controls::{CAPTION, Icon, TITLE, button, small, turning},
    identity::project_initials,
    worker::Event,
};
use omarchycode::{
    Project,
    identity::{Gallery, Subject, Updates},
};
use rune::{El, ImageCache, Key, SurfaceFit, TextEdit, TextStyle, Tx, Waker, el, row, text};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

const ICON: f32 = 18.;
const POLL: Duration = Duration::from_secs(3);

#[derive(Default)]
pub struct Marks {
    cache: Option<ImageCache>,
    held: BTreeMap<Subject, Thumbnail>,
    gallery: Option<Gallery>,
    checked: Option<Instant>,
}

#[derive(Debug)]
pub struct Found {
    gallery: Gallery,
    updates: Updates,
}

impl Marks {
    pub fn start(&mut self, wake: Waker) {
        self.cache = Some(ImageCache::new(wake));
        self.gallery = Some(Gallery::default());
    }

    pub fn forget(&mut self) {
        self.checked = None;
    }

    pub fn keep(&mut self, found: Found) -> bool {
        self.gallery = Some(found.gallery);
        let Some(cache) = &self.cache else {
            return false;
        };
        for (key, bytes) in found.updates.images {
            if let Some(bytes) = bytes {
                self.held.insert(key, Thumbnail::load(cache, bytes));
            } else {
                self.held.remove(&key);
            }
        }
        found.updates.refresh
    }

    pub fn pixels(&self, thread: &omarchycode::Thread, dark: bool) -> Option<rune::Pixels> {
        self.get(Subject::Thread(thread.id), dark)
            .or_else(|| self.get(Subject::Project(thread.project), dark))
            .cloned()
    }

    fn get(&self, key: Subject, dark: bool) -> Option<&rune::Pixels> {
        self.held.get(&key)?.pixels(dark)
    }

    pub(crate) fn thumbnail(&self, bytes: Vec<u8>) -> Option<Thumbnail> {
        Some(Thumbnail::load(self.cache.as_ref()?, bytes))
    }

    fn remaining(&self) -> Duration {
        self.checked
            .map_or(Duration::ZERO, |at| POLL.saturating_sub(at.elapsed()))
    }
}

/// A project whose name is being changed where it stands.
pub struct Renaming {
    pub project: i64,
    pub text: TextEdit,
}

impl Studio {
    pub(crate) fn poll_marks(&mut self, tx: &mut Tx) {
        if self.worker.is_none() {
            return;
        }
        self.fetch_marks();
        tx.wake_after(
            self.threads
                .marks
                .remaining()
                .max(Duration::from_millis(250)),
        );
    }

    /// Only one scan can own the gallery at a time. A save during a scan
    /// schedules another pass without clearing the images on screen.
    pub fn fetch_marks(&mut self) {
        let Some(worker) = &self.worker else { return };
        let marks = &mut self.threads.marks;
        if !marks.remaining().is_zero() {
            return;
        }
        let Some(mut gallery) = marks.gallery.take() else {
            return;
        };
        marks.checked = Some(Instant::now());
        let projects = self.data.overview.projects.clone();
        if worker
            .task(move |store| {
                let updates = gallery.refresh(store, &projects).unwrap_or_default();
                Event::Thread(Reply::Marks(Box::new(Found { gallery, updates })))
            })
            .is_err()
        {
            marks.gallery = Some(Gallery::default());
        }
    }

    fn linked_mark(&self, key: Subject, size: f32) -> Option<El> {
        let pixels = self.threads.marks.get(key, self.data.colors.dark())?;
        Some(self.mark_view(pixels, size))
    }

    pub(crate) fn mark_view(&self, pixels: &rune::Pixels, size: f32) -> El {
        el().w(size)
            .h(size)
            .radius(self.data.colors.soft(size * 0.25))
            .pixels_fit(pixels, SurfaceFit::Fit)
    }

    pub fn thread_mark(&self, id: i64, size: f32) -> Option<El> {
        self.linked_mark(Subject::Thread(id), size)
    }

    pub fn target_mark(&self, target: Target, size: f32) -> El {
        target
            .thread
            .and_then(|id| self.thread_mark(id, size))
            .unwrap_or_else(|| self.project_mark(target.project, size))
    }

    pub fn scratch(&self, project: &Project) -> bool {
        self.store.as_ref().is_some_and(|s| s.is_scratch(project))
    }

    /// The project's own icon, or its initials.
    pub fn project_mark(&self, id: i64, size: f32) -> El {
        let c = self.data.colors;
        let Some(project) = self.any_project(id) else {
            return project_initials("Project", size, c);
        };
        let away = self.data.copies.loose.contains(&id);
        if away || self.scratch(project) {
            return row()
                .w(size)
                .h(size)
                .center()
                .child(Icon::Chat.draw(size - 2., c.muted));
        }
        self.linked_mark(Subject::Project(id), size)
            .unwrap_or_else(|| project_initials(&project.name, size, c))
    }

    pub fn project_row(&self, project: &Project, used: bool) -> El {
        let c = self.data.colors;
        let id = project.id;
        if let Some(edit) = self.threads.renaming.as_ref().filter(|e| e.project == id) {
            return row()
                .key(format!("project-row-{id}"))
                .h(32.)
                .px(9.)
                .gap(8.)
                .center_y()
                .radius(c.round(8.))
                .fill(c.text.alpha(0.07))
                .child(self.project_mark(id, ICON))
                .child(self.project_field(edit, TITLE));
        }
        let add = small(
            format!("new-in-{id}"),
            "New thread in this project",
            Icon::New,
            c,
            Action::Thread(Input::NewIn(id)),
        )
        .w(26.)
        .h(26.)
        .fill(c.surface)
        .hover(c.surface.mix(c.text, 0.1))
        .group_opacity(0., 1.)
        .pin(None, Some(3.), Some(3.), None);
        row()
            .key(format!("project-row-{id}"))
            .hover_group()
            .child(self.project_button(project, used))
            .child(add)
    }

    /// The row itself. It folds the threads below, or starts the first one.
    fn project_button(&self, project: &Project, used: bool) -> El {
        let c = self.data.colors;
        let id = project.id;
        let threads = &self.data.overview.threads;
        let listed: Vec<_> = threads
            .iter()
            .filter(|t| t.project == id && self.listed(t))
            .collect();
        let count = listed.len();
        let folds = used && count > 0;
        let hidden = folds && self.collapsed.contains(&id);
        let action = if folds {
            Action::Fold(id)
        } else {
            Action::Thread(Input::NewIn(id))
        };
        let mut item = button(format!("project-{id}"), project.name.clone(), c, action)
            .grow(1.)
            .min_w(0.)
            .shrink()
            .help(project.name.clone())
            .gap(6.)
            .child(if folds {
                turning(!hidden, 15., c.text)
            } else {
                el().w(15.)
            })
            .child(self.project_mark(id, ICON))
            .child(
                text(project.name.clone())
                    .color(c.text)
                    .font(TITLE)
                    .truncate()
                    .shrink()
                    .min_w(0.),
            );
        if folds {
            item = item.expanded(!hidden);
        }
        if folds {
            item = item
                .child(
                    text(count.to_string())
                        .key(format!("project-count-{id}"))
                        .font(CAPTION)
                        .color(c.muted),
                )
                .child(el().grow(1.))
                .children(self.project_states(&listed));
        }
        if Target::blank(id) == self.active.target {
            item = item.fill(c.tint);
        }
        Self::project_presses(item, id, !self.scratch(project))
    }

    /// How many of its threads wait for an answer, work, failed or are done.
    fn project_states(&self, threads: &[&crate::Thread]) -> Vec<El> {
        let c = self.data.colors;
        let mut counts = [0_u32; 4];
        for t in threads {
            let facts = self.facts(t.id);
            let at = if facts.is_some_and(|f| f.approval) {
                0
            } else if self.thread_running(t.id) {
                1
            } else if t.status == "failed" {
                2
            } else if facts.is_some_and(|f| f.unread) {
                3
            } else {
                continue;
            };
            if let Some(n) = counts.get_mut(at) {
                *n = n.saturating_add(1);
            }
        }
        let shown = [
            (Icon::Ask, Tone::Warning.ink(c), "need you"),
            (Icon::Working, Tone::Info.ink(c), "working"),
            (Icon::Alert, c.error, "failed"),
            (Icon::Settle, Tone::Success.ink(c), "done"),
        ];
        counts
            .into_iter()
            .zip(shown)
            .filter(|(n, _)| *n > 0)
            .map(|(n, (icon, ink, word))| counted(icon, n, ink).help(format!("{n} {word}")))
            .collect()
    }

    /// Double-click or F2 renames, Delete asks, and the menu holds the rest.
    fn project_presses(item: El, id: i64, renames: bool) -> El {
        item.on_double_press(move |s: &mut Self, tx: &mut Tx| {
            if renames {
                s.act(Action::Thread(Input::RenameProject(id)), tx);
            }
        })
        .on_key(move |s: &mut Self, event, tx| {
            let input = match event.key {
                Key::Function(2) if renames => Input::RenameProject(id),
                Key::Delete => Input::AskProject(id),
                _ => return false,
            };
            s.act(Action::Thread(input), tx);
            true
        })
        .on_secondary_press(move |s: &mut Self, _, tx| {
            s.close_thread_menus();
            s.act(Action::Thread(Input::Project(Some(id))), tx);
        })
    }

    /// The name itself, open for writing.
    pub fn project_field(&self, edit: &Renaming, font: TextStyle) -> El {
        let c = self.data.colors;
        super::rows::in_place(&edit.text, "project-edit", font, c)
            .label("Project name")
            .placeholder("Name", c.muted)
            .on_edit(|s: &mut Self| match s.threads.renaming.as_mut() {
                Some(edit) => &mut edit.text,
                None => &mut s.name,
            })
            .on_input_key(|s: &mut Self, event, tx| {
                match event.key {
                    Key::Enter => s.act(Action::Thread(Input::CommitProject), tx),
                    Key::Escape => s.threads.renaming = None,
                    _ => return false,
                }
                true
            })
            .on_focus_change(|s: &mut Self, on, tx| {
                if !on {
                    s.act(Action::Thread(Input::CommitProject), tx);
                }
            })
    }

    pub(super) fn rename_project(&mut self, id: i64, tx: &mut Tx) {
        let projects = &self.data.overview.projects;
        let Some(name) = projects.iter().find(|p| p.id == id).map(|p| &p.name) else {
            return;
        };
        self.threads.renaming = Some(Renaming {
            project: id,
            text: super::chosen(name.clone()),
        });
        tx.focus("project-edit", false);
    }

    pub(super) fn commit_project(&mut self) {
        let Some(edit) = self.threads.renaming.take() else {
            return;
        };
        let name = edit.text.text.trim().to_owned();
        let projects = &mut self.data.overview.projects;
        let Some(project) = projects.iter_mut().find(|p| p.id == edit.project) else {
            return;
        };
        if name.is_empty() || name == project.name {
            return;
        }
        let before = project.clone();
        // The row shows the new name at once. A refusal reads the old one back.
        project.name.clone_from(&name);
        self.thread_task(move |s| {
            let root = before.roots.first().map_or("", String::as_str);
            s.edit_project(&before, &name, root)?;
            Ok(Reply::Done)
        });
    }

    /// A blank thread outside every project.
    pub(crate) fn new_scratch(&mut self, move_draft: bool, tx: &mut Tx) {
        let Some(store) = &self.store else { return };
        let made = store.scratch().and_then(|id| Ok((id, store.snapshot()?)));
        match made {
            Ok((id, now)) => {
                self.data.overview.projects = now.projects;
                self.start_in(id, move_draft, tx);
            }
            Err(error) => self.note = Some(error.to_string()),
        }
    }
}
