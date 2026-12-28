//! What `/`, `$` and `:` offer: the app's commands, the agent's own, and its
//! skills, in T3 Code's order.
use super::{Item, What, items::ranked};
use crate::Studio;
use omarchycode::{
    abilities::{Abilities, Command, Origin, Skill},
    suggest::{self, Trigger},
};
use std::collections::BTreeSet;

/// Rows a list can hold.
const ROWS: usize = 400;

/// The app's own commands: name, what it says, what it does. T3 Code's come
/// first and in its order.
const COMMANDS: [(&str, &str, What); 8] = [
    (
        "model",
        "Switch response model for this thread",
        What::Model,
    ),
    (
        "secret",
        "Add a key or password, kept out of chat",
        What::Secret,
    ),
    ("side", "Ask a side question in a new side chat", What::Side),
    ("btw", "Same as /side", What::Btw),
    ("fork", "Fork from the last response", What::Fork),
    (
        "clear",
        "Start a fresh session; earlier messages stay visible",
        What::Clear,
    ),
    ("goal", "Keep going until something is done", What::Goal),
    (
        ORGANIZE,
        "Group and rename your conversations",
        What::Organize,
    ),
];

const ORGANIZE: &str = "organize-threads";

fn named(label: String, id: String, detail: &str, what: What) -> Item {
    Item {
        id,
        label,
        detail: detail.to_owned(),
        what,
    }
}

const fn scope(origin: Origin) -> Option<&'static str> {
    Some(match origin {
        Origin::Personal => "local skill",
        Origin::Project => "project skill",
        Origin::App => "plugin skill",
        Origin::System => "system skill",
        Origin::Provider => return None,
    })
}

/// `otherwise` is what a skill without a description or a place says.
fn skill_row(skill: &Skill, otherwise: &str) -> Item {
    let detail = Some(skill.detail.trim())
        .filter(|d| !d.is_empty())
        .or_else(|| scope(skill.origin))
        .unwrap_or(otherwise);
    named(
        skill.shown().to_owned(),
        format!("skill:{}", skill.name),
        detail,
        What::Skill(skill.name.clone(), skill.origin),
    )
}

fn command_row(command: &Command) -> Item {
    let detail = Some(command.detail.trim())
        .filter(|d| !d.is_empty())
        .unwrap_or("Run provider command");
    named(
        format!("/{}", command.name),
        format!("command:{}", command.name),
        detail,
        What::Command(command.name.clone()),
    )
}

fn skill_score(skill: &Skill, query: &str) -> Option<u32> {
    if query == "skill" {
        return Some(0);
    }
    let wanted = query.strip_prefix("skill:").unwrap_or(query);
    skill
        .answers(wanted)
        .or_else(|| "skill".starts_with(query).then_some(u32::MAX))
}

/// Best first. Nothing typed leaves every list as it is.
fn sorted(rows: Vec<(u32, String, Item)>, query: &str) -> Vec<Item> {
    if query.is_empty() {
        let rows = rows.into_iter().map(|(_, _, item)| item);
        return rows.take(ROWS).collect();
    }
    ranked(rows, ROWS)
}

impl Studio {
    /// Whether the thread of the active pane lives here and was written in.
    pub fn can_start_over(&self) -> bool {
        self.active
            .target
            .thread
            .is_some_and(|id| self.was_said(id, None))
            && !self.is_away(&self.active)
    }

    /// Whether the thread has a finished response that a fork can go on from.
    pub fn can_fork(&self) -> bool {
        let thread = self.active.target.thread;
        !self.busy()
            && !self.is_away(&self.active)
            && thread.is_some_and(|id| self.was_said(id, Some("assistant")))
    }

    /// Whether a thread holds a message, or one with a role.
    fn was_said(&self, thread: i64, role: Option<&str>) -> bool {
        self.data.histories.get(&thread).is_some_and(|page| {
            let mut all = page.messages.iter();
            all.any(|m| role.is_none_or(|role| m.role == role))
        })
    }

