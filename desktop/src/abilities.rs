//! What each agent can do in the open folder, read beside the window and kept
//! for a minute, and the Settings page that lists it.
mod all;
use crate::{
    Action, Event, Studio,
    controls::{CAPTION, Icon, LABEL, TITLE, button},
    insight::Tab,
    settings::rows::{Line, card, heading, outline, section, toggle},
    suggest,
};
use omarchycode::{
    Profile, Reach,
    abilities::{Abilities, Origin, Server, Skill},
    helpers::HELPERS,
    tools::{Kind, Tool},
};
use rune::{El, col, row, text};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::{Duration, Instant},
};

const FRESH: Duration = Duration::from_secs(60);
/// Lists kept at once. One is a provider in a folder.
const KEPT: usize = 32;
const SHOWN: usize = 300;

/// A provider's name and a folder.
pub type Key = (String, String);

struct Known {
    found: Abilities,
    at: Instant,
}

#[derive(Default)]
pub struct State {
    known: BTreeMap<Key, Known>,
    asking: BTreeSet<Key>,
    stamps: BTreeMap<Key, omarchycode::abilities::Stamp>,
    next_scan: Option<Instant>,
    scanning: bool,
    /// Counts the lists that arrived.
    pub revision: u64,
    /// The provider whose list Settings shows.
    shown: Option<String>,
    removing: Option<Box<Server>>,
    all: all::State,
}

impl State {
    pub(crate) fn cancel_removal(&mut self) {
        self.all.reset();
        self.removing = None;
    }
}

#[derive(Clone)]
pub enum Input {
    Reload,
    Show(String),
    Inspect(String),
    Review(Option<Box<Server>>),
    Delete,
    AllServers,
    ReviewAll(Option<String>),
    DeleteAll,
    /// Start the agent with this one, or without.
    Use(Vec<Tool>, bool),
}

fn tag(word: &str, tone: rune::Color, c: crate::theme::Colors) -> El {
    row()
        .h(20.)
        .px(7.)
        .center()
        .radius(c.soft(5.))
        .fill(c.text.alpha(0.06))
        .child(text(word.to_owned()).font(CAPTION).color(tone))
}

impl Studio {
    /// The open folder, or home while no project is open.
    fn abilities_folder(&self) -> String {
        self.working_folder()
            .map(str::to_owned)
            .or_else(|| self.project()?.roots.first().cloned())
            .or_else(|| std::env::var("HOME").ok())
            .unwrap_or_else(|| "/".into())
    }

    pub fn known_abilities(&self, provider: &str) -> Option<&Abilities> {
        let key = (provider.to_owned(), self.abilities_folder());
        self.abilities.known.get(&key).map(|k| &k.found)
    }

    /// Reads a provider's list again when it is a minute old. What was known
    /// shows until the answer comes.
    pub fn ask_abilities(&mut self, provider: &str) {
        self.request_abilities((provider.to_owned(), self.abilities_folder()));
    }

    fn pane_key(&self, pane: &crate::Pane) -> Key {
        let folder = self
            .chip_folder(pane)
            .or_else(|| {
                self.any_project(pane.target.project)?
                    .roots
                    .first()
                    .cloned()
            })
            .unwrap_or_else(|| self.abilities_folder());
        (pane.provider.clone(), folder)
    }

    pub fn pane_skill(&self, pane: &crate::Pane, name: &str) -> Option<&Skill> {
        let known = self.abilities.known.get(&self.pane_key(pane))?;
        known.found.skills.iter().find(|s| s.name == name)
    }

    /// A reopened conversation can have skill mentions before the first edit.
    pub fn read_message_skills(&mut self) {
        let keys: BTreeSet<_> = self
            .panes()
            .filter(|pane| !self.is_away(pane))
            .filter_map(|pane| {
                let page = self.data.histories.get(&pane.target.thread?)?;
                let mentions = page
                    .messages
                    .iter()
                    .any(|m| m.role == "user" && m.body.contains('$'));
                mentions.then(|| self.pane_key(pane))
            })
            .collect();
        for key in keys {
            if !self.abilities.known.contains_key(&key) {
                self.request_abilities(key);
            }
        }
    }

    pub fn ask_pane_abilities(&mut self, number: u8) {
        if let Some(pane) = self.pane(number) {
            self.request_abilities(self.pane_key(pane));
        }
    }

