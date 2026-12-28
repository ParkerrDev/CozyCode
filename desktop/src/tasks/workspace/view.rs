use super::{Input, Menu, Studio, editor::Editor};
use crate::{
    Action, Pane, Panel,
    controls::{CAPTION, Icon, LABEL, button, small, turning},
    storage::grouped,
};
use omarchycode::checkout::Relative;
use rune::{El, ScrollSpec, col, el, row, text};

pub(super) fn action(input: Input) -> Action {
    Action::Task(super::super::Input::Workspace(input))
}

fn is_previous(agent: &Relative) -> bool {
    !agent.parent
        && matches!(
            agent.status.as_str(),
            "completed"
                | "failed"
                | "error"
                | "cancelled"
                | "canceled"
                | "interrupted"
                | "idle"
                | "stopped"
        )
}

impl Studio {
    pub(in crate::tasks) fn workspace_card(&self, pane: &Pane, thread: i64, room: f32) -> El {
        let c = self.data.colors;
        let folded = self.display.checkout_folded;
        let name = self.runs_on(pane).0;
        let label = if folded {
            "Show workspace details"
        } else {
            "Hide workspace details"
        };
        let head = self
            .workspace_line(
                "workspace-toggle",
                name,
                Icon::Server,
                Some(action(Input::Fold)),
            )
            .label(format!("{label}, {name}"))
            .help(label)
            .grow(1.)
            .min_w(0.)
            .checked(!folded)
            .child(if folded { Icon::Down } else { Icon::Up }.draw(14., c.muted));
        let mut card = c
            .frost(col())
            .key("workspace-card")
            .role("region")
            .label("Workspace")
            .w_full()
            .padding(6.)
            .radius(c.round(16.))
            .border(1., c.text.alpha(if c.dark() { 0.07 } else { 0.1 }))
            .child(row().center_y().child(head).child(small(
                "workspace-tree",
                "Branches and history",
                Icon::Panel,
                c,
                Action::Show(Panel::Tree),
            )));
        if !folded {
            let mut body = col()
                .key(format!("workspace-body-{thread}"))
                .w_full()
                .scroll(ScrollSpec::default())
                .max_h((room - 46.).max(32.));
            body = if self.is_away(pane) {
                body.child(self.workspace_line(
                    "workspace-remote",
                    self.project_name(pane.target.project),
                    Icon::Folder,
                    None,
                ))
            } else {
                self.checkout_rows(body, thread)
            };
            body = self.workspace_usage(body, thread, !self.is_away(pane));
            card = card.child(self.lineage(body, thread));
        }
        card
    }

    pub(super) fn workspace_line(
        &self,
        key: &str,
        words: &str,
        icon: Icon,
        action: Option<Action>,
    ) -> El {
        let c = self.data.colors;
        let ink = if action.is_some() { c.text } else { c.muted };
        let line = match action {
            Some(a) => button(key, words, c, a),
            None => row().key(key).h(32.).center_y().px(9.),
        };
        line.gap(10.)
            .shrink_by(0.)
            .child(icon.draw(16., c.muted))
            .child(
                text(words.to_owned())
                    .font(LABEL)
                    .color(ink)
                    .grow(1.)
                    .min_w(0.)
                    .shrink()
                    .truncate(),
            )
    }

    pub(super) fn workspace_rule(&self) -> El {
        row()
            .h(15.)
            .shrink_by(0.)
            .center_y()
            .child(el().h(1.).grow(1.).fill(self.data.colors.line.alpha(0.52)))
    }

    fn checkout_rows(&self, list: El, thread: i64) -> El {
        let folders = Some(Action::Show(Panel::Folder));
        let Some(path) = self.card_path() else {
            return list.child(self.workspace_line(
                "workspace-folder",
                "Choose a folder",
                Icon::Folder,
                folders,
            ));
        };
        let place = self.workspace_place();
        let label = if place.is_some_and(|p| p.worktree) {
            "Git worktree"
        } else if place.is_some() {
            "Local checkout"
        } else {
            "Local folder"
        };
        let list = if self.working_folder().is_none() {
            self.checkout_roots(list, thread, path, label)
        } else {
            list.child(
                self.workspace_line("workspace-folder", label, Icon::Folder, folders)
                    .help(path.to_owned()),
            )
        };
        let list = self.open_in_rows(list, thread, path);
        let list = self.script_rows(list);
        match place {
            Some(place) => self.git_rows(list, thread, &place.branch),
            None => list,
        }
    }

