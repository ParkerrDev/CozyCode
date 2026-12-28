use crate::{
    Action, Panel, Studio, Thread,
    controls::{CAPTION, Icon, LABEL, brand, button, scroll, small},
    frame::{Frame, HEIGHT},
};
use omarchycode::extensions::Place;
use rune::{Align, El, Side, col, el, row, text};

/// Wide enough for a thread's title on one line.
pub const WIDTH: f32 = 360.;
/// How far it can be dragged.
pub const WIDTHS: (f32, f32) = (210., 520.);
/// Folds the threads without a project. No project has this number.
pub const CHATS: i64 = 0;
const PROJECTS: usize = 256;
pub const FOLDS: usize = PROJECTS + 1;

/// Only headings drawn in this view participate in Collapse all.
#[derive(Clone, Default)]
pub struct Groups {
    projects: Vec<i64>,
    others: bool,
    pub devices: Vec<String>,
    pub shelves: Vec<crate::threads::Shelf>,
}

impl Groups {
    fn button(self, app: &Studio) -> Option<El> {
        if self.projects.is_empty()
            && !self.others
            && self.devices.is_empty()
            && self.shelves.is_empty()
        {
            return None;
        }
        let open = self.projects.iter().any(|id| !app.collapsed.contains(id))
            || (self.others && app.threads.others)
            || self
                .devices
                .iter()
                .any(|id| !app.threads.folded.contains(id))
            || self
                .shelves
                .iter()
                .any(|id| app.threads.shelves.contains(id));
        let (key, label, icon) = if open {
            ("collapse-all", "Collapse all", Icon::Up)
        } else {
            ("expand-all", "Expand all", Icon::Down)
        };
        Some(small(
            key,
            label,
            icon,
            app.data.colors,
            Action::FoldAll(Box::new(self), open),
        ))
    }
}

impl Studio {
    /// Reserve the traffic lights, wordmark and sidebar toggle even at the
    /// smallest drag width and the largest custom sidebar padding.
    pub fn rail_width(&self, frame: Frame) -> f32 {
        self.splits
            .rail()
            .max(5. + self.live.size("sidebar_padding") * 2. + frame.leading + 178.)
    }

    fn sidebar_header(&self, frame: Frame, width: f32) -> El {
        let c = self.data.colors;
        let animate = self.pictures.animate_icons.get();
        let room = width - 5. - self.live.size("sidebar_padding") * 2. - frame.leading;
        let logo = brand(c.text, c.dark(), animate);
        let version = text(concat!(
            "v",
            env!("CARGO_PKG_VERSION"),
            " · #",
            env!("COZYCODE_BUILD")
        ))
        .key("desktop-build")
        .label_static(concat!(
            "CozyCode ",
            env!("CARGO_PKG_VERSION"),
            " build ",
            env!("COZYCODE_BUILD")
        ))
        .font(rune::TextStyle::new(11., 400.).lh(14.))
        .color(c.muted);
        let identity = if room >= 298. {
            row().center_y().gap(9.).child(logo).child(version)
        } else {
            col().pt(3.).child(logo).child(version)
        };
        frame
            .band(row())
            .key("rail-title")
            .h(HEIGHT)
            .gap(9.)
            .center_y()
            .pl(6. + frame.leading)
            .pr(6.)
            .child(identity)
            .child(el().grow(1.))
            .child(small(
                "sidebar",
                "Hide sidebar",
                Icon::Sidebar,
                c,
                Action::ToggleSidebar,
            ))
    }

    pub(crate) fn can_inspect_thread(&self) -> bool {
        !self.is_away(&self.active) && !self.active.organizing()
    }

