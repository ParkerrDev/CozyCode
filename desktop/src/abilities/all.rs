//! User-level MCP registrations across all supported clients and accounts.
use super::{
    Action, CAPTION, El, Icon, Input, LABEL, Line, SHOWN, Studio, outline, row, section, text,
};
use crate::controls::{primary, small};
use omarchycode::abilities::{ServerGroup, ServerLibrary};
use rune::col;

#[derive(Default)]
pub(super) struct State {
    pub(super) active: bool,
    pub(super) review: Option<String>,
    revision: u64,
    library: Option<ServerLibrary>,
}

impl State {
    pub(super) fn reset(&mut self) {
        self.revision = self.revision.saturating_add(1);
        self.active = false;
        self.library = None;
        self.review = None;
    }
}

impl Studio {
    pub(crate) fn show_all_servers(&mut self) {
        self.abilities.cancel_removal();
        self.abilities.all.active = true;
        let revision = self.abilities.all.revision;
        let profiles = self.data.profiles.clone();
        self.ask_still(
            move |_| {
                Ok(if cfg!(test) {
                    ServerLibrary::default()
                } else {
                    ServerLibrary::scan(&profiles)
                })
            },
            move |s, result, _| {
                if s.abilities.all.revision == revision {
                    s.abilities.all.library = s.got(result);
                }
            },
        );
    }

    pub(super) fn delete_all_servers(&mut self) {
        let state = &mut self.abilities.all;
        let Some(name) = state.review.take() else {
            return;
        };
        let Some(group) = state
            .library
            .take()
            .and_then(|mut lib| lib.groups.remove(&name))
        else {
            return;
        };
        self.ask_still(
            move |_| group.remove(),
            move |s, result, tx| {
                if s.got(result).is_some() {
                    s.note = Some(format!("Removed {name} from local agents"));
                }
                s.reload_catalogs(tx);
            },
        );
    }

    pub(super) fn all_servers_page(&self, mut list: El) -> El {
        let c = self.data.colors;
        let state = &self.abilities.all;
        let Some(lib) = &state.library else {
            return list.child(
                text("Reading local servers…")
                    .font(LABEL)
                    .color(c.muted)
                    .px(16.),
            );
        };
        if !lib.skipped.is_empty() {
            let names = lib.skipped.iter().cloned().collect::<Vec<_>>().join(", ");
            list = list.child(
                text(format!(
                    "Could not read {names}. Those settings will stay unchanged."
                ))
                .font(CAPTION)
                .color(c.muted)
                .wrap()
                .px(16.),
            );
        }
        let query = self.field.text.trim().to_lowercase();
        let mut rows = Vec::new();
        for (name, group) in &lib.groups {
            let matches = std::iter::once(name)
                .chain(&group.agents)
                .chain(&group.programs)
                .chain(&group.origins)
                .any(|s| s.to_lowercase().contains(&query));
            let synced = group.synced && "agent sync".contains(&query);
            if (matches || synced || group.origin().to_lowercase().contains(&query))
                && rows.len() < SHOWN
            {
                rows.push(self.server_group(name, group));
            }
        }
        list = list.child(self.server_search());
        if rows.is_empty() {
            return list.child(
                text("No matching MCP servers")
                    .font(LABEL)
                    .color(c.muted)
                    .px(16.),
            );
        }
        list.child(section(c, "All agents", rows))
    }

    fn server_search(&self) -> El {
        let c = self.data.colors;
        let provider = self.abilities_provider();
        row()
            .h(34.)
            .center_y()
            .gap(8.)
            .child(self.finder("Search servers and agents"))
            .children((!provider.is_empty()).then(|| {
                outline(
                    "server-overrides",
                    "Overrides",
                    c,
                    Action::Abilities(Input::Show(provider)),
                )
            }))
            .child(small(
                "reload-tools",
                "Reload skills and MCP tools",
                Icon::Refresh,
                c,
                Action::Abilities(Input::Reload),
            ))
    }

