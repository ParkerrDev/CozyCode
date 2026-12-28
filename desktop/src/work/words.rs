//! What a tool call did, in the words of T3 Code's work log.
use crate::controls::Icon;
use omarchycode::{Tool, ToolState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Sort {
    Run,
    Read,
    View,
    Shot,
    List,
    Search,
    Web,
    Open,
    Edit,
    Create,
    Delete,
    Agent,
    Plan,
    Note,
    Other,
}

impl Sort {
    pub fn of(name: &str) -> Self {
        match name {
            "Shell" | "shell" | "sh" | "Bash" | "bash" => Self::Run,
            "Read" | "read" | "read_file" => Self::Read,
            "View image" | "view_image" | "viewImage" | "open_image" => Self::View,
            "screenshot"
            | "browser_screenshot"
            | "take_screenshot"
            | "browser_take_screenshot"
            | "screen_capture" => Self::Shot,
            "List files" | "ls" | "LS" | "list" => Self::List,
            "Search" | "Glob" | "glob" | "Grep" | "grep" | "search" => Self::Search,
            "Web search" | "WebSearch" | "websearch" => Self::Web,
            "WebFetch" | "webfetch" => Self::Open,
            "Edit file" | "File changes" | "Edit" | "MultiEdit" | "NotebookEdit" | "edit"
            | "apply_patch" | "patch" => Self::Edit,
            "Create file" | "Write" | "write" => Self::Create,
            "Delete file" => Self::Delete,
            "Subagent" | "subagent" | "Agent" | "Task" | "task" => Self::Agent,
            "TodoWrite" | "todowrite" | "Update plan" => Self::Plan,
            omarchycode::NOTE => Self::Note,
            _ => Self::Other,
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Self::Run => Icon::Terminal,
            Self::Read | Self::View | Self::Shot => Icon::Eye,
            Self::List => Icon::Folder,
            Self::Search | Self::Web => Icon::Search,
            Self::Open => Icon::Link,
            Self::Edit | Self::Create | Self::Delete => Icon::SquarePen,
            Self::Agent => Icon::People,
            Self::Plan => Icon::Organize,
            Self::Note => Icon::Sparkle,
            Self::Other => Icon::Wrench,
        }
    }

    fn verb(self, running: bool) -> &'static str {
        match (self, running) {
            (Self::Run, false) => "Ran",
            (Self::Run, true) => "Running",
            (Self::View, true) => "Viewing",
            (Self::View, false) => "Viewed",
            (Self::Shot, true) => "Taking a screenshot",
            (Self::Shot, false) => "Took a screenshot",
            (Self::Read, false) => "Read",
            (Self::Read, true) => "Reading",
            (Self::List, false) => "Listed files",
            (Self::List, true) => "Listing files",
            (Self::Search, false) => "Searched",
            (Self::Search, true) => "Searching",
            (Self::Web, false) => "Searched the web",
            (Self::Web, true) => "Searching the web",
            (Self::Open, false) => "Opened",
            (Self::Open, true) => "Opening",
            (Self::Edit, false) => "Edited",
            (Self::Edit, true) => "Editing",
            (Self::Create, false) => "Wrote",
            (Self::Create, true) => "Writing",
            (Self::Delete, false) => "Deleted",
            (Self::Delete, true) => "Deleting",
            (Self::Agent, _) => "Subagent",
            (Self::Plan, _) => "Updated the plan",
            (Self::Note, _) => "Said",
            (Self::Other, _) => "Used",
        }
    }

    /// The verb and what it was about. A call that failed still names what it tried.
    pub fn words(self, tool: &Tool) -> (String, String) {
        let done = tool.state == ToolState::Completed;
        let verb = if done || tool.state == ToolState::Running {
            self.verb(!done).to_owned()
        } else {
            self.attempt().to_owned()
        };
        let asked = tool.body.input.lines().next().unwrap_or_default().trim();
        // Exit codes have their own place in the row.
        let detail = tool
            .detail
            .split(" · ")
            .find(|part| !part.starts_with("Exit "))
            .unwrap_or_default();
        let object = match self {
            Self::Run if asked.is_empty() => "a command".to_owned(),
            Self::Run | Self::Search | Self::Web | Self::Open => asked.to_owned(),
            Self::Agent if !asked.is_empty() => asked.to_owned(),
            Self::Shot => String::new(),
            Self::View => asked
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or("image")
                .to_owned(),
            Self::Plan => steps(&tool.body.input),
            Self::Other if detail.is_empty() => tool.name.clone(),
            Self::Other => format!("{} · {detail}", tool.name),
            _ if detail.is_empty() => asked.rsplit('/').next().unwrap_or_default().to_owned(),
            _ => detail.to_owned(),
        };
        (verb, object)
    }

    fn attempt(self) -> &'static str {
        match self {
            Self::Run => "Command",
            Self::Read => "Read",
            Self::View => "View",
            Self::Shot => "Screenshot",
            Self::List => "List files",
            Self::Search => "Search",
            Self::Web => "Web search",
            Self::Open => "Open",
            Self::Edit => "Edit",
            Self::Create => "Write",
            Self::Delete => "Delete",
            Self::Agent => "Subagent",
            Self::Plan => "Plan",
            Self::Note => "Said",
            Self::Other => "Tool",
        }
    }
}

/// "2 of 5 done" for a list of steps.
fn steps(plan: &str) -> String {
    let total = plan.lines().count();
    let done = plan.lines().filter(|line| line.starts_with('✓')).count();
    if total == 0 {
        String::new()
    } else {
        format!("{done} of {total} done")
    }
}