    pub fn sidebar(&self, frame: Frame, width: f32) -> El {
        let c = self.data.colors;
        let search = || {
            row()
                .center_y()
                .gap(4.)
                .child(self.thread_search_box().grow(1.).min_w(0.).shrink())
                .child(small(
                    "scratch",
                    "New thread without a project",
                    Icon::Chat,
                    c,
                    Action::Thread(crate::threads::Input::Scratch),
                ))
                .child(small("new", "New thread", Icon::New, c, Action::New))
        };
        let mut rail = col()
            .key("rail")
            .w(width - 5.)
            .h_full()
            .px(self.live.size("sidebar_padding"))
            .gap(self.live.size("sidebar_gap"))
            .fill(c.side())
            .child(self.sidebar_header(frame, width));
        for part in self.live.order("sidebar") {
            rail = match part {
                "search" => rail.child(search()).child(el().h(6.)),
                "projects" => rail.child(self.projects()),
                "usage" => self.usage_rows(rail),
                "extensions" => rail.children(
                    self.extension_panels(Place::Sidebar)
                        .map(|panels| panels.px(4.).py(6.)),
                ),
                "tools" => rail
                    .child(el().h(1.).fill(c.line.alpha(0.6)))
                    .child(self.tools()),
                _ => rail,
            };
        }
        row()
            .h_full()
            .w(width)
            .child(rail.child(el().h(6.)))
            .child(self.edge(false))
    }

    /// The toolbar at the bottom of the sidebar.
    pub fn tools(&self) -> El {
        let c = self.data.colors;
        let mut tools = row().center_y().gap(self.live.size("tool_gap"));
        for key in self.live.order("tools") {
            if self.extend.hides(key) {
                continue;
            }
            tools = match key {
                "settings" => tools.child(small(
                    "settings",
                    "Settings",
                    Icon::Settings,
                    c,
                    Action::Show(Panel::Settings),
                )),
                "pulls" => tools.child(small(
                    "pulls",
                    "Pull requests",
                    Icon::Pull,
                    c,
                    Action::Show(Panel::Pulls),
                )),
                "issues" => tools.child(small(
                    "issues",
                    "Issues",
                    Icon::Issue,
                    c,
                    Action::Show(Panel::Issues),
                )),
                "usage" => tools.child(small(
                    "providers",
                    "Usage",
                    Icon::Usage,
                    c,
                    Action::Limits(crate::limits::Input::Toggle),
                )),
                "notices" => tools.child(self.bell()),
                "computers" => tools.child(self.computers_status()),
                "extensions" => tools.children(self.extension_buttons(Place::Sidebar)),
                _ => tools,
            };
        }
        let more = Action::More(!self.notices.more);
        let more = small("more", "More", Icon::More, c, more);
        tools
            .child(el().grow(1.))
            .child(more.children(self.talk.fresh().then(|| {
                el().w(6.)
                    .h(6.)
                    .radius(3.)
                    .fill(c.signal)
                    .pin(None, Some(4.), Some(4.), None)
            })))
            .children(self.update_pill())
    }

    /// The pages that are not needed every day, behind one button.
    pub fn tools_menu(&self) -> Option<El> {
        if !self.notices.more || self.panel.is_some_and(|p| self.popup(p)) {
            return None;
        }
        let c = self.data.colors;
        let mut list = col().w_full().padding(5.).gap(1.);
        let organize = Action::Library(crate::library::Input::Draft);
        list = list.child(self.tool_row(
            ("organize", "Organize threads", "organize"),
            Icon::Organize,
            organize,
            false,
        ));
        for (key, title, symbol, panel, id) in [
            (
                "thread-context",
                "Model context",
                Icon::Eye,
                Panel::Insight,
                "context",
            ),
            (
                "talk",
                "Agents' chat",
                Icon::Talk,
                Panel::Talk,
                "agent-chat",
            ),
            (
                "market",
                "Marketplace",
                Icon::Store,
                Panel::Market,
                "market",
            ),
            ("storage", "Storage", Icon::Disk, Panel::Storage, "storage"),
            (
                "help",
                "Keyboard shortcuts",
                Icon::Keyboard,
                Panel::Help,
                "help",
            ),
        ] {
            if panel == Panel::Insight && !self.can_inspect_thread() {
                continue;
            }
            let fresh = panel == Panel::Talk && self.talk.fresh();
            list = list.child(self.tool_row((key, title, id), symbol, Action::Show(panel), fresh));
        }
        Some(
            self.attach(
                c.popover(col().key("more-menu").w(240.))
                    .role("menu")
                    .label("More")
                    .modal_tx(true, |s: &mut Self, _| s.notices.more = false)
                    .child(list),
                "more",
                (Side::Top, Align::Center, 6.),
            ),
        )
    }

