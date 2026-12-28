use super::{CAPTION, Icon, Input, LABEL, Proposal, Studio, TITLE, act, button, primary, scroll};
use crate::threads::art::Thumbnail;
use crate::{controls::small, identity::project_initials, theme::Colors};
use rune::{El, col, el, row, text};
use std::collections::{BTreeMap, BTreeSet};

const PAGE: usize = 24;

#[derive(Clone, Copy)]
pub enum Selection {
    Thread(i64),
    Project(i64),
    All,
    Page(usize),
}

#[derive(Default)]
pub(super) struct Review {
    plan: Vec<Proposal>,
    chosen: BTreeSet<i64>,
    icons: BTreeMap<String, Thumbnail>,
    page: usize,
}

impl Review {
    pub(super) fn new(
        mut plan: Vec<Proposal>,
        icons: BTreeMap<String, Vec<u8>>,
        studio: &Studio,
    ) -> Self {
        let icons = icons
            .into_iter()
            .filter_map(|(path, bytes)| Some((path, studio.threads.marks.thumbnail(bytes)?)))
            .collect();
        plan.sort_by_key(|p| p.project);
        let chosen = plan.iter().map(|p| p.id).collect();
        Self {
            plan,
            chosen,
            icons,
            page: 0,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.plan.is_empty()
    }

    pub(super) fn selected(&self) -> Vec<Proposal> {
        self.plan
            .iter()
            .filter(|p| self.chosen.contains(&p.id))
            .cloned()
            .collect()
    }

    fn project_rows(&self, project: i64) -> &[Proposal] {
        let start = self.plan.partition_point(|p| p.project < project);
        let end = self.plan.partition_point(|p| p.project <= project);
        self.plan.get(start..end).unwrap_or_default()
    }

    pub(super) fn select(&mut self, choice: Selection) {
        let rows = match choice {
            Selection::Thread(id) => {
                if self.plan.iter().any(|p| p.id == id) && !self.chosen.remove(&id) {
                    self.chosen.insert(id);
                }
                return;
            }
            Selection::Page(n) => {
                if n < self.plan.len().div_ceil(PAGE) {
                    self.page = n;
                }
                return;
            }
            Selection::All => self.plan.as_slice(),
            Selection::Project(id) => self.project_rows(id),
        };
        let ids: Vec<_> = rows.iter().map(|p| p.id).collect();
        if ids.iter().all(|id| self.chosen.contains(id)) {
            for id in ids {
                self.chosen.remove(&id);
            }
        } else {
            self.chosen.extend(ids);
        }
    }

    fn project_header(&self, studio: &Studio, project: i64) -> El {
        let c = studio.data.colors;
        let name = studio
            .data
            .overview
            .projects
            .iter()
            .find(|p| p.id == project)
            .map_or_else(|| format!("Project {project}"), |p| p.name.clone());
        let rows = self.project_rows(project);
        let n = rows.iter().filter(|p| self.chosen.contains(&p.id)).count();
        let count = rows.len();
        let label = if n == count { "Deselect" } else { "Select" };
        button(
            format!("sort-project-{project}"),
            format!("{label} all in {name}, {n} of {count} selected"),
            c,
            act(Input::Select(Selection::Project(project))),
        )
        .w_full()
        .h(40.)
        .child(studio.project_mark(project, 21.))
        .child(
            text(name)
                .font(TITLE)
                .color(c.text)
                .grow(1.)
                .shrink()
                .min_w(0.)
                .truncate(),
        )
        .child(text(format!("{n} of {count}")).font(CAPTION).color(c.muted))
        .child(text(label).font(CAPTION).color(c.signal))
    }

    fn labels(p: &Proposal) -> (String, String) {
        let before = if p.previous.is_empty() {
            p.before.clone()
        } else {
            format!("{}  /  {}", p.previous, p.before)
        };
        let after = format!("{}  /  {}", p.group, p.title);
        let after = match &p.placement {
            Some(place) if place.needs_clone() => format!(
                "Clone {} and move  /  {after}",
                place.repo.as_ref().unwrap_or(&place.name)
            ),
            Some(place) if place.id == 0 => format!("Add {} and move  /  {after}", place.name),
            Some(place) if place.id != p.project && place.before != place.name => format!(
                "Move to {} (renamed from {})  /  {after}",
                place.name, place.before
            ),
            Some(place) if place.id != p.project => format!("Move to {}  /  {after}", place.name),
            Some(place) if place.before != place.name => {
                format!("Rename project to {}  /  {after}", place.name)
            }
            _ => after,
        };
        let after = if p.after_turn() {
            format!("After this turn  /  {after}")
        } else {
            after
        };
        (before, after)
    }

    fn destination(&self, p: &Proposal, studio: &Studio) -> El {
        let Some(place) = &p.placement else {
            return studio
                .thread_mark(p.id, 18.)
                .unwrap_or_else(|| studio.project_mark(p.project, 18.));
        };
        let Some(path) = place.new_folder() else {
            return studio.project_mark(place.id, 18.);
        };
        let c = studio.data.colors;
        self.icons
            .get(path)
            .and_then(|icon| icon.pixels(c.dark()))
            .map_or_else(
                || project_initials(&place.name, 18., c),
                |pixels| studio.mark_view(pixels, 18.),
            )
    }

    fn change(&self, p: &Proposal, studio: &Studio) -> El {
        let c = studio.data.colors;
        let chosen = self.chosen.contains(&p.id);
        let (verb, tone) = if chosen {
            ("Skip", c.text)
        } else {
            ("Include", c.muted)
        };
        let (before, after) = Self::labels(p);
        let mut help = format!("{before}\n{after}");
        if let Some(path) = p.placement.as_ref().and_then(|v| v.new_folder()) {
            help.push('\n');
            help.push_str(path);
        }
        let mut check = el()
            .w(17.)
            .h(17.)
            .radius(c.soft(5.))
            .border(1., c.muted)
            .center();
        if chosen {
            check = check
                .fill(c.accent)
                .border(1., c.accent)
                .child(Icon::Check.draw(14., c.ink()));
        }
        button(
            format!("sort-thread-{}", p.id),
            format!("{verb} change from {before} to {after}"),
            c,
            act(Input::Select(Selection::Thread(p.id))),
        )
        .w_full()
        .gap(13.)
        .h(58.)
        .px(11.)
        .help(help)
        .child(check)
        .child(
            self.destination(p, studio)
                .key(format!("sort-icon-{}", p.id)),
        )
        .child(
            col()
                .grow(1.)
                .min_w(0.)
                .shrink()
                .gap(4.)
                .child(text(before).font(CAPTION).color(c.muted).truncate())
                .child(text(after).font(LABEL).color(tone).truncate()),
        )
    }

    fn pages(&self, c: Colors) -> El {
        let pages = self.plan.len().div_ceil(PAGE);
        let previous = self.page.saturating_sub(1);
        let next = self.page.saturating_add(1);
        row()
            .center_y()
            .gap(4.)
            .child(
                small(
                    "sort-back",
                    "Previous page",
                    Icon::Back,
                    c,
                    act(Input::Select(Selection::Page(previous))),
                )
                .disabled(self.page == 0),
            )
            .child(
                text(format!("{next} / {pages}"))
                    .font(CAPTION)
                    .color(c.muted),
            )
            .child(
                small(
                    "sort-next",
                    "Next page",
                    Icon::Forward,
                    c,
                    act(Input::Select(Selection::Page(next))),
                )
                .disabled(next >= pages),
            )
    }

    fn rows(&self, studio: &Studio) -> El {
        let c = studio.data.colors;
        let mut list = scroll(format!("organize-list-{}", self.page)).gap(2.);
        let mut previous = None;
        for p in self
            .plan
            .iter()
            .skip(self.page.saturating_mul(PAGE))
            .take(PAGE)
        {
            if previous != Some(p.project) {
                if previous.is_some() {
                    list = list.child(el().w_full().h(1.).fill(c.line));
                }
                list = list.child(self.project_header(studio, p.project));
                previous = Some(p.project);
            }
            list = list.child(self.change(p, studio));
        }
        list
    }

    pub(super) fn view(&self, studio: &Studio, busy: bool) -> El {
        let c = studio.data.colors;
        let total = self.plan.len();
        let n = self.chosen.len();
        let action = if n == total {
            "Deselect all"
        } else {
            "Select all"
        };
        let mut header = row()
            .w_full()
            .center_y()
            .gap(8.)
            .flex_wrap()
            .child(
                text(format!("{n} of {total} selected"))
                    .font(TITLE)
                    .color(c.text),
            )
            .child(
                button("sort-all", action, c, act(Input::Select(Selection::All)))
                    .child(text(action).font(LABEL).color(c.muted)),
            )
            .child(el().grow(1.));
        if total > PAGE {
            header = header.child(self.pages(c));
        }
        let title = if busy { "Applying…" } else { "Apply changes" };
        let footer = row()
            .w_full()
            .center_y()
            .gap(12.)
            .flex_wrap()
            .child(
                text("Moves change working folders. Renames affect the whole project. Undo keeps cloned files.")
                    .color(c.muted)
                    .font(LABEL)
                    .grow(1.)
                    .min_w(0.)
                    .wrap(),
            )
            .child(primary("sort-apply", title, c, act(Input::Apply)).disabled(busy || n == 0));
        col()
            .grow(1.)
            .min_h(0.)
            .gap(12.)
            .w_full()
            .child(header)
            .child(el().w_full().h(1.).fill(c.line))
            .child(self.rows(studio))
            .child(el().w_full().h(1.).fill(c.line))
            .child(footer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Panel,
        check::{click, open},
        library::Reply,
    };

    #[test]
    fn review_distinguishes_a_clone_from_adding_a_local_checkout() -> anyhow::Result<()> {
        let mut row = serde_json::json!({
            "id": 7, "project": 2, "before":"Build it", "previous":"",
            "title":"Bird viewer", "group":"Design",
            "placement":{"id":0, "before":"Bird","name":"Bird","repo":"team/Bird","roots":["/home/dev/Bird"]}
        });
        let remote = serde_json::from_value::<Proposal>(row.clone())?;
        assert!(
            Review::labels(&remote)
                .1
                .starts_with("Clone team/Bird and move")
        );
        if let Some(place) = row
            .get_mut("placement")
            .and_then(serde_json::Value::as_object_mut)
        {
            place.insert("identity".into(), "inode 1234".into());
        }
        let local = serde_json::from_value::<Proposal>(row)?;
        assert!(Review::labels(&local).1.starts_with("Add Bird and move"));
        Ok(())
    }

    #[test]
    fn selection_spans_pages_and_a_project_toggle_includes_its_offscreen_threads()
    -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let mut rt = open(&dir, (560., 480.))?;
        let plan = (1..=4096)
            .map(|id| Proposal {
                placement: None,
                context: omarchycode::organize::Context::default(),
                id,
                project: if id <= 25 { 1 } else { 2 },
                before: "New thread".into(),
                previous: String::new(),
                title: format!("Task {id}"),
                group: "Review".into(),
            })
            .collect();
        rt.update(|s, tx| {
            s.show(Panel::Organize, tx);
            s.library_reply(Ok(Reply::preview(plan)));
            tx.settle();
        });
        rt.frame(0.);
        assert!(rt.find("sort-icon-1").is_some());
        assert!(rt.find("sort-thread-25").is_none());
        click(&mut rt, "sort-all")?;
        assert!(rt.state.library_ui.preview.chosen.is_empty());
        click(&mut rt, "sort-project-1")?;
        assert_eq!(rt.state.library_ui.preview.chosen.len(), 25);
        click(&mut rt, "sort-next")?;
        assert!(rt.find("sort-thread-1").is_none());
        click(&mut rt, "sort-thread-25")?;
        click(&mut rt, "sort-thread-26")?;
        click(&mut rt, "sort-back")?;
        click(&mut rt, "sort-thread-1")?;
        let chosen = &rt.state.library_ui.preview.chosen;
        assert_eq!(chosen.len(), 24);
        assert!(!chosen.contains(&1) && !chosen.contains(&25) && chosen.contains(&26));
        Ok(())
    }
}
