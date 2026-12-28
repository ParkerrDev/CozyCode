//! Projects, the window, this computer and shared actions.
use super::{Server, threads::now};
use crate::{Result, actionshell::ActionShell, check, rpc::invalid};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::Write;

const REQUEST: &str = "show.json";
/// A window that opens later starts with what it was left with.
const FRESH: i64 = 20;
/// The window's pages, in the words a person would use.
pub const PAGES: [&str; 32] = [
    "scores",
    "usage",
    "pull_requests",
    "issues",
    "tasks",
    "prompts",
    "actions",
    "file_history",
    "presets",
    "storage",
    "activity",
    "agent_chat",
    "typed",
    "market",
    "extensions",
    "new_thread",
    "organize_threads",
    "settings",
    "settings:providers",
    "settings:models",
    "settings:general",
    "settings:appearance",
    "settings:chat",
    "settings:usage",
    "settings:voice",
    "settings:shortcuts",
    "settings:devices",
    "settings:access",
    "settings:passwords",
    "settings:two_factor",
    "settings:skills",
    "settings:diagnostics",
];

/// What an agent asked the window to show.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Show {
    /// Shown side by side, up to four.
    pub threads: Vec<i64>,
    pub page: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub organizer_request: Option<String>,
    pub at: i64,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Task {
    Create,
    Rename,
    Identity,
    Relocate,
    ChangeFolder,
    AddFolder,
    /// Takes the project and its conversations out of CozyCode.
    Remove,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Edit {
    change: Task,
    project: Option<i64>,
    name: Option<String>,
    folder: Option<String>,
    previous_folder: Option<String>,
    icon: Option<String>,
    name_from: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Look {
    programs: Option<usize>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Deed {
    #[default]
    List,
    Run,
    Save,
    Remove,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Act {
    #[serde(rename = "do")]
    deed: Deed,
    name: Option<String>,
    /// What to ask for, in the words of one of its ways to say it.
    say: Option<String>,
    run: Option<String>,
}

fn needed<'a>(value: Option<&'a String>, what: &str) -> Result<&'a str> {
    value
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| crate::Error::Invalid(format!("Give the {what}")))
}

impl crate::Store {
    /// Lets open windows know that something changed. They watch the folder,
    /// and a database in use by an agent does not always show it.
    pub(crate) fn touch(&self) -> Result<()> {
        std::fs::write(self.directory().join("changed"), now().to_string())?;
        Ok(())
    }

    /// Leaves a request for the window that sees it first.
    /// # Errors
    /// Reports a workspace that cannot be written.
    pub fn ask_window(&self, show: &Show) -> Result<()> {
        let mut temp = tempfile::NamedTempFile::new_in(self.directory())?;
        temp.write_all(&serde_json::to_vec(show)?)?;
        temp.persist(self.directory().join(REQUEST))
            .map_err(|e| e.error)?;
        Ok(())
    }

    /// Takes the request, so no other window follows it too.
    #[must_use]
    pub fn asked_to_show(&self) -> Option<Show> {
        let path = self.directory().join(REQUEST);
        let mine = path.with_extension(format!("{}.taken", std::process::id()));
        std::fs::rename(&path, &mine).ok()?;
        let raw = std::fs::read(&mine);
        std::fs::remove_file(&mine).ok();
        let show: Show = serde_json::from_slice(&raw.ok()?).ok()?;
        (now().saturating_sub(show.at) <= FRESH).then_some(show)
    }
}

impl Server<'_> {
    fn project_identity(&self, id: i64, edit: &Edit) -> Result<Value> {
        use crate::identity::{Change, Subject};
        check(
            edit.name.is_some() || edit.name_from.is_some() || edit.icon.is_some(),
            "Give a name, name_from or icon",
        )?;
        let change = Change {
            name: edit.name.as_deref(),
            from: edit.name_from.as_deref(),
            icon: edit.icon.as_deref(),
        };
        let details = self.store.set_identity(Subject::Project(id), &change)?;
        self.store.refresh_identities()?;
        Ok(json!({"project":id, "identity":details, "done":true}))
    }

    fn edited_project(&self, args: &Edit) -> Result<crate::Project> {
        let id = match (args.project, self.here, args.change) {
            (Some(id), _, _) => id,
            (None, Some(here), Task::Identity | Task::Rename | Task::Relocate) => {
                self.store.thread_by_id(here)?.project
            }
            _ => return Err(invalid("Say which project")),
        };
        self.store
            .snapshot()?
            .projects
            .into_iter()
            .find(|p| p.id == id)
            .ok_or_else(|| invalid("That project is not in this workspace"))
    }

    pub(super) fn update_project(&self, args: &Edit) -> Result<Value> {
        let name = || needed(args.name.as_ref(), "name");
        let folder = || needed(args.folder.as_ref(), "folder");
        check(
            matches!(args.change, Task::Rename | Task::Identity)
                || (args.icon.is_none() && args.name_from.is_none()),
            "Use identity for icon or name_from",
        )?;
        if matches!(args.change, Task::Create) {
            let folder = folder()?.to_owned();
            let last = folder.rsplit('/').find(|p| !p.is_empty());
            let name = args.name.as_deref().or(last).unwrap_or("Project");
            let id = self.store.project(name, std::slice::from_ref(&folder))?;
            return Ok(json!({"project": id, "name": name}));
        }
        let project = self.edited_project(args)?;
        let id = project.id;
        match args.change {
            Task::Identity | Task::Rename => return self.project_identity(id, args),
            Task::Relocate => {
                let old = args
                    .previous_folder
                    .as_ref()
                    .or_else(|| project.roots.first())
                    .ok_or_else(|| invalid("Missing project folder"))?;
                let done = self.store.relocate_folder(id, old, folder()?)?;
                self.store.refresh_identities()?;
                return Ok(json!({"project":id,"done":done,"after_turns":!done}));
            }
            Task::ChangeFolder => {
                self.free()?;
                check(
                    !self.store.is_scratch(&project),
                    "Chats has no project folder to replace",
                )?;
                self.store
                    .edit_project(&project, &project.name, folder()?)?;
            }
            Task::AddFolder => {
                check(
                    !self.store.is_scratch(&project),
                    "Keep Chats outside project folders",
                )?;
                self.store.add_root(id, folder()?)?;
            }
            Task::Remove => {
                check(
                    name()? == project.name,
                    "The name does not match that project. Removing it deletes its conversations.",
                )?;
                self.store.remove_project(id)?;
            }
            Task::Create => (),
        }
        Ok(json!({"project": id, "done": true}))
    }

    pub(super) fn show_in_window(&self, mut show: Show) -> Result<Value> {
        check(
            show.threads.len() <= 4 && (!show.threads.is_empty() || show.page.is_some()),
            "Give one to four threads, or a page",
        )?;
        for id in &show.threads {
            self.store.thread_by_id(*id)?;
        }
        if let Some(page) = &show.page {
            let known = PAGES.contains(&page.as_str());
            check(known, &format!("Pages: {}", PAGES.join(", ")))?;
        }
        if let Some(request) = &show.organizer_request {
            check(
                show.page.as_deref() == Some("organize_threads") && request.len() <= 4096,
                "Use organizer_request only with organize_threads, up to 4 KiB",
            )?;
            crate::store::validate(request)?;
        }
        show.at = now();
        self.store.ask_window(&show)?;
        Ok(json!({"asked": true}))
    }

    pub(super) fn machine(&self, args: &Look) -> Result<Value> {
        let state = crate::machine::machine(args.programs.unwrap_or(8))?;
        let mut out = serde_json::to_value(state)?;
        if let Some(map) = out.as_object_mut() {
            let running = self.status()?;
            let threads = running.get("running").cloned().unwrap_or_default();
            map.insert("running_threads".into(), threads);
        }
        Ok(out)
    }

    pub(super) fn actions(&self, args: &Act) -> Result<Value> {
        let shell = ActionShell::installed()
            .ok_or_else(|| invalid("Actions need ActionShell, which is not installed"))?;
        if !matches!(args.deed, Deed::List) {
            self.free()?;
        }
        match args.deed {
            Deed::List => Ok(shell
                .list()?
                .iter()
                .map(|a| json!({"name": a.name, "ways_to_say_it": a.says, "made_here": a.own}))
                .collect()),
            Deed::Run => {
                let said = shell.run_words(needed(args.say.as_ref(), "words to say")?)?;
                Ok(json!({"answer": said}))
            }
            Deed::Save => {
                let say = needed(args.say.as_ref(), "words to say")?;
                let run = needed(args.run.as_ref(), "command to run")?;
                let name = args.name.as_deref();
                Ok(json!({"saved": shell.save(name, say, run)?}))
            }
            Deed::Remove => {
                let name = needed(args.name.as_ref(), "name")?;
                let own = shell.list()?.iter().any(|a| a.own && a.name == name);
                check(own, "Only actions made in CozyCode can be removed here")?;
                shell.remove(name)?;
                Ok(json!({"removed": name}))
            }
        }
    }
}
