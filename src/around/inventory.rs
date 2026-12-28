//! Configuration names, never connection details, instructions or action bodies.
use crate::{
    Profile, Result, Store,
    actionshell::ActionShell,
    check, mcp,
    tools::{Kind, Withheld},
};
use serde::Serialize;
use std::{fmt::Write as _, path::Path};

#[derive(Default, Serialize)]
pub(super) struct Inventory {
    cozycode_tools: Vec<String>,
    configured_mcp: Vec<String>,
    local_skills: Vec<String>,
    actions: Vec<String>,
}

pub(super) fn valid(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".:_+-".contains(&b))
}

fn names(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut list = values
        .into_iter()
        .filter(|name| valid(name))
        .take(512)
        .collect::<Vec<_>>();
    list.sort_unstable();
    list.dedup();
    list
}

impl Store {
    pub(crate) fn capabilities(&self, id: i64) -> Result<serde_json::Value> {
        let db = self.db()?;
        check(
            super::snapshot::personal(&db, id)?,
            "Capabilities require awareness and a full-access parent thread.",
        )?;
        let profile = self.profile(&self.thread_by_id(id)?.provider)?;
        let without = Withheld::of(&db, &profile.command)?.for_thread();
        let control = mcp::Attachment::new(self, &db, id)?;
        let places = super::snapshot::roots(&db, id)?;
        let lean = Self::lean_in(&db, &profile.command)?;
        Ok(serde_json::to_value(self.inventory(
            id,
            (&profile, &places),
            (&control, &without),
            lean,
        ))?)
    }

    pub(super) fn inventory(
        &self,
        id: i64,
        (profile, roots): (&Profile, &[String]),
        (control, without): (&mcp::Attachment, &Withheld),
        lean: bool,
    ) -> Inventory {
        let mut found = Inventory::default();
        if mcp::reaches(&profile.command) {
            if without.permits(Kind::Server, mcp::NAME) {
                let tools = mcp::Server::new(self, Some(id)).tools();
                found.cozycode_tools = names(
                    tools
                        .iter()
                        .filter_map(|v| Some(v.get("name")?.as_str()?.to_owned())),
                );
            }
            let mut servers = control
                .names()
                .into_iter()
                .filter(|name| without.permits(Kind::Server, name))
                .map(str::to_owned)
                .collect::<Vec<_>>();
            if lean && profile.command == "codex" {
                servers.retain(|n| n == mcp::NAME);
            }
            if !lean && let Some(root) = roots.first() {
                let local = profile.local_abilities(Path::new(root));
                servers.extend(
                    local
                        .servers
                        .into_iter()
                        .filter(|s| s.on && without.permits(Kind::Server, &s.name))
                        .map(|s| s.name),
                );
                found.local_skills = names(
                    local
                        .skills
                        .into_iter()
                        .map(|s| s.name)
                        .filter(|s| without.permits(Kind::Skill, s)),
                );
            }
            found.configured_mcp = names(servers);
        } else if matches!(profile.command.as_str(), "bs" | "actionshell") {
            use actionshellengine::craft;
            found.local_skills = names(craft::names(&craft::own_dir()));
        }
        if let Some(shell) = ActionShell::installed()
            && let Ok(list) = shell.names(std::time::Duration::from_millis(150))
        {
            found.actions = names(list);
        }
        found
    }
}

impl Inventory {
    pub(super) fn describe(&self, out: &mut String, connected: bool) {
        if connected {
            let _ = write!(
                out,
                "\n{} CozyCode tools. Use around(view=capabilities) for names, actions for details. Check live tools before use.",
                self.cozycode_tools.len()
            );
            #[cfg(target_os = "linux")]
            out.push_str(" Use machine for resource details.");
        } else {
            out.push_str("\nRefresh with cozycode around or cozycode around capabilities.");
        }
        for (label, items) in [
            ("Configured MCP", &self.configured_mcp),
            ("Local skills", &self.local_skills),
            ("ActionShell actions", &self.actions),
        ] {
            if items.is_empty() {
                continue;
            }
            let _ = write!(out, "\n{label} ({}): ", items.len());
            let mut left = 170usize;
            for (i, name) in items.iter().enumerate() {
                if name.len() > left {
                    out.push_str(", …");
                    break;
                }
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(name);
                left = left.saturating_sub(name.len().saturating_add(2));
            }
        }
    }
}
