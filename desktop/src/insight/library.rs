use super::{Input, Removal, Section, Sheet, Source, State, Tab, act};
use crate::{
    Event, Panel, Studio,
    controls::{CAPTION, CODE, Icon, LABEL, TITLE, button, named, primary, scroll},
};
use omarchycode::{
    Store, Target,
    insight::{Part, Reading, library::MAX_FILE},
};
use rune::{El, TextEdit, Tx, col, row, text, text_input};
use tiktoken_rs::o200k_base_singleton;

#[derive(Clone, Copy, Default, PartialEq)]
pub enum Filter {
    #[default]
    Rules,
    Skills,
    Memory,
}

#[derive(Clone)]
pub(super) struct Editor {
    name: String,
    original: String,
    file: Option<Source>,
    discard: bool,
}

impl Editor {
    fn save(&self, store: &Store, value: &str) -> omarchycode::Result<()> {
        if let Some(file) = &self.file {
            store.save_context_file(file, value)
        } else {
            store
                .personal_entries(Some((&self.name, &self.original, value)))
                .map(drop)
        }
    }
}

impl State {
    fn removal_sources(&self, index: usize, grouped: bool) -> Vec<(usize, &Source)> {
        let Some(sheet) = self.sheet.as_ref() else {
            return Vec::new();
        };
        let Some(item) = sheet.rows.get(index) else {
            return Vec::new();
        };
        let sources = sheet
            .copies
            .get(&item.item.name.to_lowercase())
            .filter(|_| grouped);
        let indices = sources.map_or(std::slice::from_ref(&index), Vec::as_slice);
        indices
            .iter()
            .filter_map(|&i| {
                let file = sheet.rows.get(i)?.source.as_ref()?;
                (!file.removals().is_empty()).then_some((i, file))
            })
            .collect()
    }

    fn agent_sources(&self) -> Vec<&Source> {
        let Some(index) = self.open else {
            return vec![];
        };
        self.removal_sources(index, true)
            .into_iter()
            .map(|(_, file)| file)
            .filter(|file| file.installations().next().is_some())
            .collect()
    }

    fn review_removal(&mut self, from_list: bool) {
        let Some(index) = self.open else { return };
        let choices = self.removal_sources(index, from_list);
        let Some(&(first, file)) = choices.first() else {
            return;
        };
        let single = choices.len() == 1
            && file.removals().len() == 1
            && (!from_list || file.installations().next().is_none());
        self.open = Some(first);
        self.removal = Some(Removal {
            from_list,
            installation: single.then_some(0),
        });
        self.note.clear();
    }

    pub(crate) fn is_editing(&self) -> bool {
        self.editing.is_some() || self.removal.is_some()
    }
}

impl Section {
    fn kind(&self) -> Filter {
        match self.source.as_ref() {
            Some(f) if f.skill => Filter::Skills,
            Some(_) => Filter::Rules,
            None => Filter::Memory,
        }
    }

    pub(super) fn matches(&self, filter: Filter, query: &str) -> bool {
        self.kind() == filter && self.index.contains(query)
    }

    fn subtitle(&self, query: &str) -> String {
        if !query.is_empty()
            && !self.item.name.to_lowercase().contains(query)
            && let Some(line) = self
                .item
                .body
                .lines()
                .find(|l| l.to_lowercase().contains(query))
        {
            return line.trim().to_owned();
        }
        if let Some(file) = &self.source {
            if self.summary.is_empty() {
                file.path().display().to_string()
            } else {
                self.summary.clone()
            }
        } else {
            self.item.body.clone()
        }
    }
}