    fn request_abilities(&mut self, key: Key) {
        let fresh = |k: &Known| k.at.elapsed() < FRESH;
        if self.abilities.known.get(&key).is_some_and(fresh)
            || self.abilities.asking.contains(&key)
            || !self.library_ui.interactive
        {
            return;
        }
        let Some(profile) = self.data.profiles.iter().find(|p| p.name == key.0) else {
            return;
        };
        let Some(worker) = &self.worker else { return };
        let (profile, asked) = (profile.clone(), key.clone());
        let sent = worker.task(move |_| {
            let stamp = profile.ability_stamp(Path::new(&asked.1), None);
            let found = profile.abilities(Path::new(&asked.1));
            Event::Abilities(asked, Box::new(found), stamp)
        });
        if sent.is_ok() {
            self.abilities.asking.insert(key);
        }
    }

    pub(crate) fn scan_abilities(&mut self, tx: &mut rune::Tx) {
        if self.abilities.known.is_empty()
            || self.abilities.scanning
            || !self.library_ui.interactive
        {
            return;
        }
        let now = Instant::now();
        if let Some(next) = self.abilities.next_scan.filter(|t| *t > now) {
            tx.wake_after(next.saturating_duration_since(now));
            return;
        }
        let scans = self.catalog_scans();
        self.abilities.next_scan = now.checked_add(Duration::from_secs(3));
        tx.wake_after(Duration::from_secs(3));
        if scans.is_empty() {
            return;
        }
        self.abilities.scanning = true;
        self.check_catalogs(scans);
    }

    fn catalog_scans(&self) -> Vec<(Key, Profile)> {
        let mut keys: BTreeSet<_> = self
            .panes()
            .filter(|p| !self.is_away(p))
            .map(|p| self.pane_key(p))
            .collect();
        keys.insert((self.abilities_provider(), self.abilities_folder()));
        keys.into_iter()
            .filter(|key| self.abilities.known.contains_key(key))
            .filter_map(|key| {
                self.data
                    .profiles
                    .iter()
                    .find(|p| p.name == key.0)
                    .cloned()
                    .map(|p| (key, p))
            })
            .collect()
    }

    fn check_catalogs(&mut self, scans: Vec<(Key, Profile)>) {
        self.ask_still(
            move |_| {
                Ok(scans
                    .into_iter()
                    .map(|(key, p)| {
                        let stamp = p.ability_stamp(Path::new(&key.1), None);
                        (key, stamp)
                    })
                    .collect::<Vec<_>>())
            },
            |s, result, _| {
                s.abilities.scanning = false;
                for (key, stamp) in result.unwrap_or_default() {
                    if s.abilities
                        .stamps
                        .insert(key.clone(), stamp)
                        .is_some_and(|old| old != stamp)
                    {
                        s.abilities.known.remove(&key);
                        s.request_abilities(key);
                    }
                }
            },
        );
    }

    pub fn received_catalog(
        &mut self,
        key: Key,
        found: Abilities,
        stamp: omarchycode::abilities::Stamp,
    ) {
        self.abilities.stamps.insert(key.clone(), stamp);
        self.accept_abilities(key, found);
    }

    pub fn accept_abilities(&mut self, key: Key, found: Abilities) {
        self.abilities.asking.remove(&key);
        if self.abilities.known.len() >= KEPT {
            let oldest = self
                .abilities
                .known
                .iter()
                .min_by_key(|(_, k)| k.at)
                .map(|(key, _)| key.clone());
            if let Some(old) = oldest {
                self.abilities.known.remove(&old);
                self.abilities.stamps.remove(&old);
            }
        }
        let at = Instant::now();
        self.abilities.known.insert(key, Known { found, at });
        self.abilities.revision = self.abilities.revision.saturating_add(1);
        self.sync_suggest();
    }

    pub(crate) fn reload_catalogs(&mut self, tx: &mut rune::Tx) {
        self.abilities.known.clear();
        self.abilities.revision = self.abilities.revision.saturating_add(1);
        self.sync_suggest();
        self.abilities_input(Input::Reload, tx);
    }