    /// Why no side chat can start from here, in T3 Code's words.
    pub fn no_side_chat(&self) -> Option<&'static str> {
        let target = self.active.target;
        let parent = target.thread.and_then(|id| self.thread(id)?.parent);
        if target.parent.is_some() || parent.is_some() {
            Some("Side chats cannot start side chats.")
        } else if target.thread.is_none_or(|id| !self.was_said(id, None)) {
            Some("Side chats start after the first message.")
        } else if self.is_away(&self.active) {
            Some("Side chats start on the computer the thread runs on.")
        } else {
            None
        }
    }

    fn runs_here(&self, what: &What) -> bool {
        match what {
            What::Fork => self.can_fork(),
            What::Clear => self.can_start_over(),
            What::Secret => self.keep.ready(),
            What::Organize => !self.skill_off(&self.active.provider, ORGANIZE),
            _ => true,
        }
    }

    /// The commands that make sense here and now.
    fn own_commands(&self) -> impl Iterator<Item = (&'static str, Item)> + '_ {
        let held = self.no_side_chat();
        COMMANDS
            .into_iter()
            .filter(|(_, _, what)| self.runs_here(what))
            .map(move |(name, detail, what)| {
                let aside = matches!(what, What::Side | What::Btw);
                let detail = held.filter(|_| aside).unwrap_or(detail);
                let row = named(format!("/{name}"), format!("slash:{name}"), detail, what);
                (name, row)
            })
    }

    /// The agent's skills that are on, each name once.
    fn usable_skills(&self) -> Vec<&Skill> {
        let provider = &self.active.provider;
        let Some(known) = self.known_abilities(provider) else {
            return Vec::new();
        };
        let mut seen = BTreeSet::new();
        known
            .skills
            .iter()
            .filter(|s| !self.skill_off(provider, &s.name) && seen.insert(s.name.to_lowercase()))
            .collect()
    }

    /// `/compact` runs alone, so it is offered while nothing else is written.
    fn can_compact(&self, trigger: &Trigger) -> bool {
        let pane = &self.active;
        let end = trigger
            .start
            .saturating_add(1)
            .saturating_add(trigger.query.len());
        pane.target.thread.is_some()
            && pane.files.is_empty()
            && pane.quotes.is_empty()
            && pane
                .draft
                .text
                .get(end..)
                .is_none_or(|rest| rest.trim().is_empty())
    }

    pub(super) fn slash_rows(&self, trigger: &Trigger) -> Vec<Item> {
        let query = trigger.query.trim().to_lowercase();
        let none = Abilities::default();
        let known = self.known_abilities(&self.active.provider).unwrap_or(&none);
        let skills = self.usable_skills();
        let mut taken: BTreeSet<String> = skills.iter().map(|s| s.name.to_lowercase()).collect();
        let mut rows = Vec::new();
        for (name, item) in self.own_commands() {
            if !trigger.opens && !matches!(item.what, What::Model | What::Secret) {
                continue;
            }
            taken.insert(name.to_owned());
            // Keep local shortcuts searchable without pushing provider
            // commands down in the initial list.
            if query.is_empty() && matches!(item.what, What::Goal) {
                continue;
            }
            if let Some(score) = suggest::command(name, &item.detail, &query) {
                rows.push((score, format!("0{name}"), item));
            }
        }
        let compact = self.can_compact(trigger);
        let offered = known.commands.iter().filter(|c| {
            trigger.opens
                && !taken.contains(&c.name.to_lowercase())
                && c.name != ORGANIZE
                && c.name != "fork"
                && (c.name != "compact" || compact)
        });
        for command in offered {
            let row = command_row(command);
            if let Some(score) = suggest::command(&command.name, &row.detail, &query) {
                rows.push((score, format!("1{}", command.name), row));
            }
        }
        let skills = skills.into_iter();
        for skill in skills.filter(|s| self.options.now.skills_in_slash && s.name != ORGANIZE) {
            if let Some(score) = skill_score(skill, &query) {
                rows.push((score, format!("2{}", skill.name), skill_row(skill, "")));
            }
        }
        sorted(rows, &query)
    }

    /// `:` puts a skill's own words into the prompt, so it needs their file.
    pub(super) fn skill_rows(&self, trigger: &Trigger, words: bool) -> Vec<Item> {
        let query = trigger.query.trim();
        let mut rows: Vec<_> = self
            .usable_skills()
            .into_iter()
            .filter(|s| {
                if words {
                    s.path.is_some()
                } else {
                    s.name != ORGANIZE
                }
            })
            .filter_map(|s| {
                let score = s.answers(query)?;
                let row = skill_row(s, "Run provider skill");
                Some((
                    score,
                    format!("{}\0{}", s.shown().to_lowercase(), s.name),
                    row,
                ))
            })
            .collect();
        // Grouping conversations is asked for like a skill.
        let detail = "Group and rename your conversations";
        if trigger.opens
            && !words
            && self.runs_here(&What::Organize)
            && let Some(score) = suggest::skill(ORGANIZE, detail, "", query)
        {
            let id = format!("skill:{ORGANIZE}");
            let row = named(ORGANIZE.into(), id, detail, What::Organize);
            rows.push((score, ORGANIZE.into(), row));
        }
        sorted(rows, query)
    }
}