    /// One line of that menu: its key, its words and the command it stands for.
    fn tool_row(
        &self,
        (key, title, command): (&str, &'static str, &str),
        symbol: Icon,
        action: Action,
        fresh: bool,
    ) -> El {
        let c = self.data.colors;
        button(key, title, c, action)
            .w_full()
            .h(32.)
            .px(9.)
            .gap(10.)
            .child(symbol.draw(15., c.muted))
            .child(text(title).font(LABEL).color(c.text).grow(1.))
            .children(fresh.then(|| el().w(6.).h(6.).radius(3.).fill(c.signal)))
            .child(text(self.keys.label(command)).font(CAPTION).color(c.muted))
    }

    pub fn fold_project(&mut self, id: i64) {
        if !self.collapsed.remove(&id) && self.collapsed.len() < FOLDS {
            self.collapsed.insert(id);
        }
    }

    pub fn fold_all(&mut self, groups: Groups, collapse: bool) {
        if collapse {
            if !groups.projects.is_empty() {
                self.collapsed = groups.projects.into_iter().collect();
            }
            if !groups.devices.is_empty() {
                self.threads.folded = groups.devices.into_iter().collect();
            }
            for shelf in groups.shelves {
                self.threads.shelves.remove(&shelf);
            }
        } else {
            for id in groups.projects {
                self.collapsed.remove(&id);
            }
            for device in groups.devices {
                self.threads.folded.remove(&device);
            }
            self.threads.shelves.extend(groups.shelves);
        }
        if groups.others {
            self.threads.others = !collapse;
        }
    }

    pub fn projects(&self) -> El {
        if let Some(results) = self.thread_results() {
            return results;
        }
        let c = self.data.colors;
        let recent = self.display.recent;
        let mut groups = Groups::default();
        let mut list = scroll(if recent {
            "recent-list"
        } else {
            "project-list"
        })
        .gap(crate::threads::GAP);
        if recent {
            list = self.recent_rows(list);
            let away = self.data.elsewhere.iter().all(|e| e.threads.is_empty());
            if away && !self.data.overview.threads.iter().any(|t| self.listed(t)) {
                list = list.child(
                    text("New conversations appear here.")
                        .color(c.muted)
                        .font(LABEL)
                        .wrap()
                        .padding(10.),
                );
            }
        } else {
            list = self.grouped_sidebar(list, &mut groups);
        }
        list = self.shelf_rows(list, &mut groups);
        let head = self.order_buttons(recent, groups);
        col()
            .grow(1.)
            .min_h(0.)
            .gap(6.)
            .child(head)
            .child(list)
            .children(self.undo_row())
    }

    fn grouped_sidebar(&self, list: El, groups: &mut Groups) -> El {
        let mut list = self.draft_rows(list);
        let mut others = Vec::new();
        for project in self.ordered_projects().into_iter().take(PROJECTS) {
            let id = project.id;
            if self.loose(id) {
                continue;
            }
            let used = self
                .data
                .overview
                .threads
                .iter()
                .any(|t| t.project == id && self.listed(t));
            if !used && id != self.active.target.project {
                others.push(project);
                continue;
            }
            list = list.child(self.project_row(project, used));
            if used {
                groups.projects.push(id);
                if !self.collapsed.contains(&id) {
                    list = self.grouped(list, id);
                }
            }
        }
        list = self.chats(list, groups);
        groups.others = !others.is_empty();
        list = self.other_projects(list, &others);
        self.away_rows(list, groups)
    }

    /// Threads without a project, together under one heading.
    fn chats(&self, mut list: El, groups: &mut Groups) -> El {
        let c = self.data.colors;
        let threads = self.data.overview.threads.iter();
        let chats: Vec<_> = threads
            .filter(|t| self.loose(t.project) && self.listed(t))
            .take(256)
            .collect();
        if chats.is_empty() {
            return list;
        }
        groups.projects.push(CHATS);
        let folded = self.collapsed.contains(&CHATS);
        let count = chats.len().to_string();
        list = list.child(
            button("chats", format!("Chats, {count}"), c, Action::Fold(CHATS))
                .expanded(!folded)
                .gap(6.)
                .child(crate::controls::turning(!folded, 15., c.text))
                .child(Icon::Chat.draw(16., c.muted))
                .child(text("Chats").font(crate::controls::TITLE).color(c.text))
                .children(folded.then(|| text(count).font(CAPTION).color(c.muted))),
        );
        if !folded {
            for thread in chats {
                list = list.child(self.project_thread(thread));
            }
        }
        list
    }

    /// The projects with nothing to show, behind one heading.
    fn other_projects(&self, mut list: El, others: &[&omarchycode::Project]) -> El {
        if others.is_empty() {
            return list;
        }
        let c = self.data.colors;
        let open = self.threads.others;
        let count = others.len().to_string();
        let act = Action::Thread;
        let mut head = row()
            .key("other-projects-row")
            .hover_group()
            .center_y()
            .child(
                button(
                    "other-projects",
                    format!("Projects without threads, {count}"),
                    c,
                    act(crate::threads::Input::Others),
                )
                .expanded(open)
                .grow(1.)
                .gap(6.)
                .child(crate::controls::turning(open, 15., c.text))
                .child(
                    text("Without threads")
                        .font(CAPTION)
                        .color(c.muted)
                        .grow(1.),
                )
                .child(text(count).font(CAPTION).color(c.muted)),
            );
        if self.empty_projects() > 0 {
            head = head.child(
                small(
                    "remove-empty",
                    "Remove empty projects",
                    Icon::Trash,
                    c,
                    act(crate::threads::Input::AskEmpty),
                )
                .group_opacity(0., 1.),
            );
        }
        list = list.child(head);
        if open {
            for project in others {
                list = list.child(self.project_row(project, false));
            }
        }
        list
    }

    fn grouped(&self, mut list: El, project: i64) -> El {
        let mut by_group = std::collections::BTreeMap::new();
        for thread in self
            .data
            .overview
            .threads
            .iter()
            .filter(|t| t.project == project && self.listed(t))
            .take(256)
        {
            let label = self.data.groups.get(&thread.id).map_or("", String::as_str);
            by_group.entry(label).or_insert_with(Vec::new).push(thread);
        }
        for (label, threads) in by_group {
            if !label.is_empty() {
                list = list.child(
                    text(label.to_owned())
                        .key(format!(
                            "group-{project}-{}",
                            label.replace('%', "%25").replace('/', "%2F")
                        ))
                        .font(CAPTION)
                        .color(self.data.colors.muted)
                        .px(12.)
                        .py(6.),
                );
            }
            for thread in threads {
                list = list.child(self.project_thread(thread));
            }
        }
        list
    }

    fn order_buttons(&self, recent: bool, groups: Groups) -> El {
        let c = self.data.colors;
        let mut head = row().center_y().gap(2.);
        for (key, label, on) in [
            ("project-order", "Projects", !recent),
            ("recent-order", "Recent", recent),
        ] {
            let choice = crate::settings::Display {
                recent: key == "recent-order",
                ..self.display
            };
            head = head.child(
                button(key, label, c, Action::Display(choice))
                    .h(27.)
                    .px(7.)
                    .fill(if on {
                        c.text.alpha(0.07)
                    } else {
                        c.text.alpha(0.)
                    })
                    .child(
                        text(label)
                            .font(CAPTION)
                            .color(if on { c.text } else { c.muted }),
                    ),
            );
        }
        head.child(el().grow(1.))
            .children(groups.button(self))
            .child(small(
                "project",
                "New project",
                Icon::Add,
                c,
                Action::Show(Panel::Project),
            ))
    }

    pub fn display_title<'a>(&self, t: &'a Thread) -> &'a str {
        if t.title == "New thread"
            && self
                .panes()
                .chain(&self.drafts)
                .any(|p| p.target.thread == Some(t.id) && p.organizing())
        {
            "Organize threads"
        } else if t.title == "New thread" && t.parent.is_some() {
            "Side chat"
        } else {
            &t.title
        }
    }

    pub fn thread_detail(&self, t: &Thread) -> String {
        let defaults = self.selector.defaults.get(&t.provider);
        let model = t
            .model
            .as_ref()
            .or_else(|| defaults.map(|p| &p.0).filter(|s| !s.is_empty()));
        let effort = t
            .effort
            .as_ref()
            .or_else(|| defaults.map(|p| &p.1).filter(|s| !s.is_empty()));
        match (model, effort) {
            (Some(m), Some(e)) => format!(
                "{} · {}",
                self.short_model(&t.provider, m),
                crate::picker::effort_label(e)
            ),
            (Some(m), None) => self.model_name(&t.provider, m),
            _ => format!("{} default", t.provider),
        }
    }
}