    pub fn abilities_input(&mut self, input: Input, tx: &mut rune::Tx) {
        match input {
            Input::AllServers => return self.show_all_servers(),
            Input::ReviewAll(name) => {
                self.abilities.all.review = name;
                return;
            }
            Input::DeleteAll => return self.delete_all_servers(),
            Input::Inspect(path) => return self.inspect_skill(path, tx),
            Input::Review(server) => self.abilities.removing = server,
            Input::Delete => {
                let Some(server) = self.abilities.removing.take() else {
                    return;
                };
                self.ask_still(
                    move |_| server.remove(),
                    |s, result, tx| {
                        if s.got(result).is_some() {
                            s.note = Some("MCP registration removed".into());
                            s.reload_catalogs(tx);
                        }
                    },
                );
                return;
            }
            Input::Reload => {
                self.abilities.removing = None;
                let provider = self.abilities_provider();
                self.abilities
                    .known
                    .remove(&(provider.clone(), self.abilities_folder()));
                if self.active.provider == provider
                    && !self.is_away(&self.active)
                    && let Some(id) = self.active.target.thread
                {
                    self.ask_still(
                        move |store| store.request_tool_reload(id),
                        |s, result, _| {
                            s.got(result);
                        },
                    );
                }
            }
            Input::Show(name) => {
                self.abilities.all.reset();
                self.abilities.removing = None;
                self.abilities.shown = Some(name);
            }
            Input::Use(tool, on) => {
                self.use_tool(tool, on);
                return;
            }
        }
        self.read_abilities_page();
    }

    fn use_tool(&mut self, tools: Vec<Tool>, on: bool) {
        for tool in &tools {
            if on {
                self.data.tools_off.remove(tool);
            } else {
                self.data.tools_off.insert(tool.clone());
            }
        }
        let Some(worker) = &self.worker else { return };
        let sent = worker.task(move |store| {
            let changes: Vec<_> = tools.into_iter().map(|tool| (tool, on)).collect();
            let result = store.set_tools(&changes);
            let error = result.err().map(|e| e.to_string());
            Event::Then(
                true,
                Box::new(move |s: &mut Studio, _| {
                    if error.is_some() {
                        s.note = error;
                    }
                    s.refresh();
                }),
            )
        });
        if let Err(error) = sent {
            self.note = Some(error.to_string());
        }
    }

    /// The tool of the agent behind a provider, when it can go without it.
    fn tool(&self, provider: &str, kind: Kind, name: &str) -> Option<Tool> {
        let profile = self.data.profiles.iter().find(|p| p.name == provider)?;
        Tool::switchable(&profile.command, kind, name).then(|| Tool {
            agent: profile.command.clone(),
            kind,
            name: name.to_owned(),
        })
    }

    /// Whether a skill is left out when this provider's agent starts.
    pub fn skill_off(&self, provider: &str, name: &str) -> bool {
        !self.data.tools_off.is_empty()
            && self
                .tool(provider, Kind::Skill, name)
                .is_some_and(|tool| self.data.tools_off.contains(&tool))
    }

    fn tool_switch(&self, kind: Kind, name: &str) -> Option<El> {
        let tool = self.tool(&self.abilities_provider(), kind, name)?;
        let on = !self.data.tools_off.contains(&tool);
        let key = format!("use-{kind:?}-{name}").to_ascii_lowercase();
        let act = Action::Abilities(Input::Use(vec![tool], !on));
        Some(toggle(&key, name, on, self.data.colors, act))
    }

    pub(crate) fn shared_tool_switch(&self, kind: Kind, name: &str) -> El {
        let c = self.data.colors;
        let tools = Tool::shared(kind, name);
        let off = tools
            .iter()
            .filter(|&t| self.data.tools_off.contains(t))
            .count();
        let key = format!("shared-{kind:?}-{name}");
        let count = tools.len();
        let action = Action::Abilities(Input::Use(tools, off != 0));
        let title = if count > 3 {
            format!("{name} in Codex, Claude, OpenCode, Grok and Antigravity")
        } else {
            format!("{name} in Codex, Claude and OpenCode")
        };
        let control = if off == 0 || off == count {
            toggle(&key, &title, off == 0, c, action)
        } else {
            outline(key, "Mixed", c, action)
        };
        control.help(format!(
            "{} {title}",
            if off == 0 { "Disable" } else { "Enable" }
        ))
    }

    pub fn read_abilities_page(&mut self) {
        if self.servers_open() && self.abilities.all.active {
            return self.show_all_servers();
        }
        let provider = self.abilities_provider();
        self.ask_abilities(&provider);
    }

