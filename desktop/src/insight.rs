//! Inspect text on demand. No tokenizer on the send path.
mod library;
mod reader;
mod settings;
use crate::{
    Action, Event, Studio,
    controls::{CAPTION, Icon, LABEL, button, named, scroll, small, turning},
    fallback::chain::{segment, segments},
    settings::switch,
};
use library::{Editor, Filter};
use num_traits::ToPrimitive;
use omarchycode::insight::library::Source;
use omarchycode::{
    Store,
    insight::{Part, Reading},
    switches::Switch,
};
use reader::Mode;
use rune::{El, TextEdit, TextStyle, Tx, col, el, row, text};
use tiktoken_rs::o200k_base_singleton;

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Tab {
    #[default]
    Last,
    Preview,
    Sources,
    Library,
    Thread,
    Manage,
    Servers,
    Agent,
    Learned,
    Sync,
    Market,
}

#[derive(Clone, Copy)]
pub enum Input {
    Show(Tab),
    Open(usize),
    Mode(Mode),
    Back,
    Page(usize),
    Clear,
    Learn(bool),
    Setting(crate::settings::Page, &'static str),
    RemoveRow(usize),
    Edit,
    Add(&'static str),
    Save,
    Cancel,
    Discard,
    Resume,
    Browse(Filter),
    RulesFile,
    RemoveSkill,
    ChooseRemoval(usize, usize),
    ConfirmRemoval,
    RemoveFromAgents,
    KeepSkill,
    Servers,
}

const fn act(input: Input) -> Action {
    Action::Insight(input)
}

#[derive(Default)]
pub struct State {
    tab: Tab,
    sequence: u64,
    thread: Option<i64>,
    busy: bool,
    note: String,
    sheet: Option<Sheet>,
    open: Option<usize>,
    mode: Mode,
    page: usize,
    edit: TextEdit,
    learning: bool,
    editing: Option<Editor>,
    filter: Filter,
    selected_path: Option<String>,
    removal: Option<Removal>,
}

#[derive(Clone, Copy)]
struct Removal {
    from_list: bool,
    installation: Option<usize>,
}

struct Section {
    item: Part,
    words: usize,
    ids: Vec<u32>,
    source: Option<Source>,
    summary: String,
    index: String,
}

struct Sheet {
    copies: std::collections::BTreeMap<String, Vec<usize>>,
    header: String,
    note: String,
    rows: Vec<Section>,
    total: usize,
    words: usize,
}

impl Sheet {
    fn from(input: Reading, tab: Tab) -> Self {
        let bpe = o200k_base_singleton();
        let mut rows = Vec::new();
        let mut total = 0usize;
        let mut words = 0usize;
        for item in input.parts {
            let ids = bpe.encode_ordinary(&item.body);
            let n = item.body.split_whitespace().count();
            words = words.saturating_add(n);
            total = total.saturating_add(ids.len());
            rows.push(Section {
                source: None,
                summary: String::new(),
                index: String::new(),
                item,
                ids,
                words: n,
            });
        }
        let note = match tab {
            Tab::Preview => {
                "Draft with current context. Files, routing and live data can change at send."
                    .into()
            }
            Tab::Sources => "Local references only. The provider decides which to load.".into(),
            Tab::Last if input.resumed => {
                "Resumed session. Earlier provider history is outside this capture.".into()
            }
            Tab::Last => input.reported.map_or_else(
                || "Provider input count unavailable.".into(),
                |n| format!("Provider reported {n} tokens on its first request."),
            ),
            _ => "Saved on this machine. Earlier requests keep their original text.".into(),
        };
        Self {
            copies: std::collections::BTreeMap::new(),
            header: input.provider,
            note,
            rows,
            total,
            words,
        }
    }
}

struct Reply {
    sequence: u64,
    result: Result<(Option<Sheet>, bool, String), String>,
}

fn load(
    store: &Store,
    target: omarchycode::Target,
    draft: &str,
    tab: Tab,
    input: &Input,
) -> omarchycode::Result<(Option<Sheet>, bool, String)> {
    let id = target.thread;
    let mut message = String::new();
    if tab == Tab::Library {
        return library::load(store, target);
    }
    if tab == Tab::Thread {
        if matches!(input, Input::Clear)
            && let Some(id) = id
        {
            store.clear_input(id)?;
            message = "Cleared this thread’s input snapshot".into();
        }
        return Ok((None, false, message));
    }
    if tab == Tab::Manage {
        let args = if let Input::Learn(on) = input {
            vec![if *on { "on".into() } else { "off".into() }]
        } else {
            Vec::new()
        };
        let learning = store
            .learning(&args)?
            .get("enabled")
            .and_then(serde_json::Value::as_bool)
            == Some(true);
        return Ok((None, learning, message));
    }
    let reading = match (id, tab) {
        (Some(id), Tab::Last) => store.last_input(id)?,
        (Some(id), Tab::Preview) => Some(store.preview_input(id, draft)?),
        (Some(id), Tab::Sources) => Some(store.input_sources(id)?),
        (None, Tab::Preview) => Some(Reading {
            provider: "Draft only".into(),
            parts: vec![Part {
                name: "Your request".into(),
                body: draft.into(),
            }],
            reported: None,
            resumed: false,
        }),
        _ => None,
    };
    Ok((reading.map(|r| Sheet::from(r, tab)), false, message))
}

impl Studio {
    pub fn close_insight(&mut self) {
        self.abilities.cancel_removal();
        *self.insight = State {
            sequence: self.insight.sequence.saturating_add(1),
            ..State::default()
        };
    }

    pub fn start_insight(&mut self) {
        self.close_thread_menus();
        self.close_insight();
        let tab = if self.unsent(&self.active) {
            Tab::Preview
        } else {
            Tab::Last
        };
        self.read_input(tab, Input::Show(tab));
    }

    fn read_input(&mut self, tab: Tab, input: Input) {
        let target = self.active.target;
        let id = target.thread;
        let draft = if tab == Tab::Preview {
            self.active.draft.text.clone()
        } else {
            String::new()
        };
        let state = &mut self.insight;
        state.sequence = state.sequence.saturating_add(1);
        state.thread = id;
        state.tab = tab;
        state.busy = true;
        state.note.clear();
        state.sheet = None;
        state.open = None;
        state.removal = None;
        state.mode = Mode::Read;
        state.page = 0;
        let sequence = state.sequence;

        let Some(worker) = &self.worker else {
            state.busy = false;
            return;
        };
        state.selected_path = None;
        if let Err(e) = worker.task(move |store| {
            let result = load(store, target, &draft, tab, &input).map_err(|e| e.to_string());
            Event::Then(
                false,
                Box::new(move |s, _| s.accept_input(Reply { sequence, result })),
            )
        }) {
            state.busy = false;
            state.note = e.to_string();
        }
    }

    fn accept_input(&mut self, reply: Reply) {
        if !self.context_open()
            || self.insight.thread != self.active.target.thread
            || reply.sequence != self.insight.sequence
        {
            return;
        }
        let state = &mut self.insight;
        state.busy = false;
        match reply.result {
            Ok((sheet, enabled, message)) => {
                state.learning = enabled;
                state.note = message;
                state.sheet = sheet;
                state.open_selected();
            }
            Err(e) => state.note = e,
        }
    }

    pub fn insight_input(&mut self, input: Input, tx: &mut Tx) {
        let settings = self.context_settings_open();
        let state = &mut self.insight;
        match input {
            Input::Setting(page, title) => self.find_setting(page, title, tx),
            Input::Show(tab) if settings => self.context_tab(tab, tx),
            Input::Show(tab) => {
                if tab != state.tab {
                    self.field.clear();
                    state.filter = Filter::Rules;
                }
                self.read_input(tab, input);
                tx.focus("field", false);
            }
            Input::Open(i) => {
                state.open = Some(i);
                state.mode = Mode::Read;
                let query = self.field.text.trim().to_lowercase();
                state.page = state.current().map_or(0, |item| item.locate(&query));
            }
            Input::Back => {
                state.open = None;
                tx.focus("field", false);
            }
            Input::Mode(mode) => {
                if let Some(item) = state.current() {
                    state.page = item.translate(state.page, state.mode, mode);
                }
                state.mode = mode;
            }
            Input::Page(page) => state.page = page,
            Input::Browse(filter) => self.open_files(filter, None, tx),
            Input::Servers => self.find_setting(crate::settings::Page::Skills, "MCP servers", tx),
            Input::Clear => self.read_input(Tab::Thread, input),
            Input::Learn(_) => self.read_input(Tab::Manage, input),
            other => self.context_library_input(other, tx),
        }
    }

    pub(crate) fn first_context_hit(&mut self, tx: &mut Tx) {
        let state = &self.insight;
        let query = self.field.text.trim().to_lowercase();
        if let Some(i) = state.sheet.as_ref().and_then(|s| {
            s.rows.iter().position(|r| {
                if state.tab == Tab::Library {
                    r.matches(state.filter, &query)
                } else {
                    r.item.name.to_lowercase().contains(&query)
                        || r.item.body.to_lowercase().contains(&query)
                }
            })
        }) {
            self.insight_input(Input::Open(i), tx);
        }
    }

    fn input_tabs(&self) -> El {
        let c = self.data.colors;
        let state = &self.insight;
        let mut tabs = segments("input-tabs", c);
        for (tab, title) in [
            (Tab::Last, "Latest"),
            (Tab::Preview, "Preview"),
            (Tab::Sources, "Sources"),
            (Tab::Thread, "Thread"),
        ] {
            tabs = tabs.child(segment(
                format!("input-{title}"),
                title,
                tab == state.tab,
                c,
                act(Input::Show(tab)),
            ));
        }
        row().gap(8.).center_y().child(tabs).child(small(
            "input-refresh",
            "Refresh",
            Icon::Refresh,
            c,
            act(Input::Show(state.tab)),
        ))
    }

    pub fn insight_view(&self, width: f32) -> El {
        let c = self.data.colors;
        let state = &self.insight;
        if let Some(editor) = &state.editing {
            return self.library_editor(editor);
        }
        if let Some(removal) = state.removal
            && let Some(item) = state.current()
            && let Some(file) = &item.source
        {
            return self.remove_skill_view(&item.item.name, file, removal);
        }
        let head = if self.context_settings_open() {
            self.settings_tabs()
        } else {
            self.input_tabs()
        };
        let body = col()
            .key("context-reader")
            .grow(1.)
            .min_h(0.)
            .w_full()
            .gap(10.)
            .child(head);
        let hint = |s: &str| text(s.to_owned()).font(CAPTION).color(c.muted).wrap();
        if state.tab == Tab::Preview && self.runs_action(&self.active) {
            return body.child(hint("This draft matches a local action. Sending it as shown skips the model. Choose Ask the model instead to preview a model request."));
        }
        if state.busy {
            return body.child(hint(if state.tab == Tab::Library {
                "Reading files and memory…"
            } else {
                "Reading local context…"
            }));
        }
        self.input_content(body, width)
    }

    fn input_content(&self, body: El, width: f32) -> El {
        let state = &self.insight;
        let hint = |s: &str| {
            text(s.to_owned())
                .font(CAPTION)
                .color(self.data.colors.muted)
                .wrap()
        };
        let mut list = scroll("input-list").gap(6.).pr(5.);
        if !state.note.is_empty() {
            list = list.child(hint(&state.note));
        }
        if state.tab == Tab::Thread {
            return body.child(self.input_settings(list));
        }
        if state.tab == Tab::Manage {
            return body.child(self.global_controls(list));
        }
        if let Some(item) = state.current() {
            return body.child(self.reading_section(item));
        }
        if state.tab == Tab::Library {
            return self.library_list(body, list);
        }
        if let Some(sheet) = &state.sheet {
            list = list.child(self.input_summary(sheet));
            let query = self.field.text.trim().to_lowercase();
            let mut hits = 0usize;
            for (i, item) in sheet.rows.iter().enumerate() {
                if !query.is_empty()
                    && !item.item.name.to_lowercase().contains(&query)
                    && !item.item.body.to_lowercase().contains(&query)
                {
                    continue;
                }
                hits = hits.saturating_add(1);
                list = list.child(self.input_row(i, item, sheet.total, width));
            }
            if hits == 0 {
                list = list.child(hint("No matching sections."));
            }
        } else if state.note.is_empty() {
            list = list.child(hint(if state.thread.is_none() {
                "No saved thread yet. Preview counts your draft."
            } else if self.data.switch(Switch::Capture) == 0 {
                "Snapshots are off. Enable them in Settings > Model context > Sharing."
            } else {
                "No snapshot for this turn. Preview the next request or open Sources."
            }));
        }
        body.child(row().h(34.).shrink_by(0.).child(self.finder("Find a section or phrase"))).child(list)
            .child(hint("CozyCode can show its own text. Private provider instructions, later tool calls and image tokens are outside this view."))
    }

    fn input_summary(&self, sheet: &Sheet) -> El {
        let c = self.data.colors;
        col()
            .gap(4.)
            .py(6.)
            .child(
                text(sheet.header.clone())
                    .font(LABEL)
                    .color(c.muted)
                    .truncate(),
            )
            .child(
                text(format!("{} tokens  ·  {} words", sheet.total, sheet.words))
                    .font(TextStyle::new(21., 550.))
                    .color(c.text),
            )
            .child(text(sheet.note.clone()).font(LABEL).color(c.text).wrap())
            .child(
                text("Local o200k_base count by section. Provider tokenization may differ.")
                    .font(CAPTION)
                    .color(c.muted)
                    .wrap(),
            )
    }

    fn input_row(&self, i: usize, item: &Section, total: usize, width: f32) -> El {
        let c = self.data.colors;
        let open = self.insight.open == Some(i);
        let n = item.ids.len();
        let label = &item.item.name;
        let count = format!("{n} tokens · {} words", item.words);
        let fraction = n.to_f32().unwrap_or_default() / total.max(1).to_f32().unwrap_or(1.);
        let head = button(
            format!("input-row-{i}"),
            format!("{label}, {count}"),
            c,
            act(Input::Open(i)),
        )
        .w_full()
        .h(38.)
        .child(turning(open, 13., c.muted))
        .child(
            text(label.clone())
                .font(LABEL)
                .color(c.text)
                .grow(1.)
                .min_w(0.)
                .truncate(),
        )
        .children((width > 510.).then(|| {
            el().w(92.)
                .h(4.)
                .radius(2.)
                .fill(c.text.alpha(0.08))
                .child(el().w(fraction * 92.).h(4.).radius(2.).fill(c.signal))
        }))
        .child(text(count).font(CAPTION).color(c.muted).shrink_by(0.));
        col()
            .w_full()
            .radius(c.round(9.))
            .fill(c.text.alpha(0.035))
            .child(head)
    }

    fn reading_section(&self, item: &Section) -> El {
        let c = self.data.colors;
        let title = row()
            .center_y()
            .gap(8.)
            .child(small(
                "input-back",
                "Back to list",
                Icon::Back,
                c,
                act(Input::Back),
            ))
            .child(
                text(item.item.name.clone())
                    .font(TextStyle::new(16., 600.))
                    .color(c.text)
                    .min_w(0.)
                    .grow(1.)
                    .truncate(),
            )
            .child(
                text(format!("{} tokens · {} words", item.ids.len(), item.words))
                    .font(CAPTION)
                    .color(c.muted),
            );
        let title = self.source_action(title, item);
        col()
            .grow(1.)
            .min_h(0.)
            .gap(8.)
            .child(title)
            .children(self.source_choices(item))
            .child(self.input_detail(item))
    }

    fn input_settings(&self, list: El) -> El {
        let c = self.data.colors;
        let state = &self.insight;
        let hint = |s: &str| text(s.to_owned()).font(CAPTION).color(c.muted).wrap();
        list.child(hint(if state.thread.is_some() {
            "For this conversation"
        } else {
            "Thread controls are available after the first send."
        }))
        .children(state.thread.map(|id| {
            let alone = self.data.lab_alone.contains(&id);
            button(
                "input-alone",
                "Skip history once",
                c,
                Action::Lab(crate::lab::Input::Alone(id, !alone)),
            )
            .role("switch")
            .checked(alone)
            .child(
                text("Skip history on next send")
                    .font(LABEL)
                    .color(c.text)
                    .grow(1.),
            )
            .child(switch(c, alone))
        }))
        .children(state.thread.map(|_| {
            named(
                "input-clear",
                "Clear snapshot",
                Icon::Trash,
                c,
                act(Input::Clear),
            )
        }))
    }

    fn global_controls(&self, list: El) -> El {
        let state = &self.insight;
        let c = self.data.colors;
        list.child(
            text("Across CozyCode on this device")
                .font(CAPTION)
                .color(c.muted),
        )
        .child(self.awareness_switch(
            Switch::Capture,
            "input-capture",
            "Keep latest input per thread",
            "In thread scratch storage. Turning this off stops new captures.",
        ))
        .child(self.awareness_switch(
            Switch::Aware,
            "input-aware",
            "Environment and other agents",
            "Include machine activity and agent messages",
        ))
        .child(self.awareness_switch(
            Switch::ShellHistory,
            "input-shell",
            "Shell history",
            "Command summaries on eligible turns",
        ))
        .child(
            button(
                "input-learn",
                "Shared learning",
                c,
                act(Input::Learn(!state.learning)),
            )
            .role("switch")
            .checked(state.learning)
            .child(text("Shared learning").font(LABEL).color(c.text).grow(1.))
            .child(switch(c, state.learning)),
        )
    }
}

impl Section {
    fn description(&self) -> String {
        if let Some(file) = &self.source {
            let path = format!("{} · {}", file.scope, file.path().display());
            let note = file.readonly.unwrap_or(&self.summary);
            return if note.is_empty() {
                path
            } else {
                format!("{path}\n{note}")
            };
        }
        match self.item.name.as_str() {
            "System prompt" => "Instructions ActionShell placed first in the model request.",
            "Conversation" => "Earlier messages included by CozyCode.",
            "Your request" => "Your message after mentions and commands are resolved.",
            "Tasks" | "Goal" => "Thread instructions that guide the work in progress.",
            "Shared memory" => "Saved facts and preferences at the time of this request.",
            "Environment" => "Workspace, active threads and system conditions at collection time.",
            "Recent commands" => {
                "Shell activity summaries. Change sharing in Settings > Model context."
            }
            "Skill overview" | "MCP overview" | "Action overview" => {
                "A short list of available capabilities. Open Sources for the local inventory."
            }
            "Actions" => "Local action names and examples of how to ask for them.",
            "Skills" => "Local instructions available on demand.",
            "MCP servers" => "Enabled integrations. Each can provide additional tools.",
            "CozyCode tools" => "Tools exposed by CozyCode to this thread.",
            "Tool definitions" => "Names, descriptions and argument schemas sent to the model.",
            "Project folders" => "Working directories made available for this request.",
            "Preference" => "Shared memory · About you",
            "Knowledge" => "Shared memory · Long-term knowledge",
            other => other,
        }
        .to_owned()
    }
}

impl State {
    fn open_selected(&mut self) {
        if let Some(path) = self.selected_path.take() {
            self.open = self.sheet.as_ref().and_then(|s| {
                s.rows
                    .iter()
                    .position(|r| r.source.as_ref().is_some_and(|f| f.matches_path(&path)))
            });
            if self.open.is_none() {
                self.note =
                    "Source unavailable in this library. Check the provider or project folder."
                        .into();
            }
        }
    }

    fn current(&self) -> Option<&Section> {
        self.sheet.as_ref()?.rows.get(self.open?)
    }

    pub fn sample_controls(&mut self) {
        self.tab = Tab::Manage;
        self.learning = true;
        self.open = None;
        self.sheet = None;
    }

    pub fn sample(&mut self) {
        let parts=[
            ("Conversation","user: Refine the release page. Keep the existing keyboard shortcuts and make the changelog easier to scan.\nassistant: The changelog is now grouped by release. I kept the current selection and keyboard navigation.\n"),
            ("Your request","Check the new layout at phone width."),
            ("Tasks","\n\n<task-list>\nVerify keyboard navigation\nReview narrow layouts\n</task-list>"),
            ("Shared memory","\n\n<shared-memory>\n## About you\n\nYou prefer **short release notes** with the newest changes first.\n\n## Project knowledge\n\n- Check the layout at phone width.\n- Keep keyboard navigation intact.\n- Run `cargo test` before publishing.\n</shared-memory>"),
            ("Environment","\n\n<around-you>\nProject Harbor. No other builds running.\nShell activity (arguments omitted): cargo test, git status.\n</around-you>"),
        ].map(|(name,body)|Part{name:name.into(),body:body.into()});
        self.tab = Tab::Last;
        self.open = Some(3);
        self.sheet = Some(Sheet::from(
            Reading {
                provider: "Codex · Sample request".into(),
                parts: parts.into(),
                reported: None,
                resumed: false,
            },
            Tab::Last,
        ));
    }
}

pub(crate) fn capture_library(
    rt: &mut rune::Runtime<Studio>,
    capture: &mut impl FnMut(&mut rune::Runtime<Studio>, &str, u32, u32) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    for (key, file) in [
        ("input-Raw", "context-raw"),
        ("input-Token IDs", "context-tokens"),
    ] {
        crate::check::click(rt, key)?;
        capture(rt, file, 1420, 900)?;
    }
    let dir = tempfile::tempdir()?;
    let sheet = sample_library(&dir)?;
    rt.update(|s, tx| {
        s.panel = Some(crate::Panel::Settings);
        s.section = crate::settings::Page::Skills;
        s.insight.filter = Filter::Skills;
        s.insight.tab = Tab::Library;
        s.insight.sheet = Some(sheet);
        s.insight.open = None;
        s.insight.learning = true;
        tx.settle();
    });
    rt.frame(0.);
    rt.frame(0.);
    capture(rt, "context-library", 1420, 900)?;
    crate::check::click(rt, "input-row-2")?;
    crate::check::click(rt, "input-edit")?;
    capture(rt, "context-edit", 1420, 900)?;
    crate::check::click(rt, "input-cancel")?;
    Ok(())
}

fn sample_library(dir: &tempfile::TempDir) -> anyhow::Result<Sheet> {
    let store = Store::at(dir.path())?;
    let path = dir.path().join("Harbor");
    std::fs::create_dir_all(&path)?;
    std::fs::write(
        path.join("AGENTS.md"),
        "# Harbor\n\nStart with the workspace tests.",
    )?;
    for (name, description) in [
        (
            "accessibility",
            "Check keyboard navigation and focus order.",
        ),
        ("release-notes", "Summarize changes for the latest release."),
        ("screen-review", "Compare the desktop and phone layouts."),
        (
            "test-workspace",
            "Run the workspace checks and summarize any failures.",
        ),
    ] {
        let folder = path.join("skills").join(name);
        std::fs::create_dir_all(&folder)?;
        std::fs::write(
            folder.join("SKILL.md"),
            format!(
                "---\nname: {name}\ndescription: {description}\n---\n# Review\n\n{description}\n\n## Checklist\n\n- Run `cargo test`.\n- Check **light** and **dark** themes.\n"
            ),
        )?;
    }
    let target =
        omarchycode::Target::blank(store.project("Harbor", &[path.display().to_string()])?);
    let sheet = library::library_sheet(
        vec![Part {
            name: "Preference".into(),
            body: "Keep release notes short and put the newest release first.".into(),
        }],
        store.context_library(target, false)?,
    );
    Ok(sheet)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        check::{click, wait_until},
        goals::tests::desk,
    };
    #[test]
    fn inspector_keeps_the_draft_and_controls_the_next_send() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let (mut rt, id) = desk(&dir)?;
        rt.update(|s, _| s.active.draft = TextEdit::new("hello world"));
        rt.frame(0.);
        assert!(rt.find("pane-1/context").is_none());
        assert!(rt.find("thread-context").is_none());
        click(&mut rt, "more")?;
        crate::check::capture_review()(&mut rt, "sidebar-more")?;
        click(&mut rt, "thread-context")?;
        assert_eq!(rt.state.panel, Some(crate::Panel::Insight));
        assert!(rt.find("more-menu").is_none());
        assert!(rt.find("input-Library").is_none());
        wait_until(&mut rt, |s| !s.insight.busy)?;
        click(&mut rt, "input-Preview")?;
        wait_until(&mut rt, |s| !s.insight.busy)?;
        assert_eq!(
            rt.state.insight.sheet.as_ref().map(|s| s.total),
            Some(2),
            "{}",
            rt.state.insight.note
        );
        click(&mut rt, "input-row-0")?;
        assert_eq!(rt.state.insight.mode, Mode::Read);
        click(&mut rt, "input-Raw")?;
        assert_eq!(rt.state.insight.mode, Mode::Raw);
        click(&mut rt, "input-Token IDs")?;
        assert_eq!(rt.state.insight.mode, Mode::Tokens);
        click(&mut rt, "input-Thread")?;
        wait_until(&mut rt, |s| !s.insight.busy)?;
        assert!(rt.find("input-learn").is_none());
        assert!(rt.find("input-capture").is_none());
        click(&mut rt, "input-alone")?;
        wait_until(&mut rt, |s| s.data.lab_alone.contains(&id))?;
        assert_eq!(rt.state.active.draft.text, "hello world");
        Ok(())
    }

