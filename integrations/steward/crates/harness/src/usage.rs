//! The usage report: every harness's tallies matched to MCP servers and
//! skills, counted over the windows, with what each costs in context.

use crate::model::{
    AlwaysOn, ByHarness, ClaudeCounter, Definitions, Harness, HarnessRead, Invocations, Note,
    Reference, SCHEMA, ServerUse, SkillByHarness, SkillCost, SkillUse, ToolUse, UsageReport,
    UsageTotals, Use, Windows,
};
use crate::names::Servers;
use crate::scan::{self, Scanned};
use crate::tally::{self, Cell, Key, Kind, Tally};
use crate::tooldefs;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path};

/// What the report is made from.
pub struct Inputs<'a> {
    pub inventory: &'a skills::Inventory,
    pub scanned: &'a Scanned,
    pub definitions: &'a BTreeMap<String, Definitions>,
    pub servers: &'a Servers,
    pub always_on: Vec<AlwaysOn>,
    pub now: i64,
    pub divisor: u32,
}

/// One server's or tool's use, by harness.
#[derive(Default)]
struct Acc {
    by_harness: BTreeMap<Harness, Use>,
}

impl Acc {
    fn add(&mut self, harness: Harness, age: i64, cell: &Cell) {
        let one = self.by_harness.entry(harness).or_default();
        one.calls.add(age, cell.count);
        one.result_bytes.add(age, cell.bytes);
        one.last_used = one.last_used.max(Some(cell.last));
    }

    fn total(&self, divisor: u64) -> (Use, Vec<ByHarness>) {
        let mut total = Use::default();
        let mut by = Vec::new();
        for (harness, one) in &self.by_harness {
            let mut one = *one;
            one.result_tokens = one.result_bytes.tokens(divisor);
            total.merge(&one);
            by.push(ByHarness {
                harness: *harness,
                usage: one,
            });
        }
        (total, by)
    }
}

/// Every server's and tool's use.
#[derive(Default)]
struct Mcp {
    servers: BTreeMap<String, Acc>,
    tools: BTreeMap<(String, String), Acc>,
}

/// Every skill's invocations, and the files beside it that were read.
#[derive(Default)]
struct Skills {
    by_skill: BTreeMap<String, BTreeMap<Harness, Invocations>>,
    references: BTreeMap<(String, String), u64>,
}

/// Installed skills by every name they answer to.
struct Installed<'a> {
    exact: BTreeMap<String, &'a str>,
    lower: BTreeMap<String, &'a str>,
}

impl<'a> Installed<'a> {
    fn new(inventory: &'a skills::Inventory) -> Self {
        let mut exact = BTreeMap::new();
        let mut lower = BTreeMap::new();
        for skill in &inventory.skills {
            let name = skill.display_name.as_str();
            for key in [&skill.dir_name, &skill.display_name] {
                exact.entry(key.clone()).or_insert(name);
                lower.entry(key.to_lowercase()).or_insert(name);
            }
        }
        Self { exact, lower }
    }

    fn find(&self, name: &str) -> Option<&'a str> {
        self.exact
            .get(name)
            .or_else(|| self.lower.get(&name.to_lowercase()))
            .copied()
    }
}

fn age(now: i64, key: &Key) -> i64 {
    tally::day_of(now).saturating_sub(key.day).max(0)
}

/// The skill a skill tool's argument names: `plugin:skill` is the skill.
fn skill_part(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

fn invoke(entry: &mut Invocations, kind: Kind, age: i64, cell: &Cell) {
    let window = match kind {
        Kind::SkillTool => &mut entry.tool,
        Kind::SkillRead => &mut entry.read,
        _ => &mut entry.mention,
    };
    window.add(age, cell.count);
    entry.total.add(age, cell.count);
    entry.last_used = entry.last_used.max(Some(cell.last));
}

/// One row of a harness's tally, and how many days old it is.
struct Row<'a> {
    harness: Harness,
    key: &'a Key,
    cell: &'a Cell,
    age: i64,
}

/// A tool call: an MCP server's when its name resolves to one.
fn call_row(row: &Row<'_>, inputs: &Inputs<'_>, read: &mut HarnessRead, mcp: &mut Mcp) {
    let (age, cell) = (row.age, row.cell);
    read.tool_calls.add(age, cell.count);
    if let Some((server, tool)) = inputs.servers.resolve(row.harness, &row.key.name) {
        read.mcp_calls.add(age, cell.count);
        mcp.servers
            .entry(server.clone())
            .or_default()
            .add(row.harness, age, cell);
        mcp.tools
            .entry((server, tool))
            .or_default()
            .add(row.harness, age, cell);
    }
}