pub(super) fn load(
    store: &Store,
    target: Target,
) -> omarchycode::Result<(Option<Sheet>, bool, String)> {
    let library = store.context_library(target, !cfg!(test))?;
    let enabled = store
        .learning(&[])?
        .get("enabled")
        .and_then(serde_json::Value::as_bool)
        == Some(true);
    let mut note = String::new();
    if library.skipped > 0 {
        note = "Some files were protected, unreadable or outside scan limits.".into();
    }
    let parts = if enabled {
        store.personal_entries(None).unwrap_or_else(|_| {
            note = "Shared memory unavailable. Check Sharing or refresh.".into();
            Vec::new()
        })
    } else {
        Vec::new()
    };
    Ok((Some(library_sheet(parts, library)), enabled, note))
}

pub(super) fn library_sheet(
    parts: Vec<Part>,
    library: omarchycode::insight::library::Library,
) -> Sheet {
    let mut sheet = Sheet::from(
        Reading {
            provider: "Library".into(),
            parts,
            reported: None,
            resumed: false,
        },
        Tab::Library,
    );
    for row in &mut sheet.rows {
        row.index = format!("{}\n{}", row.item.name, row.item.body).to_lowercase();
    }
    for doc in library.files {
        let ids = o200k_base_singleton().encode_ordinary(&doc.text);
        let aliases = doc
            .source
            .aliases()
            .iter()
            .map(|p| p.to_string_lossy())
            .collect::<Vec<_>>()
            .join("\n");
        let index = format!(
            "{} {} {} {}\n{aliases}\n{}",
            doc.title,
            doc.summary,
            doc.source.scope,
            doc.source.path().display(),
            doc.text
        )
        .to_lowercase();
        if doc.source.skill {
            sheet
                .copies
                .entry(doc.title.to_lowercase())
                .or_default()
                .push(sheet.rows.len());
        }
        sheet.rows.push(Section {
            words: doc.text.split_whitespace().count(),
            ids,
            index,
            source: Some(doc.source),
            summary: doc.summary,
            item: Part {
                name: doc.title,
                body: doc.text,
            },
        });
    }
    sheet
}

impl Studio {
    pub(super) fn context_library_input(&mut self, input: Input, tx: &mut Tx) {
        let state = &mut self.insight;
        if state.busy {
            return;
        }
        match input {
            Input::RemoveSkill => state.review_removal(false),
            Input::RemoveRow(i) => {
                state.open = Some(i);
                state.review_removal(true);
            }
            Input::ChooseRemoval(source, i) => {
                if let Some(removal) = &mut state.removal {
                    state.open = Some(source);
                    removal.installation = Some(i);
                }
            }
            Input::KeepSkill => {
                if state.removal.is_some_and(|r| r.from_list) {
                    state.open = None;
                }
                state.removal = None;
                state.note.clear();
            }
            Input::ConfirmRemoval => self.delete_skill(false),
            Input::RemoveFromAgents => self.delete_skill(true),
            Input::RulesFile => {
                let path = state.current().map(|r| r.item.name.clone());
                self.open_files(Filter::Rules, path, tx);
            }
            Input::Edit | Input::Add(_) if state.tab == Tab::Library => {
                self.edit_context(input, tx);
            }
            Input::Save => self.commit_context(),
            Input::Resume => {
                if let Some(editor) = &mut state.editing {
                    editor.discard = false;
                }
                tx.focus("input-change", false);
            }
            Input::Cancel | Input::Discard => self.cancel_edit(input, tx),
            _ => (),
        }
    }

    fn cancel_edit(&mut self, input: Input, tx: &mut Tx) {
        let state = &mut self.insight;

        if let Some(editor) = &mut state.editing
            && matches!(input, Input::Cancel)
            && editor.original != state.edit.text
        {
            editor.discard = true;
            return;
        }
        state.editing = None;
        state.edit.clear();
        state.note.clear();
        tx.focus(
            if state.open.is_some() {
                "input-edit"
            } else {
                "field"
            },
            false,
        );
    }