    fn checkout_roots(&self, list: El, thread: i64, path: &str, label: &str) -> El {
        let c = self.data.colors;
        let open = self.tasks.workspace.menu == Some((thread, Menu::Roots));
        let name = path.rsplit('/').next().unwrap_or(path);
        let mut list = list.child(
            self.workspace_line(
                "workspace-folder",
                &format!("{label} · {name}"),
                Icon::Folder,
                Some(action(Input::Menu(Menu::Roots))),
            )
            .help(path.to_owned())
            .checked(open)
            .child(if open { Icon::Up } else { Icon::Down }.draw(14., c.muted)),
        );
        if open && let Some(project) = self.project() {
            for (i, root) in project.roots.iter().enumerate().take(32) {
                let name = root.rsplit('/').next().unwrap_or(root);
                let icon = if root == path {
                    Icon::Check
                } else {
                    Icon::Folder
                };
                list = list.child(
                    self.workspace_line(
                        &format!("workspace-root-{i}"),
                        name,
                        icon,
                        Some(action(Input::Root(i))),
                    )
                    .help(root.clone()),
                );
            }
        }
        list
    }

    fn editor_line(&self, editor: Editor, key: &str) -> El {
        let c = self.data.colors;
        button(key, editor.label(), c, action(Input::Editor(editor)))
            .gap(10.)
            .shrink_by(0.)
            .child(editor.mark(c.text))
            .child(text(editor.label()).font(LABEL).color(c.text).truncate())
    }

    fn open_in_rows(&self, list: El, thread: i64, path: &str) -> El {
        let c = self.data.colors;
        let open = self.tasks.workspace.menu == Some((thread, Menu::Files));
        let editors = self
            .current_summary()
            .map_or(&[][..], |s| s.editors.as_slice());
        let files = |key| {
            self.workspace_line(
                key,
                if cfg!(target_os = "macos") {
                    "Open in Finder"
                } else {
                    "Open in Files"
                },
                Icon::OpenFolder,
                Some(action(Input::OpenFiles)),
            )
        };
        let primary = match editors.first() {
            Some(editor) => self.editor_line(*editor, "workspace-files"),
            None => files("workspace-files"),
        };
        let menu = small(
            "workspace-open-in",
            "Open in…",
            if open { Icon::Up } else { Icon::Down },
            c,
            action(Input::Menu(Menu::Files)),
        )
        .checked(open);
        let mut list = list.child(
            row()
                .center_y()
                .shrink_by(0.)
                .child(primary.grow(1.).min_w(0.).help(path.to_owned()))
                .child(menu),
        );
        if !open {
            return list;
        }
        for editor in editors.iter().skip(1).take(1) {
            list = list.child(self.editor_line(*editor, "workspace-other-editor"));
        }
        if !editors.is_empty() {
            list = list.child(files("workspace-file-manager"));
        }
        list.child(self.workspace_line(
            "workspace-shell",
            "Open in terminal",
            Icon::Terminal,
            Some(action(Input::Terminal)),
        ))
        .child(self.workspace_line(
            "workspace-t3",
            "Open in T3 Code",
            Icon::Out,
            Some(action(Input::T3)),
        ))
    }

    fn git_rows(&self, list: El, thread: i64, branch: &str) -> El {
        let c = self.data.colors;
        let open = self.tasks.workspace.menu == Some((thread, Menu::Branch));
        let mut list = list.child(self.workspace_rule()).child(
            self.workspace_line(
                "workspace-branch",
                branch,
                Icon::Git,
                Some(action(Input::Menu(Menu::Branch))),
            )
            .checked(open)
            .help(branch.to_owned())
            .child(if open { Icon::Up } else { Icon::Down }.draw(14., c.muted)),
        );
        if open {
            list = list
                .child(self.workspace_line(
                    "workspace-copy",
                    "Copy branch name",
                    Icon::Copy,
                    Some(action(Input::CopyBranch)),
                ))
                .child(self.workspace_line(
                    "workspace-worktree",
                    "Create worktree…",
                    Icon::Git,
                    Some(action(Input::Review)),
                ))
                .child(self.workspace_line(
                    "workspace-github",
                    "GitHub",
                    Icon::Pull,
                    Some(Action::Show(Panel::Github)),
                ));
        }
        self.commit_rows(list, thread).child(self.changes_line())
    }

    fn commit_rows(&self, list: El, thread: i64) -> El {
        let c = self.data.colors;
        let open = self.tasks.workspace.menu == Some((thread, Menu::Commit));
        let list = list.child(
            self.workspace_line(
                "workspace-commit",
                "Commit",
                Icon::Commit,
                Some(action(Input::Menu(Menu::Commit))),
            )
            .checked(open)
            .child(if open { Icon::Up } else { Icon::Down }.draw(14., c.muted)),
        );
        if !open {
            return list;
        }
        list.child(
            self.workspace_line(
                "workspace-stage",
                "Stage changes…",
                Icon::Add,
                Some(action(Input::Stage)),
            )
            .help("Choose changes in the terminal"),
        )
        .child(
            self.workspace_line(
                "workspace-commit-staged",
                "Commit staged changes…",
                Icon::Commit,
                Some(action(Input::Commit)),
            )
            .help("Write a commit message in your Git editor"),
        )
    }