    /// One account per provider: every account of a provider has the same
    /// skills. `ChatGPT` on the web has none, so Codex speaks for that one.
    fn agents(&self) -> Vec<&Profile> {
        let shown = |p: &&Profile| {
            let all = &self.data.overview.providers;
            all.iter().any(|v| v.name == p.name)
        };
        let mut agents: Vec<&Profile> = Vec::new();
        for profile in self.data.profiles.iter().filter(shown).take(64) {
            let pool = profile.pool();
            match agents.iter_mut().find(|p| p.pool() == pool) {
                Some(kept) if kept.command != "codex" && profile.command == "codex" => {
                    *kept = profile;
                }
                Some(_) => (),
                None => agents.push(profile),
            }
        }
        agents
    }

    fn abilities_provider(&self) -> String {
        let agents = self.agents();
        let named = |name: &str| agents.iter().find(|p| p.name == name);
        let pool = self.pool_of(&self.active.provider);
        self.abilities
            .shown
            .as_deref()
            .and_then(named)
            .or_else(|| agents.iter().find(|p| Some(p.pool()) == pool))
            .or_else(|| agents.first())
            .map_or_default(|p| p.name.clone())
    }

    fn ability_tabs(&self, provider: &str) -> El {
        let c = self.data.colors;
        let mut tabs = row().flex_wrap().gap(6.).px(16.);
        if self.servers_open() {
            tabs = tabs.child(outline(
                "abilities-all",
                "All agents",
                c,
                Action::Abilities(Input::AllServers),
            ));
        }
        for agent in self.agents() {
            let on = agent.name == provider;
            let show = Action::Abilities(Input::Show(agent.name.clone()));
            tabs = tabs.child(
                button(
                    format!("abilities-{}", agent.name),
                    self.pool_title(&agent.pool()),
                    c,
                    show,
                )
                .h(30.)
                .fill(c.text.alpha(if on { 0.1 } else { 0. }))
                .child(self.provider_mark(&agent.name, 15.))
                .child(
                    text(self.pool_title(&agent.pool()))
                        .font(LABEL)
                        .color(if on { c.text } else { c.muted }),
                ),
            );
        }
        tabs = tabs.child(crate::controls::tool(
            "reload-tools",
            "Reload skills and MCP tools",
            Icon::Refresh,
            c,
            Action::Abilities(Input::Reload),
        ));
        tabs
    }

    pub fn abilities_page(&self, tab: Tab) -> El {
        let c = self.data.colors;
        let provider = self.abilities_provider();
        let title = self
            .pool_of(&provider)
            .map_or_default(|p| self.pool_title(&p));
        let folder = format!("{title} · {}", self.abilities_folder());
        let found = self.known_abilities(&provider);
        let mut list = crate::controls::scroll(match tab {
            Tab::Servers => "settings-servers",
            Tab::Agent => "settings-agent-skills",
            _ => "settings-sync",
        })
        .gap(12.);
        if tab == Tab::Servers {
            list = list.children(self.server_extensions());
        }
        if tab == Tab::Sync {
            list = list.children(self.sync_section());
        }
        if tab == Tab::Servers && self.abilities.all.active {
            return self.all_servers_page(list);
        }
        list = list.child(self.ability_tabs(&provider));
        list = list.child(
            text(folder)
                .font(CAPTION)
                .color(c.muted)
                .wrap_anywhere()
                .px(16.),
        );
        if tab == Tab::Sync {
            return list.child(self.helper_section(found.map(|f| f.servers.as_slice()), &title));
        }
        let Some(found) = found else {
            let hint = if provider.is_empty() {
                "Add a provider to see its tools."
            } else {
                "Reading skills and MCP servers…"
            };
            return list.child(text(hint).font(LABEL).color(c.muted).px(16.));
        };
        if tab == Tab::Servers {
            return list
                .child(
                    row()
                        .h(34.)
                        .child(self.finder("Search servers and sources")),
                )
                .child(self.server_section(&found.servers));
        }
        if let Some(note) = &found.note {
            let note = format!("{title} did not list its skills, so its folders were read. {note}");
            list = list.child(text(note).font(CAPTION).color(c.muted).wrap().px(16.));
        }
        list.child(self.skill_section(&found.skills))
    }