    fn edit_context(&mut self, input: Input, tx: &mut Tx) {
        let state = &mut self.insight;
        let (name, original, file) = match input {
            Input::Add(name) if state.learning => (name.into(), String::new(), None),
            _ => {
                let Some(row) = state.current() else {
                    return;
                };
                if row.source.as_ref().is_some_and(|s| s.readonly.is_some()) {
                    return;
                }
                (
                    row.item.name.clone(),
                    row.item.body.clone(),
                    row.source.clone(),
                )
            }
        };
        state.edit = TextEdit::new(original.clone());
        state.editing = Some(Editor {
            name,
            original,
            file,
            discard: false,
        });
        state.note.clear();
        tx.focus("input-change", false);
    }

    pub(crate) fn back_from_insight(&mut self, tx: &mut Tx) -> bool {
        if self.insight.busy && self.insight.is_editing() {
            return true;
        }
        if self.insight.removal.is_some() {
            self.context_library_input(Input::KeepSkill, tx);
        } else if let Some(editor) = &self.insight.editing {
            self.context_library_input(
                if editor.discard {
                    Input::Resume
                } else {
                    Input::Cancel
                },
                tx,
            );
        } else if self.insight.open.is_some() {
            self.insight_input(Input::Back, tx);
        } else {
            return false;
        }
        true
    }

    fn commit_context(&mut self) {
        let state = &mut self.insight;
        let Some(editor) = state.editing.clone() else {
            return;
        };
        let Some(worker) = &self.worker else {
            return;
        };
        let value = state.edit.text.clone();
        let sequence = state.sequence;
        state.busy = true;
        state.note.clear();
        if let Err(e) = worker.task(move |store| {
            let result = editor.save(store, &value).map_err(|e| e.to_string());
            Event::Then(
                false,
                Box::new(move |s, tx| {
                    if !s.context_settings_open() || s.insight.sequence != sequence {
                        return;
                    }
                    s.insight.busy = false;
                    if let Err(e) = result {
                        s.insight.note = e;
                        return;
                    }
                    s.insight.editing = None;
                    s.insight.edit.clear();
                    s.note = Some(
                        if editor.file.is_some() {
                            "File saved"
                        } else if value.trim().is_empty() {
                            "Memory removed"
                        } else {
                            "Memory saved"
                        }
                        .into(),
                    );
                    if editor.file.is_some_and(|f| f.skill) {
                        s.reload_catalogs(tx);
                    }
                    s.read_input(Tab::Library, Input::Show(Tab::Library));
                    tx.focus("field", false);
                }),
            )
        }) {
            state.busy = false;
            state.note = e.to_string();
        }
    }

    pub(super) fn source_action(&self, title: El, item: &Section) -> El {
        let c = self.data.colors;
        let browse = |label, filter| {
            named(
                "input-browse",
                label,
                Icon::Catalog,
                c,
                act(Input::Browse(filter)),
            )
        };
        let title = self.removal_button(title, item);
        let action = match (self.insight.tab, item.item.name.as_str()) {
            (Tab::Library, _) if item.source.as_ref().is_some_and(|f| f.readonly.is_some()) => {
                return title;
            }
            (Tab::Library, _) => named("input-edit", "Edit", Icon::Edit, c, act(Input::Edit)),
            (_, "Shared memory") => browse("Memory", Filter::Memory),
            (_, "Skill overview" | "Skills") => browse("Skills", Filter::Skills),
            (Tab::Sources, name) if std::path::Path::new(name).is_absolute() => named(
                "input-rules",
                "Open file",
                Icon::File,
                c,
                act(Input::RulesFile),
            ),
            (_, "MCP servers" | "MCP overview" | "CozyCode tools") => named(
                "input-mcp",
                "Manage",
                Icon::Settings,
                c,
                act(Input::Servers),
            ),
            (_, "Actions" | "Action overview") => named(
                "input-actions",
                "Actions",
                Icon::Actions,
                c,
                crate::Action::Show(Panel::Actions),
            ),
            (_, "Tasks") => named(
                "input-tasks",
                "Tasks",
                Icon::Tasks,
                c,
                crate::Action::Show(Panel::Tasks),
            ),
            _ => return title,
        };
        title.child(action)
    }