/// A skill's tool call, `SKILL.md` read, mention or reference read.
fn skill_row(
    row: &Row<'_>,
    installed: &Installed<'_>,
    read: &mut HarnessRead,
    skills: &mut Skills,
) {
    let (key, cell, age) = (row.key, row.cell, row.age);
    let skill = match key.kind {
        Kind::SkillTool | Kind::SkillRead => {
            let name = skill_part(&key.name);
            installed.find(name).unwrap_or(name).to_owned()
        }
        Kind::Mention => {
            let bare = key.name.get(1..).unwrap_or("");
            let bare = bare.strip_prefix("skill:").unwrap_or(bare);
            let Some(skill) = installed.find(skill_part(bare)) else {
                return;
            };
            skill.to_owned()
        }
        Kind::Reference => {
            let skill = installed.find(&key.name).unwrap_or(&key.name).to_owned();
            let reads = skills
                .references
                .entry((skill, key.detail.clone()))
                .or_default();
            *reads = reads.saturating_add(cell.count);
            return;
        }
        Kind::Call | Kind::Definition => return,
    };
    read.skill_invocations.add(age, cell.count);
    let entry = skills
        .by_skill
        .entry(skill)
        .or_default()
        .entry(row.harness)
        .or_default();
    invoke(entry, key.kind, age, cell);
}

/// Reads one harness's tally into the accumulators.
fn take(
    harness: Harness,
    tally: &Tally,
    inputs: &Inputs<'_>,
    installed: &Installed<'_>,
    (mcp, skills): (&mut Mcp, &mut Skills),
) -> HarnessRead {
    let mut read = HarnessRead {
        harness,
        sources: inputs.scanned.sources.get(&harness).copied().unwrap_or(0),
        reread: inputs.scanned.reread.get(&harness).copied().unwrap_or(0),
        tool_calls: Windows::default(),
        mcp_calls: Windows::default(),
        skill_invocations: Windows::default(),
        first_event: None,
        last_event: None,
        gaps: scan::gaps(harness),
    };
    for (key, cell) in tally.rows() {
        let row = Row {
            harness,
            key,
            cell,
            age: age(inputs.now, key),
        };
        if key.kind != Kind::Definition {
            let first = key.day.saturating_mul(crate::model::DAY);
            read.first_event = Some(read.first_event.map_or(first, |at| at.min(first)));
            read.last_event = read.last_event.max(Some(cell.last));
        }
        match key.kind {
            Kind::Call => call_row(&row, inputs, &mut read, mcp),
            Kind::Definition => {}
            _ => skill_row(&row, installed, &mut read, skills),
        }
    }
    read
}

/// The servers, most called over 30 days first.
fn servers(mcp: &Mcp, inputs: &Inputs<'_>) -> Vec<ServerUse> {
    let divisor = u64::from(inputs.divisor);
    let mut names: BTreeSet<String> = inputs
        .inventory
        .mcp
        .iter()
        .map(|s| s.name.clone())
        .collect();
    names.extend(mcp.servers.keys().cloned());
    let mut out: Vec<ServerUse> = names
        .into_iter()
        .map(|name| {
            let configured = inputs.inventory.mcp.iter().find(|s| s.name == name);
            let (usage, by_harness) = mcp
                .servers
                .get(&name)
                .map(|acc| acc.total(divisor))
                .unwrap_or_default();
            let mut tools: Vec<ToolUse> = mcp
                .tools
                .range((name.clone(), String::new())..)
                .take_while(|((server, _), _)| *server == name)
                .map(|((_, tool), acc)| {
                    let (usage, by_harness) = acc.total(divisor);
                    ToolUse {
                        tool: tool.clone(),
                        usage,
                        by_harness,
                    }
                })
                .collect();
            tools.sort_by(|a, b| {
                b.usage
                    .calls
                    .all
                    .cmp(&a.usage.calls.all)
                    .then_with(|| a.tool.cmp(&b.tool))
            });
            ServerUse {
                configured: configured.is_some(),
                agents: configured.map(|s| s.agents.clone()).unwrap_or_default(),
                definitions: inputs.definitions.get(&name).cloned().unwrap_or_default(),
                server: name,
                usage,
                by_harness,
                tools,
            }
        })
        .collect();
    out.sort_by(|a, b| {
        (b.usage.calls.d30, b.usage.calls.all)
            .cmp(&(a.usage.calls.d30, a.usage.calls.all))
            .then_with(|| a.server.cmp(&b.server))
    });
    out
}

