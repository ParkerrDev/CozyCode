//! `steward prune agent`: asks an agent the person chose to rank the open
//! proposals. It is off unless the person turns it on. The agent is sent
//! the proposals' titles, evidence and sizes (never what is in a file),
//! and may only answer with priorities, notes and groups, which are stored
//! as its notes. It never approves anything.

use super::PruneError;
use super::config::AgentConfig;
use super::db::{By, Db, Filter, Status};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::{Read as _, Write as _};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The most proposals sent.
pub const MAX_PROPOSALS: usize = 100;
/// The items of each proposal sent.
const ITEMS_SENT: usize = 10;
/// The longest note kept from the agent, in characters.
const MAX_NOTE: usize = 400;
/// The most groups kept.
const MAX_GROUPS: usize = 50;
/// How often a running agent is looked at.
const POLL: Duration = Duration::from_millis(100);

/// What the agent is asked.
pub const PROMPT: &str = "You are helping a person prune their Linux machine. Below are proposals, \
each a thing a scanner found that looks unused, with the evidence for it and its size in bytes. \
You cannot remove or approve anything; the person decides. For each proposal you have a view \
on, give a priority from 1 (leave it) to 5 (clearly worth taking) and one short note on why, \
from the evidence given. Group proposals that belong together. Answer with JSON only, in exactly \
this shape and nothing else:\n\
{\"proposals\": [{\"id\": \"...\", \"priority\": 3, \"note\": \"...\"}], \
\"groups\": [{\"ids\": [\"...\", \"...\"], \"note\": \"...\"}]}";

/// The turn-it-on hint.
pub const DISABLED: &str = "The agent runner is off. To turn it on, add this to \
~/.config/steward/config.toml (any command that reads a prompt on standard input will do, \
such as [\"codex\", \"exec\"] or [\"opencode\", \"run\"]):\n\n[prune.agent]\nenabled = true\n\
command = [\"claude\", \"-p\"]";

/// One proposal's ranking.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Ranked {
    pub id: String,
    pub priority: u8,
    pub note: String,
}

/// Proposals the agent thinks belong together.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub ids: Vec<String>,
    pub note: String,
}

/// What the agent answered.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Advice {
    pub proposals: Vec<Ranked>,
    #[serde(default)]
    pub groups: Vec<Group>,
}

/// What was stored.
#[derive(Debug, Clone, Serialize)]
pub struct Stored {
    pub agent: String,
    pub sent: usize,
    pub notes: usize,
    pub groups: usize,
}

/// What runs the agent: its argv and what goes to its standard input.
pub type Runner<'a> = dyn FnMut(&[String], &str) -> Result<String, String> + 'a;

/// The open proposals as the agent sees them, and their ids.
///
/// # Errors
/// When the database cannot be read.
pub fn offered(db: &Db) -> Result<(Value, BTreeSet<String>), PruneError> {
    let filter = Filter {
        status: Some(Status::Open),
        limit: Some(MAX_PROPOSALS),
        ..Filter::default()
    };
    let mut ids = BTreeSet::new();
    let mut sent = Vec::new();
    for p in db.list(&filter)? {
        let c = &p.candidate;
        let items: Vec<Value> = c
            .items
            .iter()
            .take(ITEMS_SENT)
            .map(|item| json!({ "label": item.label, "bytes": item.bytes }))
            .collect();
        sent.push(json!({
            "id": p.id, "source": p.source, "kind": p.kind, "title": c.title,
            "detail": c.detail, "bytes": p.bytes_now, "risk": c.risk,
            "confidence": c.confidence,
            "evidence": c.evidence.iter().map(|e| e.fact.as_str()).collect::<Vec<_>>(),
            "items_total": c.items.len(), "items": items,
        }));
        ids.insert(p.id);
    }
    Ok((Value::Array(sent), ids))
}

/// The answer as JSON, from bare JSON or a fenced block.
fn json_text(answer: &str) -> &str {
    let trimmed = answer.trim();
    let Some(rest) = trimmed.strip_prefix("```") else {
        return trimmed;
    };
    let rest = rest.strip_prefix("json").unwrap_or(rest);
    rest.strip_suffix("```").unwrap_or(rest).trim()
}

