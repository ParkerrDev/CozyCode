//! The inventory: everything every agent loads, read in one pass.

use crate::claude::ClaudeState;
use crate::duplicates;
use crate::mcp;
use crate::model::{Agent, AgentTotal, Attention, Flag, Inventory, McpServer, Plugin, Skill};
use crate::roots::{self, Options};
use crate::running;
use crate::sync::SyncState;
use crate::walk::{self, Walk};
use reclaim::Context;
use std::collections::BTreeMap;

/// Everything every agent loads, with this process's environment, a divisor
/// of 4 and `/proc`. Reads only; never fails, and says what it could not
/// read in `notes`.
#[must_use]
pub fn inventory(context: &Context) -> Inventory {
    inventory_with(context, &Options::from_process())
}

/// The same, with the environment, divisor and process folder given.
#[must_use]
pub fn inventory_with(context: &Context, options: &Options) -> Inventory {
    collect(context, options).0
}

/// The inventory and agent-sync's manifests, which the duplicates scanner
/// needs both of.
pub(crate) fn collect(context: &Context, options: &Options) -> (Inventory, SyncState) {
    let mut notes = Vec::new();
    let claude = ClaudeState::read(context, &mut notes);
    let sync = SyncState::read(&context.home, &mut notes);
    let mut roots = roots::skill_roots(context, &options.env);
    roots.extend(claude.plugin_roots());
    let mut walker = Walk {
        context,
        options,
        claude: &claude,
        sync: &sync,
        skills: BTreeMap::new(),
        notes: Vec::new(),
    };
    walker.run(&roots);
    notes.append(&mut walker.notes);
    let mut skills: Vec<Skill> = walker.skills.into_values().collect();
    walk::mark_drift(&mut skills);
    duplicates::mark(&mut skills);
    skills.sort_by(|a, b| {
        (
            &a.taxonomy.category,
            a.dir_name.to_lowercase(),
            &a.real_path,
        )
            .cmp(&(
                &b.taxonomy.category,
                b.dir_name.to_lowercase(),
                &b.real_path,
            ))
    });
    let mut plugins = claude.plugins();
    count_plugin_skills(&mut plugins, &skills);
    let mcp = mcp::servers(context, &options.env, &claude, &sync, &mut notes);
    let running = running::running(&options.proc_root);
    let inventory = Inventory {
        generated_at: context.now,
        totals: totals(&skills, &mcp, &running),
        attention: flags(&skills, &mcp),
        skills,
        plugins,
        mcp,
        running,
        sync: sync.report.clone(),
        notes,
    };
    (inventory, sync)
}

fn count_plugin_skills(plugins: &mut [Plugin], skills: &[Skill]) {
    for plugin in plugins {
        let count = skills
            .iter()
            .filter(|skill| {
                skill.origin.as_ref().is_some_and(|origin| {
                    origin.plugin == plugin.name && origin.marketplace == plugin.marketplace
                })
            })
            .count();
        plugin.skills = u32::try_from(count).unwrap_or(u32::MAX);
    }
}

/// Each agent's skills, loaded skills, servers and tokens a turn.
fn totals(skills: &[Skill], mcp: &[McpServer], running: &[Agent]) -> Vec<AgentTotal> {
    Agent::ALL
        .into_iter()
        .map(|agent| {
            let mut total = AgentTotal {
                agent,
                skills: 0,
                loaded: 0,
                mcp_servers: 0,
                tokens_per_turn: 0,
                running: running.contains(&agent),
            };
            for skill in skills.iter().filter(|skill| skill.agents.contains(&agent)) {
                total.skills = total.skills.saturating_add(1);
                let loaded = skill
                    .state
                    .iter()
                    .any(|state| state.agent == agent && state.loaded());
                if loaded {
                    total.loaded = total.loaded.saturating_add(1);
                    total.tokens_per_turn =
                        total.tokens_per_turn.saturating_add(skill.tokens.always_on);
                }
            }
            let servers = mcp
                .iter()
                .filter(|server| server.agents.contains(&agent))
                .count();
            total.mcp_servers = u32::try_from(servers).unwrap_or(u32::MAX);
            total
        })
        .collect()
}

fn flag(subject: &str, code: Attention) -> Flag {
    Flag {
        subject: subject.to_owned(),
        code,
        severity: code.severity(),
        phrase: code.phrase(),
    }
}

/// Every row's attention codes, most severe first.
fn flags(skills: &[Skill], mcp: &[McpServer]) -> Vec<Flag> {
    let mut out: Vec<Flag> = Vec::new();
    for skill in skills {
        out.extend(skill.attention.iter().map(|code| flag(&skill.key, *code)));
    }
    for server in mcp {
        let subject = format!("mcp:{}", server.name);
        out.extend(server.attention.iter().map(|code| flag(&subject, *code)));
    }
    out.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then_with(|| a.subject.cmp(&b.subject))
    });
    out
}