/// A file's size divided by the divisor, for a path inside `dir` only.
fn tokens_of(dir: &Path, inner: &str, divisor: u64) -> Option<u64> {
    let inner = Path::new(inner);
    if !inner
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
    {
        return None;
    }
    let bytes = std::fs::metadata(dir.join(inner)).ok()?.len();
    bytes.checked_div(divisor)
}

fn cost(name: &str, copies: &[&skills::Skill], skills: &Skills, divisor: u64) -> SkillCost {
    let dir = copies.first().map(|skill| skill.real_path.as_path());
    let mut cost = SkillCost {
        always_on_tokens: copies.iter().map(|s| s.tokens.always_on).max().unwrap_or(0),
        body_tokens: dir
            .and_then(|d| tokens_of(d, "SKILL.md", divisor))
            .unwrap_or(0),
        ..SkillCost::default()
    };
    let refs = skills
        .references
        .range((name.to_owned(), String::new())..)
        .take_while(|((skill, _), _)| skill == name)
        .take(256);
    for ((_, path), reads) in refs {
        let tokens = dir.and_then(|d| tokens_of(d, path, divisor));
        cost.reference_tokens = cost.reference_tokens.saturating_add(tokens.unwrap_or(0));
        cost.references.push(Reference {
            path: path.clone(),
            reads: *reads,
            tokens,
        });
    }
    cost
}

/// The skills, most invoked over 30 days first.
fn skill_list(skills: &Skills, inputs: &Inputs<'_>) -> Vec<SkillUse> {
    let divisor = u64::from(inputs.divisor);
    let mut copies: BTreeMap<&str, Vec<&skills::Skill>> = BTreeMap::new();
    for skill in &inputs.inventory.skills {
        copies
            .entry(skill.display_name.as_str())
            .or_default()
            .push(skill);
    }
    let mut names: BTreeSet<String> = copies.keys().map(|name| (*name).to_owned()).collect();
    names.extend(skills.by_skill.keys().cloned());
    let mut out: Vec<SkillUse> = names
        .into_iter()
        .map(|name| {
            let mine = copies.get(name.as_str()).cloned().unwrap_or_default();
            let mut total = Invocations::default();
            let mut by_harness = Vec::new();
            for (harness, one) in skills.by_skill.get(&name).into_iter().flatten() {
                total.merge(one);
                by_harness.push(SkillByHarness {
                    harness: *harness,
                    invocations: *one,
                });
            }
            let mut agents: Vec<skills::Agent> =
                mine.iter().flat_map(|s| s.agents.iter().copied()).collect();
            agents.sort();
            agents.dedup();
            let counter = ClaudeCounter {
                count: mine.iter().map(|s| s.usage.count).max().unwrap_or(0),
                last_used_at: mine.iter().filter_map(|s| s.usage.last_used_at).max(),
            };
            SkillUse {
                installed: !mine.is_empty(),
                cost: cost(&name, &mine, skills, divisor),
                skill: name,
                agents,
                invocations: total,
                by_harness,
                claude_counter: counter,
            }
        })
        .collect();
    out.sort_by(|a, b| {
        let key = |s: &SkillUse| {
            (
                s.invocations.total.d30,
                s.invocations.total.all,
                s.claude_counter.count,
            )
        };
        key(b).cmp(&key(a)).then_with(|| a.skill.cmp(&b.skill))
    });
    out
}

fn used(windows: impl Iterator<Item = Windows>) -> Windows {
    let mut out = Windows::default();
    for one in windows {
        let flag = |n: u64| u64::from(n > 0);
        out.merge(&Windows {
            d7: flag(one.d7),
            d30: flag(one.d30),
            d90: flag(one.d90),
            all: flag(one.all),
        });
    }
    out
}

/// The usage report.
#[must_use]
pub fn report(inputs: &Inputs<'_>, notes: Vec<Note>) -> UsageReport {
    let installed = Installed::new(inputs.inventory);
    let (mut mcp, mut skills) = (Mcp::default(), Skills::default());
    let empty = Tally::default();
    let harnesses: Vec<HarnessRead> = Harness::ALL
        .into_iter()
        .map(|harness| {
            let tally = inputs.scanned.tallies.get(&harness).unwrap_or(&empty);
            take(harness, tally, inputs, &installed, (&mut mcp, &mut skills))
        })
        .collect();
    let servers = servers(&mcp, inputs);
    let skill_list = skill_list(&skills, inputs);
    let mut totals = UsageTotals {
        harnesses: u32::try_from(harnesses.iter().filter(|h| h.sources > 0).count())
            .unwrap_or(u32::MAX),
        mcp_servers: u32::try_from(servers.len()).unwrap_or(u32::MAX),
        mcp_servers_used: used(servers.iter().map(|s| s.usage.calls)),
        skills: u32::try_from(skill_list.iter().filter(|s| s.installed).count())
            .unwrap_or(u32::MAX),
        skills_used: used(skill_list.iter().map(|s| s.invocations.total)),
        always_on: inputs.always_on.clone(),
        ..UsageTotals::default()
    };
    for server in &servers {
        totals.mcp_calls.merge(&server.usage.calls);
        totals.mcp_result_tokens.merge(&server.usage.result_tokens);
    }
    for skill in &skill_list {
        totals.skill_invocations.merge(&skill.invocations.total);
    }
    UsageReport {
        schema: SCHEMA,
        generated_at: inputs.now,
        divisor: inputs.divisor,
        totals,
        mcp: servers,
        skills: skill_list,
        harnesses,
        notes,
    }
}