    /// What agents can do for the person beyond code, and what is missing.
    fn helper_section(&self, servers: Option<&[Server]>, agent: &str) -> El {
        let c = self.data.colors;
        let rows = HELPERS.iter().map(|helper| {
            let has = helper.server.is_empty()
                || servers.is_some_and(|all| all.iter().any(|s| s.on && s.name == helper.server));
            let page = match helper.program {
                "omarchycode" => Some(crate::settings::Page::Providers),
                "keep" => Some(crate::settings::Page::Passwords),
                "twofa" => Some(crate::settings::Page::TwoFactor),
                _ => None,
            };
            let mut marks = row().center_y().gap(8.).shrink_by(0.);
            if let Some(page) = page {
                let key = format!("helper-open-{}", helper.program);
                marks = marks.child(outline(key, "Open", c, Action::Section(page)));
            }
            if helper.program == "keep"
                && helper.installed()
                && let Some(toggle) = self.tool_switch(Kind::Server, "keep")
            {
                marks = marks.child(toggle);
            }
            let (word, tone, detail) = if !helper.installed() {
                ("Not installed", c.muted, helper.about.to_owned())
            } else if matches!(helper.program, "omarchycode" | "keep") {
                ("Built in", c.muted, helper.about.to_owned())
            } else if has {
                ("Ready", c.signal, helper.about.to_owned())
            } else if servers.is_none() {
                ("Checking", c.muted, helper.about.to_owned())
            } else {
                let name = helper.server;
                let why = format!(
                    "{} {agent} has no MCP server named {name} yet.",
                    helper.about
                );
                ("Not connected", c.muted, why)
            };
            let key = format!("helper-{}", helper.title);
            Line::new(&key, helper.title, &detail).show(c, marks.child(tag(word, tone, c)))
        });
        section(c, "What agents can do for you", rows)
    }

    fn server_removal(&self, server: &Server) -> El {
        let c = self.data.colors;
        let path = server.config().map_or_default(|p| p.display().to_string());
        let note = if server.synced() {
            "Local sync will skip this server for this harness. Other devices keep it."
        } else {
            "The server program stays installed."
        };
        let mut detail = format!("{} · {path}\n{note}", server.source);
        if let Some(next) = server.other_sources.first() {
            detail.push_str("\nAnother registration will appear from ");
            detail.push_str(next);
            detail.push('.');
        }
        let controls = row()
            .gap(8.)
            .child(outline(
                "keep-server",
                "Cancel",
                c,
                Action::Abilities(Input::Review(None)),
            ))
            .child(outline(
                "confirm-server",
                "Remove",
                c,
                Action::Abilities(Input::Delete),
            ));
        Line::new(
            "remove-server",
            &format!("Remove {}?", server.name),
            &detail,
        )
        .show(c, controls)
    }

    fn server_row(&self, server: &Server) -> El {
        let c = self.data.colors;
        let mut marks = row().center_y().gap(6.).shrink_by(0.);
        let count = server.other_sources.len();
        let label = if count == 0 {
            server.source.clone()
        } else {
            format!("{} +{count}", server.source)
        };
        marks = marks.child(tag(&label, c.muted, c));
        marks = marks.children(server.config().filter(|_| !server.bundled()).map(|_| {
            crate::controls::small(
                format!("remove-server-{}", server.name),
                "Remove MCP server",
                Icon::Trash,
                c,
                Action::Abilities(Input::Review(Some(Box::new(server.clone())))),
            )
        }));
        let choice = self.tool_switch(Kind::Server, &server.name);
        marks = marks.child(match choice.filter(|_| server.on) {
            Some(choice) => choice,
            None if server.on => tag("On", c.signal, c),
            None => tag("Off", c.muted, c),
        });
        let key = format!("server-{}", server.name);
        Line::new(&key, &server.name, &server.runs).show(c, marks)
    }

