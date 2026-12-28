//! What every format reader does with what it finds: count a tool call and
//! the skill files it reads, give a result its bytes, note a skill tool's
//! call, the names a person typed, and a tool's definition.

use crate::tally::{Kind, Pending, Tally};
use crate::text::{self, Access};

/// Where one transcript's events go.
#[derive(Debug, Default)]
pub struct Sink {
    pub tally: Tally,
    pub pending: Pending,
}

/// One tool call as a format reader sees it.
#[derive(Debug, Clone, Copy)]
pub struct Call<'a> {
    /// The tool, as the harness spelled it.
    pub name: &'a str,
    /// Its input: JSON, or a script's code.
    pub input: &'a str,
    /// The id its result will carry, where the format has one.
    pub id: Option<&'a str>,
    /// Seconds since the epoch.
    pub at: i64,
    /// Whether `input` is a Code Mode script whose `tools.*` calls are
    /// counted as calls of their own.
    pub script: bool,
}

impl Sink {
    /// Counts a tool call, the tools a script inside it calls, and the files
    /// inside skills it reads; its result is awaited under its id.
    pub fn call(&mut self, call: Call<'_>) {
        let mut rows = Vec::new();
        let mut inner = if call.script {
            text::script_calls(call.input)
        } else {
            Vec::new()
        };
        let spelled_as_script = call.name.starts_with("tools.") || call.name.starts_with("tools[");
        if spelled_as_script {
            inner.extend(text::script_calls(&format!("{}(", call.name)));
        } else if let Some(key) = self.tally.record(Kind::Call, call.name, "", call.at) {
            rows.push(key);
        }
        let mut inner_rows = Vec::new();
        for name in &inner {
            if let Some(key) = self.tally.record(Kind::Call, name, "", call.at) {
                inner_rows.push(key);
            }
        }
        self.reads(call.name, call.input, call.at);
        let waiting = if inner_rows.is_empty() {
            rows
        } else {
            inner_rows
        };
        if let Some(id) = call.id {
            self.pending.wait(id, waiting);
        }
    }

    /// Counts the files inside skills a call to `tool` read.
    fn reads(&mut self, tool: &str, input: &str, at: i64) {
        let reads = match text::access(tool) {
            Access::Read => true,
            Access::Shell => !text::writes(input),
            Access::Other => false,
        };
        if !reads {
            return;
        }
        for (skill, path) in text::skill_files(input) {
            if path == "SKILL.md" {
                self.tally.record(Kind::SkillRead, &skill, "", at);
            } else {
                self.tally.record(Kind::Reference, &skill, &path, at);
            }
        }
    }

    /// Gives the result of call `id`, `bytes` long, to that call.
    pub fn result(&mut self, id: &str, bytes: u64) {
        self.pending.resolve(id, bytes, &mut self.tally);
    }

    /// Counts a call of the harness's skill tool for `skill`.
    pub fn skill_tool(&mut self, skill: &str, at: i64) {
        let skill = skill.trim();
        if !skill.is_empty() {
            self.tally.record(Kind::SkillTool, skill, "", at);
        }
    }

    /// Counts the `/name` and `$name` in what a person typed.
    pub fn prompt(&mut self, text: &str, at: i64) {
        for mention in text::mentions(text) {
            self.tally.record(Kind::Mention, &mention, "", at);
        }
    }

    /// Notes a tool's definition and its length.
    pub fn define(&mut self, name: &str, chars: u64) {
        self.tally.define(name, chars);
    }
}

/// A byte count as a `u64`.
#[must_use]
pub fn len(text: &str) -> u64 {
    u64::try_from(text.len()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tally::Key;

    #[test]
    fn a_script_s_result_goes_to_the_tools_it_called() {
        let mut sink = Sink::default();
        sink.call(Call {
            name: "exec",
            input: "await tools.mcp__steward__memory({}); await tools.exec_command({cmd:'cat /h/.agents/skills/prune/SKILL.md'})",
            id: Some("c1"),
            at: 100,
            script: true,
        });
        sink.result("c1", 60);
        let find = |kind: Kind, name: &str| {
            sink.tally
                .rows()
                .find(|(k, _)| k.kind == kind && k.name == name)
                .map(|(_, cell)| *cell)
        };
        assert_eq!(find(Kind::Call, "exec").unwrap().bytes, 0);
        assert_eq!(find(Kind::Call, "mcp__steward__memory").unwrap().bytes, 30);
        assert_eq!(find(Kind::SkillRead, "prune").unwrap().count, 1);
        let keys: Vec<&Key> = sink.tally.rows().map(|(k, _)| k).collect();
        assert_eq!(keys.len(), 4);
    }
}