    fn removal_button(&self, title: El, item: &Section) -> El {
        let c = self.data.colors;
        if item
            .source
            .as_ref()
            .is_some_and(|file| !file.removals().is_empty())
        {
            title.child(crate::controls::small(
                "input-remove",
                "Remove skill",
                Icon::Trash,
                c,
                act(Input::RemoveSkill),
            ))
        } else {
            title
        }
    }

    pub(super) fn library_list(&self, mut body: El, mut list: El) -> El {
        let state = &self.insight;
        let c = self.data.colors;
        let Some(sheet) = &state.sheet else {
            return body.child(list);
        };
        let query = self.field.text.trim().to_lowercase();
        let rows = sheet
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| r.matches(state.filter, &query));
        body = body.child(
            row()
                .h(34.)
                .child(self.finder("Search names, paths and contents")),
        );
        list = self.add_memory_buttons(list);
        let mut count = 0usize;
        let mut seen = std::collections::BTreeSet::new();
        for (i, item) in rows {
            if item.kind() == Filter::Skills && !seen.insert(item.item.name.to_lowercase()) {
                continue;
            }
            count = count.saturating_add(1);
            let entry = self.library_row(i, item);
            list = list.child(if item.kind() == Filter::Skills {
                self.skill_actions(i, item, entry)
            } else {
                entry
            });
        }
        if count == 0 {
            list = list.child(text("No matching entries").font(LABEL).color(c.muted));
        }
        body.child(list).child(
            text(format!(
                "{count} {}  ·  Local sources for future requests",
                if count == 1 { "entry" } else { "entries" }
            ))
            .font(CAPTION)
            .color(c.muted),
        )
    }

    fn add_memory_buttons(&self, mut list: El) -> El {
        let state = &self.insight;
        let c = self.data.colors;
        if state.filter == Filter::Memory {
            if state.learning {
                list = list.child(row().gap(6.).children(
                    ["Preference", "Knowledge"].into_iter().map(|name| {
                        named(
                            format!("add-{name}"),
                            name,
                            Icon::Add,
                            c,
                            act(Input::Add(name)),
                        )
                    }),
                ));
            } else {
                list = list.child(named(
                    "memory-enable",
                    "Shared learning is off. Open Sharing",
                    Icon::Settings,
                    c,
                    act(Input::Show(Tab::Manage)),
                ));
            }
        }
        list
    }

    pub(super) fn source_choices(&self, item: &Section) -> Option<El> {
        let c = self.data.colors;
        let sheet = self.insight.sheet.as_ref()?;
        let copies = sheet.copies.get(&item.item.name.to_lowercase())?;
        if copies.len() < 2 {
            return None;
        }
        let mut line = row().gap(6.).flex_wrap().center_y();
        for (n, &i) in copies.iter().enumerate() {
            let other = sheet.rows.get(i)?;
            let file = other.source.as_ref()?;
            let label = format!("{} · {}", n.saturating_add(1), file.scope);
            let active = self.insight.open == Some(i);
            line = line.child(
                button(
                    format!("input-copy-{i}"),
                    label.clone(),
                    c,
                    act(Input::Open(i)),
                )
                .h(28.)
                .fill(c.text.alpha(if active { 0.10 } else { 0.03 }))
                .child(
                    text(label)
                        .font(CAPTION)
                        .color(if active { c.text } else { c.muted }),
                ),
            );
        }
        Some(line)
    }

    fn library_row(&self, i: usize, item: &Section) -> El {
        let c = self.data.colors;
        let icon = match item.kind() {
            Filter::Skills => Icon::Skill,
            Filter::Rules => Icon::File,
            Filter::Memory => Icon::Bookmark,
        };
        let name = &item.item.name;
        let scope = item.source.as_ref().map_or("Shared", |f| f.scope.as_str());
        let copies = self
            .insight
            .sheet
            .as_ref()
            .filter(|_| item.kind() == Filter::Skills)
            .and_then(|s| s.copies.get(&name.to_lowercase()))
            .map_or(0, Vec::len);
        let scope = if copies > 1 {
            format!("{scope} +{}", copies.saturating_sub(1))
        } else {
            scope.to_owned()
        };
        button(
            format!("input-row-{i}"),
            format!("{name}, {scope}"),
            c,
            act(Input::Open(i)),
        )
        .w_full()
        .h(52.)
        .gap(12.)
        .child(icon.draw(17., c.muted))
        .child(self.library_words(item, scope))
        .child(
            text(if copies > 1 {
                "Choose source".into()
            } else if item.source.as_ref().is_some_and(Source::bundled) {
                "Bundled".into()
            } else if let Some(file) = item.source.as_ref().filter(|f| f.skill) {
                let count = file.installations().count();
                match count {
                    0 => String::new(),
                    1 => "1 install".into(),
                    _ => format!("{count} installs"),
                }
            } else {
                format!("{} tokens", item.ids.len())
            })
            .font(CAPTION)
            .color(c.muted),
        )
        .child(Icon::Chevron.draw(14., c.muted))
    }

    fn skill_actions(&self, i: usize, item: &Section, entry: El) -> El {
        let c = self.data.colors;
        let mut line = row()
            .w_full()
            .center_y()
            .gap(6.)
            .child(entry.grow(1.).shrink().min_w(0.).w(0.));
        if item
            .source
            .as_ref()
            .is_some_and(|f| f.bundled() || f.installations().next().is_some())
        {
            line = line
                .child(self.shared_tool_switch(omarchycode::tools::Kind::Skill, &item.item.name));
        }
        if item.source.as_ref().is_some_and(Source::bundled) {
            return line;
        }
        if self.insight.removal_sources(i, true).is_empty() {
            line = line.child(crate::controls::small(
                format!("managed-skill-{i}"),
                "View managed source",
                Icon::Info,
                c,
                act(Input::Open(i)),
            ));
        } else {
            line = line.child(crate::controls::small(
                format!("remove-row-{i}"),
                "Remove skill",
                Icon::Trash,
                c,
                act(Input::RemoveRow(i)),
            ));
        }
        line
    }

    fn library_words(&self, item: &Section, scope: String) -> El {
        let c = self.data.colors;
        let name = &item.item.name;
        col()
            .gap(2.)
            .min_w(0.)
            .grow(1.)
            .child(
                row()
                    .center_y()
                    .gap(8.)
                    .child(
                        text(name.clone())
                            .font(TITLE)
                            .color(c.text)
                            .min_w(0.)
                            .shrink()
                            .truncate(),
                    )
                    .child(text(scope).font(CAPTION).color(c.muted)),
            )
            .child(
                text(item.subtitle(&self.field.text.trim().to_lowercase()))
                    .font(CAPTION)
                    .color(c.muted)
                    .truncate(),
            )
    }

    pub(super) fn library_editor(&self, editor: &Editor) -> El {
        let c = self.data.colors;
        let state = &self.insight;
        let file = editor.file.is_some();
        let hint = editor.file.as_ref().map_or_else(
            || "Shared memory · Clear the text to remove an entry.".into(),
            |f| f.path().display().to_string(),
        );
        let field = text_input(&state.edit, if file { CODE } else { LABEL })
            .key("input-change")
            .label("Edit context source")
            .w_full()
            .wrap_anywhere()
            .max_len(MAX_FILE)
            .color(c.text)
            .on_edit(|s: &mut Self| &mut s.insight.edit)
            .disabled(state.busy || editor.discard);
        let field = if file { field } else { field.single_line() };
        let mut body = col()
            .grow(1.)
            .min_h(0.)
            .gap(10.)
            .child(
                text(editor.name.clone())
                    .font(TITLE)
                    .color(c.text)
                    .truncate(),
            )
            .child(
                text(hint)
                    .font(CAPTION)
                    .color(c.muted)
                    .wrap_anywhere()
                    .selectable(true),
            )
            .child(
                scroll("library-editor")
                    .padding(12.)
                    .fill(c.surface)
                    .radius(c.soft(10.))
                    .border(1., c.line)
                    .child(field),
            );
        if !state.note.is_empty() {
            body = body.child(text(state.note.clone()).font(LABEL).color(c.text).wrap());
        }
        self.editor_actions(editor, body)
    }

    fn edit_size(&self, editor: &Editor) -> String {
        let state = &self.insight;
        let draft = &state.edit.text;
        if editor.file.is_some() {
            return format!("{} words", draft.split_whitespace().count());
        }
        let entries = state
            .sheet
            .iter()
            .flat_map(|s| &s.rows)
            .filter(|r| {
                r.source.is_none() && r.item.name == editor.name && r.item.body != editor.original
            })
            .map(|r| r.item.body.as_str())
            .chain([draft.trim()])
            .filter(|v| !v.is_empty())
            .collect::<Vec<_>>();
        let used = entries.join("\n§\n").chars().count();
        let limit = if editor.name == "Preference" {
            1375
        } else {
            2200
        };
        format!("{used} / {limit} characters")
    }

    fn editor_actions(&self, editor: &Editor, body: El) -> El {
        let c = self.data.colors;
        let state = &self.insight;
        let file = editor.file.is_some();
        let bar = row().gap(8.).center_y().flex_wrap();
        if editor.discard {
            return body.child(
                bar.child(named(
                    "input-discard",
                    "Discard changes",
                    Icon::Trash,
                    c,
                    act(Input::Discard),
                ))
                .child(primary(
                    "input-resume",
                    "Keep editing",
                    c,
                    act(Input::Resume),
                )),
            );
        }
        let value = &state.edit.text;
        let empty = value.trim().is_empty();
        let label = if state.busy {
            "Saving…"
        } else if !file && empty && !editor.original.is_empty() {
            "Remove entry"
        } else {
            "Save changes"
        };
        let disabled =
            state.busy || *value == editor.original || empty && editor.original.is_empty();
        body.child(
            bar.child(
                text(self.edit_size(editor))
                    .font(CAPTION)
                    .color(c.muted)
                    .grow(1.),
            )
            .child(
                named("input-cancel", "Cancel", Icon::X, c, act(Input::Cancel))
                    .disabled(state.busy),
            )
            .child(primary("input-save", label, c, act(Input::Save)).disabled(disabled)),
        )
    }
}