/// Each server's definitions: from `tools/list` where it answered, else
/// from what the transcripts wrote down, else none.
#[must_use]
pub fn definitions(
    listed: &tooldefs::Cache,
    scanned: &Scanned,
    servers: &Servers,
    names: &[String],
    divisor: u32,
) -> BTreeMap<String, Definitions> {
    let mut seen: BTreeMap<String, BTreeMap<String, u64>> = BTreeMap::new();
    for tally in scanned.tallies.values() {
        for (key, cell) in tally.rows().filter(|(key, _)| key.kind == Kind::Definition) {
            if let Some((server, tool)) = servers.resolve(Harness::Claude, &key.name) {
                let chars = seen.entry(server).or_default().entry(tool).or_default();
                *chars = (*chars).max(cell.bytes);
            }
        }
    }
    let mut all: BTreeSet<&String> = names.iter().collect();
    all.extend(seen.keys());
    let divisor = u64::from(divisor.max(1));
    all.into_iter()
        .map(|name| {
            (
                name.clone(),
                one(name, listed.get(name), seen.get(name), divisor),
            )
        })
        .collect()
}

fn one(
    server: &str,
    listed: Option<&tooldefs::Listed>,
    seen: Option<&BTreeMap<String, u64>>,
    divisor: u64,
) -> Definitions {
    let tools: Vec<(String, u64)> = match (listed, seen) {
        (Some(listed), _) if !listed.tools.is_empty() => listed
            .tools
            .iter()
            .map(|t| (t.name.clone(), t.chars))
            .collect(),
        (_, Some(seen)) => seen
            .iter()
            .map(|(name, chars)| (name.clone(), *chars))
            .collect(),
        _ => Vec::new(),
    };
    let source = match (listed, seen) {
        (Some(listed), _) if !listed.tools.is_empty() => "tools/list",
        (_, Some(_)) => "transcripts",
        _ => "none",
    };
    let chars = tools
        .iter()
        .fold(0_u64, |sum, (_, c)| sum.saturating_add(*c));
    let names = tools.iter().fold(0_u64, |sum, (name, _)| {
        let spelled = u64::try_from(format!("mcp__{server}__{name}").len()).unwrap_or(0);
        sum.saturating_add(spelled.saturating_add(1))
    });
    let measured = tools.iter().filter(|(_, chars)| *chars > 0).count();
    Definitions {
        tools: u32::try_from(tools.len()).unwrap_or(u32::MAX),
        measured: u32::try_from(measured).unwrap_or(u32::MAX),
        chars,
        tokens: chars.checked_div(divisor).unwrap_or(0),
        deferred_tokens: names.checked_div(divisor).unwrap_or(0),
        source: source.to_owned(),
        fetched_at: listed.filter(|l| !l.tools.is_empty()).map(|l| l.fetched_at),
        error: listed.and_then(|l| l.error.clone()),
    }
}

/// The servers the transcripts name in the `mcp__<server>__<tool>` spelling,
/// T3 Code's thread ids taken off, with a spelling that keeps dashes or dots
/// put first: Codex writes `t3_code` for the `t3-code` others write.
#[must_use]
pub fn observed_servers(scanned: &Scanned) -> Vec<String> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for tally in scanned.tallies.values() {
        for (key, _) in tally
            .rows()
            .filter(|(k, _)| matches!(k.kind, Kind::Call | Kind::Definition))
        {
            let server = key
                .name
                .strip_prefix("mcp__")
                .and_then(|rest| rest.split_once("__"))
                .map(|(server, _)| crate::names::instance(server));
            if let Some(server) = server.filter(|s| !s.is_empty()) {
                seen.insert(server.to_owned());
            }
        }
    }
    let mut out: Vec<String> = seen.into_iter().collect();
    out.sort_by_key(|name| !name.contains(['-', '.', ' ']));
    out
}