    fn server_group(&self, name: &str, group: &ServerGroup) -> El {
        let c = self.data.colors;
        let agents = group.agents.iter().cloned().collect::<Vec<_>>();
        let runs = group
            .programs
            .iter()
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        let runs = match agents.len() {
            0 => runs,
            1 | 2 => format!("{runs} · {}", agents.join(", ")),
            count => format!("{runs} · {count} agents"),
        };
        if !group.bundled() && self.abilities.all.review.as_deref() == Some(name) {
            return self.review_server_group(name, &agents.join(", "), &runs);
        }
        let remove = (!group.bundled()).then(|| {
            small(
                format!("remove-all-{name}"),
                "Remove from all agents",
                Icon::Trash,
                c,
                Action::Abilities(Input::ReviewAll(Some(name.to_owned()))),
            )
        });
        Line::new(&format!("all-{name}"), name, &runs).show(
            c,
            row()
                .gap(8.)
                .center_y()
                .child(super::tag(group.origin(), c.muted, c))
                .child(self.shared_tool_switch(super::Kind::Server, name))
                .children(remove),
        )
    }

    fn review_server_group(&self, name: &str, agents: &str, runs: &str) -> El {
        let c = self.data.colors;
        col()
            .w_full()
            .gap(8.)
            .px(16.)
            .py(12.)
            .child(
                text(format!("Remove {name}?"))
                    .font(super::TITLE)
                    .color(c.text)
                    .wrap_anywhere(),
            )
            .child(
                text(format!(
                    "{agents}\n{runs}\nProject settings and installed programs stay in place."
                ))
                .font(CAPTION)
                .color(c.muted)
                .wrap_anywhere(),
            )
            .child(
                row()
                    .gap(8.)
                    .flex_wrap()
                    .child(outline(
                        "cancel-server-all",
                        "Cancel",
                        c,
                        Action::Abilities(Input::ReviewAll(None)),
                    ))
                    .child(primary(
                        "confirm-server-all",
                        "Remove from all agents",
                        c,
                        Action::Abilities(Input::DeleteAll),
                    )),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::{click, wait_until};

    #[test]
    fn mcp_defaults_to_all_agents_and_cancel_keeps_the_row() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let (mut rt, _) = crate::goals::tests::desk(&dir)?;
        click(&mut rt, "settings")?;
        click(&mut rt, "category-skills")?;
        click(&mut rt, "library-MCP")?;
        wait_until(&mut rt, |s| s.abilities.all.library.is_some())?;
        assert!(rt.state.abilities.all.active);
        assert!(rt.find("remove-all-cozycode").is_none());
        click(&mut rt, "shared-Server-cozycode")?;
        wait_until(&mut rt, |s| s.data.tools_off.len() == 5)?;
        click(&mut rt, "shared-Server-cozycode")?;
        wait_until(&mut rt, |s| s.data.tools_off.is_empty())?;
        rt.update(|s, _| {
            let mut group = ServerGroup::default();
            group
                .agents
                .extend(["Codex".into(), "Claude".into(), "Cursor".into()]);
            group.programs.insert("demo".into());
            let mut library = ServerLibrary::default();
            library.groups.insert("demo".into(), group);
            s.abilities.all.library = Some(library);
        });
        click(&mut rt, "shared-Server-demo")?;
        wait_until(&mut rt, |s| s.data.tools_off.len() == 3)?;
        click(&mut rt, "shared-Server-demo")?;
        wait_until(&mut rt, |s| s.data.tools_off.is_empty())?;
        click(&mut rt, "remove-all-demo")?;
        assert!(rt.find("confirm-server-all").is_some());
        click(&mut rt, "cancel-server-all")?;
        assert!(rt.find("remove-all-demo").is_some());
        assert!(rt.find("confirm-server-all").is_none());
        Ok(())
    }
}