/// Reads the agent's answer strictly: the shape above, priorities 1 to 5,
/// ids that were sent.
///
/// # Errors
/// When the answer is anything else.
pub fn parse(answer: &str, ids: &BTreeSet<String>) -> Result<Advice, String> {
    let advice: Advice = serde_json::from_str(json_text(answer))
        .map_err(|why| format!("the agent's answer is not the JSON asked for: {why}"))?;
    for ranked in &advice.proposals {
        if !ids.contains(&ranked.id) {
            return Err(format!(
                "the agent ranked {:?}, which was not sent",
                ranked.id
            ));
        }
        if !(1..=5).contains(&ranked.priority) {
            return Err(format!(
                "the agent gave {} a priority of {}",
                ranked.id, ranked.priority
            ));
        }
    }
    if advice.groups.len() > MAX_GROUPS {
        return Err(format!("the agent gave more than {MAX_GROUPS} groups"));
    }
    for group in &advice.groups {
        if let Some(id) = group.ids.iter().find(|id| !ids.contains(*id)) {
            return Err(format!("the agent grouped {id:?}, which was not sent"));
        }
    }
    Ok(advice)
}

fn clip(text: &str) -> String {
    text.trim().chars().take(MAX_NOTE).collect()
}

/// Stores `advice` as the notes of `agent`.
///
/// # Errors
/// When the database cannot be written.
pub fn store(
    db: &Db,
    advice: &Advice,
    agent: &str,
    now: i64,
) -> Result<(usize, usize), PruneError> {
    let who = format!("agent:{agent}");
    let by = By { who: &who, now };
    let mut notes = 0_usize;
    for ranked in &advice.proposals {
        let note = clip(&ranked.note);
        let note = if note.is_empty() {
            "ranked".to_owned()
        } else {
            note
        };
        db.note(&ranked.id, &note, Some(ranked.priority), by)?;
        notes = notes.saturating_add(1);
    }
    for group in &advice.groups {
        let together = group.ids.join(", ");
        for id in &group.ids {
            let text = format!("Belongs with {together}: {}", clip(&group.note));
            db.note(id, &text, None, by)?;
        }
    }
    Ok((notes, advice.groups.len()))
}

/// Runs the agent the person set up and stores what it says.
///
/// # Errors
/// When it is off, fails, or answers in any other shape.
pub fn run(
    db: &Db,
    config: &AgentConfig,
    runner: &mut Runner<'_>,
    now: i64,
) -> Result<Stored, PruneError> {
    if !config.enabled {
        return Err(PruneError::Refused(DISABLED.to_owned()));
    }
    let program = config
        .command
        .first()
        .ok_or_else(|| PruneError::Refused("[prune.agent] command is empty".to_owned()))?;
    let agent = super::mcp::client_name(
        std::path::Path::new(program)
            .file_name()
            .map_or(program.as_str(), |name| name.to_str().unwrap_or("agent")),
    );
    let (proposals, ids) = offered(db)?;
    if ids.is_empty() {
        return Err(PruneError::Refused(
            "there are no open proposals to rank".to_owned(),
        ));
    }
    let input = format!("{PROMPT}\n\nProposals:\n{proposals}\n");
    let answer = runner(&config.command, &input).map_err(PruneError::Refused)?;
    let advice = parse(&answer, &ids).map_err(PruneError::Refused)?;
    let (notes, groups) = store(db, &advice, &agent, now)?;
    Ok(Stored {
        agent,
        sent: ids.len(),
        notes,
        groups,
    })
}

