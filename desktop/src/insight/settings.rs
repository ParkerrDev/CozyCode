//! Global sources and controls live under Settings. The conversation reader
//! only follows the current pane and its last or next request.
use super::{Filter, Input, Tab, act};
use crate::{
    Panel, Studio,
    controls::{Icon, small},
    fallback::chain::{segment, segments},
    settings::Page,
};
use rune::{El, Tx, col, row};

impl Studio {
    pub(crate) fn context_settings_open(&self) -> bool {
        self.panel == Some(Panel::Settings) && matches!(self.section, Page::Skills | Page::Context)
    }

    pub(crate) fn context_open(&self) -> bool {
        self.panel == Some(Panel::Insight) || self.context_settings_open()
    }

    pub(crate) fn servers_open(&self) -> bool {
        self.context_settings_open() && self.insight.tab == Tab::Servers
    }

    pub(crate) fn project_skills_open(&self) -> bool {
        self.context_settings_open() && self.insight.tab == Tab::Learned
    }

    pub(crate) fn tools_market_open(&self) -> bool {
        self.context_settings_open() && self.insight.tab == Tab::Market
    }

    pub(crate) fn start_context_settings(&mut self) {
        self.close_insight();
        self.field.clear();
        self.insight.filter = if self.section == Page::Skills {
            self.read_sync();
            Filter::Skills
        } else {
            Filter::Rules
        };
        self.read_input(Tab::Library, Input::Show(Tab::Library));
    }

    pub(super) fn find_setting(&mut self, page: Page, title: &str, tx: &mut Tx) {
        if self.insight.is_editing() {
            return;
        }
        self.go_to_section(page, tx);
        match title {
            "Memory" => self.open_files(Filter::Memory, None, tx),
            "Sharing" => self.context_tab(Tab::Manage, tx),
            "MCP servers" => self.context_tab(Tab::Servers, tx),
            "Learned in this project" => self.context_tab(Tab::Learned, tx),
            "Sync" => self.context_tab(Tab::Sync, tx),
            _ => (),
        }
    }

    pub(super) fn open_files(&mut self, filter: Filter, path: Option<String>, tx: &mut Tx) {
        let page = if filter == Filter::Skills {
            Page::Skills
        } else {
            Page::Context
        };
        if !self.context_settings_open() || self.section != page {
            self.go_to_section(page, tx);
        }
        if !self.context_settings_open() || self.insight.is_editing() {
            return;
        }
        self.field.clear();
        if self.insight.tab != Tab::Library {
            self.start_context_settings();
        }
        let state = &mut self.insight;
        state.filter = filter;
        state.open = None;
        state.selected_path = path;
        if !state.busy {
            state.open_selected();
        }
        tx.focus("field", false);
    }

    pub(crate) fn inspect_skill(&mut self, path: String, tx: &mut Tx) {
        self.open_files(Filter::Skills, Some(path), tx);
    }

    pub(super) fn context_tab(&mut self, tab: Tab, tx: &mut Tx) {
        if self.insight.is_editing() {
            return;
        }
        let filter = self.insight.filter;
        let previous = self.insight.tab;
        self.close_insight();
        self.field.clear();
        self.insight.tab = tab;
        self.insight.filter = filter;
        match tab {
            Tab::Library | Tab::Manage => self.read_input(tab, Input::Show(tab)),
            Tab::Servers => self.show_all_servers(),
            Tab::Agent => self.read_abilities_page(),
            Tab::Learned => self.load_skills(),
            Tab::Sync => {
                self.read_sync();
                self.read_abilities_page();
            }
            Tab::Market => self.browse_tools(previous == Tab::Servers, tx),
            _ => (),
        }
    }

    pub(crate) fn context_settings(&self) -> El {
        let tab = self.insight.tab;
        let content = match tab {
            Tab::Servers | Tab::Agent | Tab::Sync => self.abilities_page(tab),
            Tab::Learned => self.skills_view(),
            Tab::Market => self.market_page(),
            _ => return self.insight_view(0.),
        };
        col()
            .grow(1.)
            .min_h(0.)
            .gap(14.)
            .child(self.settings_tabs())
            .child(content)
    }

    pub(super) fn settings_tabs(&self) -> El {
        let c = self.data.colors;
        let state = &self.insight;
        let tab = state.tab;
        let mut tabs = segments("library-filter", c);
        let skills = self.section == Page::Skills;
        let choices: &[(Tab, &str, Option<Filter>)] = if skills {
            &[
                (Tab::Library, "Skills", Some(Filter::Skills)),
                (Tab::Servers, "MCP", None),
                (Tab::Agent, "By agent", None),
                (Tab::Learned, "Learned", None),
                (Tab::Sync, "Sync", None),
            ]
        } else {
            &[
                (Tab::Library, "Instructions", Some(Filter::Rules)),
                (Tab::Library, "Memory", Some(Filter::Memory)),
                (Tab::Manage, "Sharing", None),
            ]
        };
        for &(target, name, filter) in choices {
            let active = tab == target && filter.is_none_or(|f| f == state.filter);
            let input = filter.map_or(Input::Show(target), Input::Browse);
            tabs = tabs.child(segment(
                format!("library-{name}"),
                name,
                active,
                c,
                act(input),
            ));
        }
        let bar = row().gap(6.).center_y().child(tabs);
        let bar = bar
            .children(skills.then(|| {
                small(
                    "browse-tools",
                    "Browse skills and MCP servers",
                    Icon::Store,
                    c,
                    act(Input::Show(Tab::Market)),
                )
            }))
            .children(matches!(tab, Tab::Library | Tab::Manage).then(|| {
                small(
                    "input-refresh",
                    "Refresh",
                    Icon::Refresh,
                    c,
                    act(Input::Show(tab)),
                )
            }));
        if skills && matches!(tab, Tab::Library | Tab::Servers) && state.open.is_none() {
            return col().gap(6.).child(bar).child(self.sharing_hint());
        }
        bar
    }
}