impl Studio {
    fn delete_skill(&mut self, all: bool) {
        let state = &mut self.insight;
        let Some(removal) = state.removal else { return };
        let sources: Vec<_> = if all && removal.from_list && removal.installation.is_none() {
            state.agent_sources().into_iter().cloned().collect()
        } else if !all && removal.installation.is_some() {
            state
                .current()
                .and_then(|r| r.source.clone())
                .into_iter()
                .collect()
        } else {
            return;
        };
        if sources.is_empty() {
            return;
        }
        let seq = state.sequence;
        state.busy = true;
        self.ask_still(
            move |_| match (removal.installation, sources.first()) {
                (Some(index), Some(file)) => file.remove(index),
                _ => Source::remove_from_agents(&sources),
            },
            move |s, result, tx| {
                if s.insight.sequence != seq {
                    return;
                }
                s.insight.busy = false;
                match result {
                    Err(e) if !all => {
                        s.insight.note = e.to_string();
                        return;
                    }
                    Err(e) => s.note = Some(e.to_string()),
                    Ok(()) => s.note = Some("Skill removed".into()),
                }
                s.reload_catalogs(tx);
                s.read_input(Tab::Library, Input::Show(Tab::Library));
            },
        );
    }

    pub(super) fn remove_skill_view(&self, name: &str, file: &Source, removal: Removal) -> El {
        let c = self.data.colors;
        let state = &self.insight;
        let mut list = scroll("skill-installs").gap(12.);
        let caption = |s: String| text(s).font(LABEL).color(c.muted).wrap_anywhere();
        let mut body = col().grow(1.).gap(12.).min_h(0.).child(
            text(format!("Remove {name}?"))
                .font(TITLE)
                .color(c.text)
                .wrap_anywhere(),
        );
        let mut footer = row().center_y().gap(8.).child(
            named("keep-skill", "Cancel", Icon::X, c, act(Input::KeepSkill)).disabled(state.busy),
        );
        if let Some(item) = removal.installation.and_then(|i| file.removals().get(i)) {
            let (label, why) = if item.is_link() {
                (
                    "Remove link",
                    "Only this link will be removed. The source stays intact. Local sync will skip this installation.",
                )
            } else {
                (
                    "Delete file",
                    "Delete SKILL.md from disk. Every harness linked to this file loses the skill. Supporting files stay in place.",
                )
            };
            list = list
                .child(text(file.scope.clone()).font(LABEL).color(c.text))
                .child(caption(why.into()))
                .child(caption(item.path().display().to_string()));
            footer = footer.child(
                primary("confirm-remove", label, c, act(Input::ConfirmRemoval))
                    .disabled(state.busy),
            );
        } else {
            if removal.from_list && !state.agent_sources().is_empty() {
                body = body.child(self.remove_all_skills(footer));
                footer = row();
                list = list.child(caption("Or review one installation".into()));
            } else {
                list = list.child(caption("Choose an installation to remove.".into()));
            }
            if let Some(index) = state.open {
                for (source, f) in state.removal_sources(index, removal.from_list) {
                    list = self.installation_list(list, source, f);
                }
            }
        }
        if !state.note.is_empty() {
            body = body.child(caption(state.note.clone()));
        }
        body.child(list.child(footer))
    }