/// Runs `argv` for real with `input` on its standard input, for at most
/// `timeout`, keeping at most `max_bytes` of what it prints.
///
/// # Errors
/// When it cannot start, runs too long, prints too much, or fails.
pub fn real_runner(
    argv: &[String],
    input: &str,
    timeout: Duration,
    max_bytes: usize,
) -> Result<String, String> {
    let (program, rest) = argv.split_first().ok_or("there is no program to run")?;
    let mut child = Command::new(program)
        .args(rest)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|why| format!("{program}: {why}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let text = input.to_owned();
        std::thread::spawn(move || {
            let _ = stdin.write_all(text.as_bytes());
        });
    }
    let stdout = child.stdout.take().ok_or("no standard output")?;
    let limit = u64::try_from(max_bytes)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let reader = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = stdout.take(limit).read_to_end(&mut text);
        text
    });
    let started = Instant::now();
    let polls = timeout
        .as_millis()
        .checked_div(POLL.as_millis())
        .unwrap_or(0)
        .saturating_add(1);
    let mut status = None;
    for _ in 0..polls {
        if let Some(done) = child.try_wait().map_err(|why| why.to_string())? {
            status = Some(done);
            break;
        }
        std::thread::sleep(POLL);
    }
    let Some(status) = status else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!(
            "{program} ran over {} seconds",
            started.elapsed().as_secs()
        ));
    };
    let text = reader.join().map_err(|_| "the output could not be read")?;
    if text.len() > max_bytes {
        return Err(format!("{program} printed more than {max_bytes} bytes"));
    }
    if !status.success() {
        return Err(format!("{program} failed: {status}"));
    }
    Ok(String::from_utf8_lossy(&text).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use reclaim::{Candidate, Confidence, Evidence, Kind, Risk};

    fn db() -> Db {
        let mut db = Db::in_memory().unwrap();
        let candidate = |id: &str| Candidate {
            id: id.into(),
            source: "s".into(),
            kind: Kind::Download,
            title: id.into(),
            detail: String::new(),
            bytes: 10,
            risk: Risk::Low,
            confidence: Confidence::High,
            evidence: vec![Evidence::fact("never opened")],
            items: vec![],
        };
        db.upsert("s", vec![candidate("s:a"), candidate("s:b")], 1)
            .unwrap();
        db
    }

    #[test]
    fn the_answer_is_read_strictly_and_stored_as_the_agents_notes() {
        let db = db();
        let config = AgentConfig {
            enabled: true,
            ..AgentConfig::default()
        };
        let mut runner = |argv: &[String], input: &str| {
            assert_eq!(argv, ["claude", "-p"]);
            assert!(input.contains("\"s:a\"") && input.contains("never opened"));
            Ok("```json\n{\"proposals\":[{\"id\":\"s:a\",\"priority\":5,\"note\":\"old\"}],\"groups\":[{\"ids\":[\"s:a\",\"s:b\"],\"note\":\"one download\"}]}\n```".to_owned())
        };
        let stored = run(&db, &config, &mut runner, 2).unwrap();
        assert_eq!(
            (stored.agent.as_str(), stored.notes, stored.groups),
            ("claude", 1, 1)
        );
        let notes = db.notes("s:a").unwrap();
        assert_eq!(notes.len(), 2);
        assert!(
            notes
                .iter()
                .all(|note| note.agent && note.author == "agent:claude")
        );
        assert_eq!(db.get("s:a").unwrap().status, Status::Open);
        assert_eq!(db.get("s:a").unwrap().priority, Some(5));
    }

    #[test]
    fn anything_else_is_refused_and_off_says_how_to_turn_it_on() {
        let db = db();
        let ids: BTreeSet<String> = ["s:a".to_owned()].into();
        assert!(
            parse(
                "{\"proposals\":[{\"id\":\"s:z\",\"priority\":3,\"note\":\"\"}]}",
                &ids
            )
            .is_err()
        );
        assert!(
            parse(
                "{\"proposals\":[{\"id\":\"s:a\",\"priority\":9,\"note\":\"\"}]}",
                &ids
            )
            .is_err()
        );
        assert!(parse("{\"proposals\":[],\"approve\":[\"s:a\"]}", &ids).is_err());
        assert!(parse("sure! here you go", &ids).is_err());
        let mut never = |_: &[String], _: &str| -> Result<String, String> { panic!("it is off") };
        let off = run(&db, &AgentConfig::default(), &mut never, 2).unwrap_err();
        assert!(off.to_string().contains("enabled = true"));
    }

    #[test]
    fn a_real_program_gets_the_prompt_and_its_output_is_capped() {
        let cat = ["cat".to_owned()];
        let echoed = real_runner(&cat, "hello", Duration::from_secs(5), 100).unwrap();
        assert_eq!(echoed, "hello");
        assert!(real_runner(&cat, &"x".repeat(200), Duration::from_secs(5), 100).is_err());
    }
}