    #[test]
    fn settings_keep_the_library_tools_and_sharing_out_of_threads() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let mut rt = crate::tests::workspace(&dir, 1)?;
        click(&mut rt, "settings")?;
        click(&mut rt, "category-skills")?;
        let sheet = sample_library(&dir)?;
        rt.update(|s, _| s.insight.sheet = Some(sheet));
        let mut capture = crate::check::capture_review();
        capture(&mut rt, "skills")?;
        click(&mut rt, "remove-row-2")?;
        capture(&mut rt, "review")?;
        click(&mut rt, "keep-skill")?;
        click(&mut rt, "library-MCP")?;
        assert!(rt.find("input-row-2").is_none());
        click(&mut rt, "browse-tools")?;
        assert!(rt.state.tools_market_open());
        assert!(rt.find("shop-extensions").is_none());
        click(&mut rt, "shop-skills")?;
        click(&mut rt, "library-Learned")?;
        assert!(rt.state.project_skills_open());
        click(&mut rt, "library-By agent")?;
        assert!(rt.state.insight.tab == Tab::Agent);
        click(&mut rt, "settings-filter")?;
        rt.paste("MCP servers");
        click(&mut rt, "found-0")?;
        assert!(rt.state.insight.tab == Tab::Servers);
        click(&mut rt, "category-context")?;
        click(&mut rt, "library-Sharing")?;
        assert!(rt.find("input-learn").is_some());
        assert!(rt.find("input-alone").is_none());
        click(&mut rt, "library-Memory")?;
        assert!(rt.state.insight.filter == Filter::Memory);
        click(&mut rt, "category-skills")?;
        assert!(rt.find("library-Memory").is_none());
        assert!(rt.state.insight.filter == Filter::Skills);
        crate::check::page(&mut rt, crate::Panel::Market);
        click(&mut rt, "shop-servers")?;
        assert!(rt.state.tools_market_open());
        assert!(rt.find("category-skills").is_some());
        Ok(())
    }

    #[test]
    fn choose_skill_copy_cancel_then_delete_only_that_file() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let (mut rt, _) = desk(&dir)?;
        let root = dir.path().join("sources");
        for name in ["a", "b"] {
            let path = root.join(name);
            std::fs::create_dir_all(&path)?;
            std::fs::write(
                path.join("SKILL.md"),
                format!("---\nname: sample\n---\n{name}"),
            )?;
        }
        Store::at(dir.path())?.add_root(1, &root.display().to_string())?;
        click(&mut rt, "settings")?;
        click(&mut rt, "category-skills")?;
        wait_until(&mut rt, |s| !s.insight.busy)?;
        let items = rt
            .state
            .insight
            .sheet
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("library"))?
            .rows
            .iter()
            .enumerate()
            .filter(|(_, s)| s.item.name == "sample")
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        let [a, b] = items.as_slice() else {
            anyhow::bail!("expected two sources")
        };
        let mut capture = crate::check::capture_review();
        capture(&mut rt, "skill-group")?;
        assert!(rt.find(&format!("input-row-{b}")).is_none());
        click(&mut rt, &format!("input-row-{a}"))?;
        click(&mut rt, &format!("input-copy-{b}"))?;
        capture(&mut rt, "skill-sources")?;
        click(&mut rt, "input-remove")?;
        capture(&mut rt, "skill-removal")?;
        click(&mut rt, "keep-skill")?;
        assert!(root.join("b/SKILL.md").exists());
        click(&mut rt, "input-back")?;
        click(&mut rt, &format!("remove-row-{a}"))?;
        click(&mut rt, &format!("remove-skill-{b}-0"))?;
        click(&mut rt, "confirm-remove")?;
        wait_until(&mut rt, |s| !s.insight.busy)?;
        assert!(root.join("a/SKILL.md").exists());
        assert!(!root.join("b/SKILL.md").exists());
        click(&mut rt, &format!("remove-row-{a}"))?;
        assert!(rt.find("confirm-remove").is_some());
        click(&mut rt, "keep-skill")?;
        assert!(rt.find(&format!("remove-row-{a}")).is_some());
        Ok(())
    }

    #[test]
    fn library_search_edit_save_and_cancel() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let (mut rt, _) = desk(&dir)?;
        let store = Store::at(dir.path())?;
        let folder = dir.path().join("rules");
        std::fs::create_dir(&folder)?;
        let file = folder.join("AGENTS.md");
        std::fs::write(&file, "# Harbor\n\nCheck anchors.")?;
        store.add_root(1, &folder.display().to_string())?;
        click(&mut rt, "settings")?;
        click(&mut rt, "category-context")?;
        wait_until(&mut rt, |s| !s.insight.busy)?;
        click(&mut rt, "library-Instructions")?;
        rt.update(|s, _| s.field = TextEdit::new("ANCHORS"));
        let sheet = rt
            .state
            .insight
            .sheet
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("{}", rt.state.insight.note))?;
        let i = sheet
            .rows
            .iter()
            .position(|r| r.item.body.contains("Check anchors."))
            .ok_or_else(|| anyhow::anyhow!("missing rules"))?;
        click(&mut rt, &format!("input-row-{i}"))?;
        click(&mut rt, "input-edit")?;
        rt.update(|s, _| s.insight.edit = TextEdit::new("Check anchors.\nCheck tides."));
        click(&mut rt, "input-cancel")?;
        click(&mut rt, "input-resume")?;
        click(&mut rt, "category-skills")?;
        assert_eq!(rt.state.section, crate::settings::Page::Context);
        assert!(rt.find("input-change").is_some());
        click(&mut rt, "input-save")?;
        wait_until(&mut rt, |s| !s.insight.busy)?;
        assert_eq!(
            std::fs::read_to_string(&file)?,
            "Check anchors.\nCheck tides."
        );
        assert_eq!(rt.state.field.text, "ANCHORS");
        click(&mut rt, &format!("input-row-{i}"))?;
        click(&mut rt, "input-edit")?;
        std::fs::write(&file, "external edit")?;
        rt.update(|s, _| s.insight.edit = TextEdit::new("local draft"));
        click(&mut rt, "input-save")?;
        wait_until(&mut rt, |s| !s.insight.busy)?;
        assert_eq!(rt.state.insight.edit.text, "local draft");
        assert!(rt.state.insight.note.contains("changed"));
        assert_eq!(std::fs::read_to_string(&file)?, "external edit");
        click(&mut rt, "input-cancel")?;
        click(&mut rt, "input-discard")?;
        assert!(!rt.state.insight.is_editing());
        Ok(())
    }

    #[test]
    fn raw_pages_preserve_bytes_while_reading_formats_context() -> anyhow::Result<()> {
        let mut state = State::default();
        state.sample();
        let row = state
            .current()
            .ok_or_else(|| anyhow::anyhow!("missing fixture"))?;
        assert!(!row.page(Mode::Read, 0).0.contains("<shared-memory>"));
        assert!(row.page(Mode::Raw, 0).0.contains("<shared-memory>"));
        let body = format!("{}\n\n{}\n\nend", "a☕".repeat(2050), "β\n\n".repeat(3000));
        let sheet = Sheet::from(
            Reading {
                provider: "sample".into(),
                parts: vec![Part {
                    name: "Conversation".into(),
                    body: body.clone(),
                }],
                reported: None,
                resumed: false,
            },
            Tab::Preview,
        );
        let [row] = sheet.rows.as_slice() else {
            anyhow::bail!("one row")
        };
        let pages = row.page(Mode::Raw, 0).2;
        let raw: String = (0..pages).map(|i| row.page(Mode::Raw, i).0).collect();
        assert_eq!(raw, body);
        assert!(row.page(Mode::Read, row.locate("end")).0.ends_with("end"));
        assert_eq!(
            o200k_base_singleton().decode_bytes(&row.ids)?,
            body.as_bytes()
        );
        Ok(())
    }
}