    fn remove_all_skills(&self, footer: El) -> El {
        let c = self.data.colors;
        let state = &self.insight;
        let sources = state.agent_sources();
        let installs: Vec<_> = sources.iter().flat_map(|f| f.installations()).collect();
        let files = installs.iter().filter(|i| !i.is_link()).count();
        let agents = installs
            .iter()
            .map(|item| item.agent())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
            .join(", ");
        let effect = match files {
            0 => "Linked sources stay intact.".into(),
            1 => "One file will be renamed to SKILL.md.disabled.".into(),
            _ => format!("{files} files will be renamed to SKILL.md.disabled."),
        };
        let note = format!("{agents}\n{effect} Project and managed files stay in place.");
        col()
            .gap(10.)
            .child(text(note).font(LABEL).color(c.muted).wrap())
            .child(
                footer.flex_wrap().child(
                    primary(
                        "confirm-skill-agents",
                        "Remove from all agents",
                        c,
                        act(Input::RemoveFromAgents),
                    )
                    .disabled(state.busy),
                ),
            )
    }

    fn installation_list(&self, mut list: El, source: usize, file: &Source) -> El {
        let c = self.data.colors;
        let caption = |s: String| text(s).font(LABEL).color(c.muted).wrap_anywhere();
        for (i, item) in file.removals().iter().enumerate() {
            let path = item.path().display().to_string();
            let scope =
                if item.agent() == "Local" || item.agent() == file.scope || file.scope == "Project"
                {
                    file.scope.clone()
                } else {
                    format!("{} · {}", item.agent(), file.scope)
                };
            let label = if item.is_link() {
                "Review link"
            } else {
                "Review file"
            };
            list = list.child(
                row()
                    .center_y()
                    .gap(10.)
                    .child(
                        col()
                            .grow(1.)
                            .min_w(0.)
                            .gap(3.)
                            .child(text(scope).font(LABEL).color(c.text))
                            .child(caption(path)),
                    )
                    .child(named(
                        format!("remove-skill-{source}-{i}"),
                        label,
                        Icon::Chevron,
                        c,
                        act(Input::ChooseRemoval(source, i)),
                    )),
            );
        }
        list
    }
}