    fn server_section(&self, servers: &[Server]) -> El {
        let c = self.data.colors;
        let mut rows = Vec::new();
        let query = self.field.text.trim().to_lowercase();
        let matches = |server: &&Server| {
            query.is_empty()
                || [&server.name, &server.runs, &server.source]
                    .into_iter()
                    .chain(&server.other_sources)
                    .any(|part| part.to_lowercase().contains(&query))
        };
        if "cozycode thread tools".contains(&query)
            && !servers.iter().any(|s| s.name == "cozycode")
            && let Some(toggle) = self.tool_switch(Kind::Server, "cozycode")
        {
            rows.push(
                Line::new("server-cozycode", "cozycode", "Thread tools").show(
                    c,
                    row()
                        .gap(6.)
                        .center_y()
                        .child(tag("CozyCode", c.muted, c))
                        .child(toggle),
                ),
            );
        }
        for server in servers.iter().filter(matches).take(SHOWN) {
            if self.abilities.removing.as_deref() == Some(server) {
                rows.push(self.server_removal(server));
                continue;
            }
            rows.push(self.server_row(server));
        }
        if rows.is_empty() {
            let empty = if servers.is_empty() {
                "No MCP servers for this agent. Use the store icon to browse."
            } else {
                "No matching MCP servers."
            };
            return text(empty).font(LABEL).color(c.muted).wrap().px(16.);
        }
        let confined = self.data.reach == Reach::Project;
        if confined {
            rows.insert(0, Line::new("servers-refused", "Calls that need a question are refused", "Agents are kept to the project. Give them full access to let them use MCP servers.").show(c, outline("servers-access", "Change", c, Action::Section(crate::settings::Page::Providers))));
        }
        section(c, "MCP servers", rows)
    }

    fn skill_section(&self, skills: &[Skill]) -> El {
        let c = self.data.colors;
        let query = self.field.text.trim();
        let mut found: Vec<(u32, &Skill)> = skills
            .iter()
            .filter_map(|s| Some((s.answers(query)?, s)))
            .collect();
        found.sort_by(|a, b| (a.0, &a.1.name).cmp(&(b.0, &b.1.name)));
        let rows: Vec<El> = found
            .into_iter()
            .take(SHOWN)
            .map(|(_, s)| self.skill_line(s))
            .collect();
        let empty = rows.is_empty();
        let mut block = col()
            .w_full()
            .gap(10.)
            .pb(20.)
            .child(self.skill_bar(skills.len()));
        if empty {
            block = block.child(
                text(if skills.is_empty() {
                    "This agent has no skills here."
                } else {
                    "No matching skills."
                })
                .font(LABEL)
                .color(c.muted)
                .px(16.),
            );
        } else {
            block = block.child(card(c, rows));
        }
        block
    }

    fn skill_bar(&self, count: usize) -> El {
        let c = self.data.colors;
        row()
            .px(16.)
            .gap(12.)
            .center_y()
            .child(heading(c, &format!("Skills  {count}")))
            .child(self.finder("Search skills"))
    }

    fn skill_line(&self, skill: &Skill) -> El {
        let c = self.data.colors;
        row()
            .key(format!("skill-line-{}", skill.name))
            .w_full()
            .center_y()
            .gap(12.)
            .px(16.)
            .py(9.)
            .child(self.skill_info(skill))
            .children(skill.path.as_ref().map(|path| {
                crate::controls::small(
                    format!("manage-skill-{}", skill.name),
                    "Open in Skills",
                    Icon::Edit,
                    c,
                    Action::Abilities(Input::Inspect(path.display().to_string())),
                )
            }))
            .child(outline(
                format!("insert-skill-{}", skill.name),
                "Use",
                c,
                Action::Suggest(suggest::Input::Skill(skill.name.clone())),
            ))
            .children(
                self.tool_switch(Kind::Skill, &skill.name)
                    .filter(|_| skill.origin == Origin::Personal),
            )
    }

    fn skill_info(&self, skill: &Skill) -> El {
        let c = self.data.colors;
        let source = self
            .known_abilities(&self.abilities_provider())
            .and_then(|a| a.sources.get(&skill.name));
        col()
            .grow(1.)
            .shrink()
            .min_w(0.)
            .gap(3.)
            .child(
                row()
                    .center_y()
                    .gap(8.)
                    .child(
                        text(skill.shown().to_owned())
                            .font(TITLE)
                            .color(c.text)
                            .min_w(0.)
                            .shrink()
                            .truncate(),
                    )
                    .child(source.map_or_else(
                        || suggest::origin_badge(skill.origin, false, c),
                        |name| tag(name, c.muted, c),
                    )),
            )
            .child(
                text(skill.detail.lines().next().unwrap_or_default().to_owned())
                    .font(CAPTION)
                    .color(c.muted)
                    .truncate(),
            )
    }
}