    fn changes_line(&self) -> El {
        let c = self.data.colors;
        let Some(diff) = self.current_summary().and_then(|s| s.comparison.as_ref()) else {
            return self
                .workspace_line(
                    "workspace-changes",
                    "Changes",
                    Icon::FileDiff,
                    Some(action(Input::Review)),
                )
                .help("Review changes in this checkout");
        };
        let added = format!("+{}", grouped(diff.lines.added));
        let removed = format!("-{}", grouped(diff.lines.removed));
        let base = format!("vs {}", diff.base);
        let label = format!("Changes {base}, {added} {removed}");
        let ink = |n, color| if n == 0 { c.muted } else { color };
        button("workspace-changes", label.clone(), c, action(Input::Review))
            .help(label)
            .gap(6.)
            .shrink_by(0.)
            .child(Icon::FileDiff.draw(16., c.muted).mr(4.))
            .child(text("Changes").font(LABEL).color(c.text).shrink_by(0.))
            .child(
                text(base)
                    .font(LABEL)
                    .color(c.muted)
                    .grow(1.)
                    .min_w(0.)
                    .shrink()
                    .truncate(),
            )
            .child(
                text(added)
                    .font(CAPTION.mono())
                    .shrink_by(0.)
                    .color(ink(diff.lines.added, crate::threads::Tone::Success.ink(c))),
            )
            .child(
                text(removed)
                    .font(CAPTION.mono())
                    .shrink_by(0.)
                    .color(ink(diff.lines.removed, c.error)),
            )
    }

    fn live_agents(&self, mut list: El, thread: i64) -> El {
        let Some(job) = self.jobs.get(&thread) else {
            return list;
        };
        for call in job.live.calls().rev().take(1024).filter(|tool| {
            tool.state == omarchycode::ToolState::Running
                && matches!(
                    tool.name.as_str(),
                    "Agent" | "Task" | "task" | "Subagent" | "spawn_agent"
                )
        }) {
            let title = if call.detail.is_empty() {
                &call.name
            } else {
                &call.detail
            };
            list = list.child(
                self.workspace_line(
                    &format!("workspace-live-{}", call.number),
                    title,
                    Icon::Agent,
                    None,
                )
                .child(crate::controls::spinning(14., self.data.colors.signal)),
            );
        }
        list
    }

    fn lineage(&self, list: El, thread: i64) -> El {
        let c = self.data.colors;
        let family = self
            .data
            .histories
            .get(&thread)
            .map_or(&[][..], |h| h.family.as_slice());
        if family.is_empty() {
            return self.live_agents(list, thread);
        }
        let list = list.child(self.workspace_rule()).child(
            row()
                .h(24.)
                .pl(9.)
                .center_y()
                .child(text("Lineage").font(CAPTION).color(c.muted)),
        );
        let mut list = self.live_agents(list, thread);
        let previous = family.iter().filter(|a| is_previous(a)).count();
        for (i, agent) in family.iter().enumerate().filter(|(_, a)| !is_previous(a)) {
            list = list.child(self.relative_row(i, agent));
        }
        if previous > 0 {
            let open = self.tasks.workspace.previous == Some(thread);
            list = list.child(
                self.workspace_line(
                    "workspace-previous",
                    "Previous agents",
                    Icon::Agent,
                    Some(action(Input::Previous)),
                )
                .label(format!("Previous agents, {previous}"))
                .checked(open)
                .child(text(previous.to_string()).font(CAPTION).color(c.muted))
                .child(turning(open, 14., c.muted)),
            );
            if open {
                for (i, agent) in family.iter().enumerate().filter(|(_, a)| is_previous(a)) {
                    list = list.child(self.relative_row(i, agent));
                }
            }
        }
        list
    }

    fn relative_row(&self, index: usize, agent: &Relative) -> El {
        let c = self.data.colors;
        let label = if agent.parent {
            "Parent"
        } else {
            &agent.status
        };
        let icon = if agent.parent {
            Icon::Branch
        } else {
            Icon::Agent
        };
        let key = format!("workspace-agent-{index}");
        self.workspace_line(
            &key,
            &agent.title,
            icon,
            agent
                .target
                .map(Action::Select)
                .or_else(|| agent.prompt.map(|id| action(Input::Turn(id)))),
        )
        .help(format!("{} · {}", agent.title, agent.status))
        .child(
            text(label.to_owned())
                .font(CAPTION)
                .color(c.muted)
                .max_w(75.)
                .truncate(),
        )
    }
}