/// How many different files these calls were about.
fn files(run: &[&Tool]) -> usize {
    let mut names: Vec<&str> = Vec::new();
    let mut unnamed = 0_usize;
    for tool in run {
        let asked = tool.body.input.lines().next().unwrap_or_default();
        match (asked, tool.detail.as_str()) {
            ("", "") => unnamed = unnamed.saturating_add(1),
            ("", name) | (name, _) => names.push(name),
        }
    }
    names.sort_unstable();
    names.dedup();
    names.len().saturating_add(unnamed)
}

fn clause(sort: Sort, run: &[&Tool]) -> String {
    let some = |n: usize, one: &str| {
        let plural = if n == 1 { "" } else { "s" };
        format!("{n} {one}{plural}")
    };
    let n = run.len();
    match sort {
        Sort::Run => format!("Ran {}", some(n, "command")),
        Sort::View => format!("Viewed {}", some(n, "image")),
        Sort::Shot => format!("Took {}", some(n, "screenshot")),
        Sort::Read => format!("Read {}", some(files(run), "file")),
        Sort::Edit | Sort::Create | Sort::Delete => format!("Changed {}", some(files(run), "file")),
        Sort::List => "Listed files".into(),
        Sort::Search => format!("Searched {}", some(n, "time")),
        Sort::Web => format!("Searched the web {}", some(n, "time")),
        Sort::Open => format!("Opened {}", some(n, "page")),
        Sort::Agent => format!("Ran {}", some(n, "subagent")),
        Sort::Plan => "Updated the plan".into(),
        Sort::Note | Sort::Other => format!("Used {}", some(n, "tool")),
    }
}

/// One line for the calls between two messages, as T3 Code words it: the two
/// things that matter most, and how much else there was.
pub(super) fn summary(run: &[Tool]) -> (Icon, String) {
    let mut kinds: Vec<(Sort, Vec<&Tool>)> = Vec::new();
    for tool in run {
        let sort = match Sort::of(&tool.name) {
            Sort::Create | Sort::Delete => Sort::Edit,
            sort => sort,
        };
        match kinds.iter_mut().find(|(kind, _)| *kind == sort) {
            Some((_, calls)) => calls.push(tool),
            None => kinds.push((sort, vec![tool])),
        }
    }
    let icon = match kinds.as_slice() {
        [(sort, _)] => sort.icon(),
        _ => Sort::Other.icon(),
    };
    let weight = |sort: Sort| match sort {
        Sort::Run | Sort::Edit | Sort::Agent => 0_u8,
        Sort::Other | Sort::Plan | Sort::Note => 2,
        _ => 1,
    };
    let mut picked: Vec<usize> = (0..kinds.len()).collect();
    picked.sort_by_key(|at| kinds.get(*at).map(|(sort, _)| weight(*sort)));
    picked.truncate(2);
    picked.sort_unstable();
    let shown: Vec<_> = picked.iter().filter_map(|at| kinds.get(*at)).collect();
    let mut clauses: Vec<String> = shown.iter().map(|(s, calls)| clause(*s, calls)).collect();
    let told = shown
        .iter()
        .fold(0_usize, |sum, (_, calls)| sum.saturating_add(calls.len()));
    let others = run.len().saturating_sub(told);
    if others > 0 {
        let plural = if others == 1 { "" } else { "s" };
        clauses.push(format!("Performed {others} other action{plural}"));
    }
    (icon, sentence(clauses))
}

fn sentence(clauses: Vec<String>) -> String {
    let mut clauses: Vec<String> = clauses
        .into_iter()
        .enumerate()
        .map(|(at, clause)| match clause.split_at_checked(1) {
            Some((first, rest)) if at > 0 => format!("{}{rest}", first.to_lowercase()),
            _ => clause,
        })
        .collect();
    let last = clauses.pop().unwrap_or_default();
    match clauses.as_slice() {
        [] => last,
        [one] => format!("{one} and {last}"),
        more => format!("{}, and {last}", more.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_say_the_most_important_things_first() {
        let call = |name: &str, input: &str| Tool::new(name, ToolState::Completed).carry(input, "");
        let said = |run: &[Tool]| summary(run).1;
        let commands = [call("Bash", "ls"), call("Bash", "ls"), call("Bash", "pwd")];
        assert_eq!(said(&commands), "Ran 3 commands");
        let files = [call("Read", "/a.rs"), call("Read", "/a.rs")];
        assert_eq!(said(&files), "Read 1 file");
        let mixed = [
            call("Read", "/a.rs"),
            call("Grep", "x"),
            call("Edit", "/a.rs"),
            call("Write", "/b.rs"),
            call("Bash", "ls"),
        ];
        assert_eq!(
            said(&mixed),
            "Changed 2 files, ran 1 command, and performed 2 other actions"
        );
        let two = [call("Read", "/a.rs"), call("Bash", "ls")];
        assert_eq!(said(&two), "Read 1 file and ran 1 command");
    }

    #[test]
    fn rows_say_what_happened() {
        let words = |name: &str, state, detail: &str, input: &str| {
            let tool = Tool::new(name, state).describe(detail).carry(input, "");
            Sort::of(name).words(&tool)
        };
        let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        assert_eq!(
            words("Bash", ToolState::Completed, "", "cargo test\n--all"),
            pair("Ran", "cargo test")
        );
        assert_eq!(
            words("Shell", ToolState::Failed, "Exit 1", ""),
            pair("Command", "a command")
        );
        assert_eq!(
            words("Read", ToolState::Running, "", "/a/b.rs"),
            pair("Reading", "b.rs")
        );
        assert_eq!(
            words("TodoWrite", ToolState::Completed, "", "✓ a\n◉ b"),
            pair("Updated the plan", "1 of 2 done")
        );
        assert_eq!(
            words("deploy", ToolState::Completed, "netlify", ""),
            pair("Used", "deploy · netlify")
        );
    }
}
