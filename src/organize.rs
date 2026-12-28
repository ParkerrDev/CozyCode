//! Preview and undo conversation titles, groups, project names and explicit moves.
mod agent;
mod catalog;
mod discovery;
mod registration;
pub(crate) use agent::organizer_input;
pub use agent::{DRAFT, SKILL, triggered};
pub use catalog::{Context, Placement};
#[cfg(test)]
mod tests;
use crate::{Result, Store, check, rpc::invalid, upstream::agent::inference};
use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
pub struct Proposal {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<Placement>,
    #[serde(skip)]
    pub context: Context,
    pub id: i64,
    #[serde(default)]
    pub project: i64,
    pub before: String,
    pub previous: String,
    pub title: String,
    pub group: String,
}

impl Proposal {
    #[must_use]
    pub fn after_turn(&self) -> bool {
        self.placement
            .as_ref()
            .is_some_and(|v| v.after_turn && v.id != self.project)
    }
}

fn clean(text: &str, limit: usize) -> String {
    text.split_whitespace()
        .take(14)
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(limit)
        .collect()
}

fn topic(text: &str) -> &'static str {
    let lower = text.to_lowercase();
    for (group, words) in [
        ("Fixes", ["bug", "crash", "fix", "error"]),
        ("Design", ["design", "layout", "style", "theme"]),
        ("Releases", ["deploy", "release", "publish", "install"]),
        ("Review", ["review", "audit", "check", "test"]),
        ("Research", ["explain", "find", "compare", "research"]),
    ] {
        if words.iter().any(|s| lower.contains(s)) {
            return group;
        }
    }
    "Development"
}

fn valid(value: &str, limit: usize) -> bool {
    !value.trim().is_empty()
        && value.chars().count() <= limit
        && !value.chars().any(char::is_control)
}

fn update(db: &Connection, p: &Proposal, undo: bool) -> Result<()> {
    let (old, title, previous, group) = if undo {
        (&p.title, &p.before, &p.group, &p.previous)
    } else {
        (&p.before, &p.title, &p.previous, &p.group)
    };
    if undo {
        catalog::relocate(db, p, true)?;
    }
    let changed = db.execute(
        "UPDATE threads SET title=? WHERE id=? AND project=? AND title=? AND (status!='running' OR ?6)
        AND coalesce((SELECT name FROM thread_groups WHERE thread=threads.id),'')=?5",
        params![title, p.id, p.project, old, previous, p.after_turn()],
    )?;
    check(
        changed == 1,
        "Conversation changed or busy. Refresh before organizing",
    )?;
    if !undo {
        catalog::relocate(db, p, false)?;
    }
    if group.is_empty() {
        db.execute("DELETE FROM thread_groups WHERE thread=?", [p.id])?;
    } else {
        db.execute(
            "INSERT OR REPLACE INTO thread_groups VALUES(?,?)",
            params![p.id, group],
        )?;
    }
    Ok(())
}

impl Store {
    /// Read sidebar labels separately from working directories.
    /// # Errors
    /// Returns database failures.
    pub fn groups(&self) -> Result<BTreeMap<i64, String>> {
        Ok(self
            .db()?
            .prepare("SELECT thread,name FROM thread_groups ORDER BY thread DESC LIMIT 16384")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Preview labels and moves, including deferred moves for active chats. Optional inference uses the loopback model only.
    /// # Errors
    /// Reports unavailable inference and invalid suggestions without making edits.
    pub fn organize_preview(&self, agent: bool) -> Result<Vec<Proposal>> {
        self.preview_with_repositories(agent, agent)
    }

    /// Use the GitHub inventory when requested, falling back to local origins.
    /// # Errors
    /// Rejects invalid suggestions and reports database errors.
    pub fn preview_with_repositories(&self, agent: bool, github: bool) -> Result<Vec<Proposal>> {
        let mut plan:Vec<Proposal>=self.db()?.prepare("SELECT t.id,t.title,coalesce(g.name,''),
            coalesce((SELECT substr(body,1,512) FROM current_messages WHERE thread=t.id AND role='user' ORDER BY id LIMIT 1),t.title),t.project
            FROM threads t LEFT JOIN thread_groups g ON g.thread=t.id WHERE coalesce(t.source,'') NOT GLOB 'away:*'
            AND EXISTS(SELECT 1 FROM current_messages WHERE thread=t.id AND role='user')
            AND NOT EXISTS(SELECT 1 FROM thread_moves WHERE thread=t.id)
            AND NOT EXISTS(SELECT 1 FROM current_messages m JOIN organization_plans p ON p.message=m.id WHERE m.thread=t.id)
            ORDER BY t.project,t.id DESC LIMIT 4097")?
            .query_map([],|row|{
                let first:String=row.get(3)?;
                let before:String=row.get(1)?;
                let short=clean(first.trim_start_matches(['#',' ','*']),58);
                let title=if short.is_empty() {clean(&before,58)}else{short};
                Ok(Proposal{context:Context::default(),placement:None,id:row.get(0)?,project:row.get(4)?,before,previous:row.get(2)?,group:topic(&title).into(),title})
            })?.collect::<rusqlite::Result<_>>()?;
        check(plan.len() <= 4096, "More than 4096 conversations")?;
        catalog::Catalog::load(self, github)?.enrich(&self.db()?, &mut plan)?;
        if agent && !plan.is_empty() {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?
                .block_on(suggest(&mut plan))?;
        }
        catalog::finish(&mut plan);
        Ok(plan)
    }

    /// Save the exact preview as one reversible transaction.
    /// # Errors
    /// Rejects stale plans, invalid labels and active threads.
    pub fn organize_apply(&self, plan: &[Proposal]) -> Result<()> {
        check(!plan.is_empty() && plan.len() <= 4096, "No valid preview")?;
        let mut plan = plan.to_vec();
        registration::prepare(self, &mut plan)?;
        self.write(|db| {
            db.execute("DELETE FROM organization_undo", [])?;
            registration::register(db, &mut plan)?;
            catalog::projects(db, &plan, false)?;
            for p in &plan {
                update(db, p, false)?;
                db.execute(
                    "INSERT INTO organization_undo VALUES(?,?,?,?,?)",
                    params![p.id, p.before, p.previous, p.title, p.group],
                )?;
                if let Some(place) = &p.placement {
                    db.execute(
                        "INSERT INTO organization_places VALUES(?,?,?)",
                        params![p.id, p.project, serde_json::to_string(place)?],
                    )?;
                }
            }
            Ok(())
        })
    }

    /// Restore titles and groups from the last applied preview.
    /// # Errors
    /// Refuses to overwrite subsequent edits.
    pub fn organize_undo(&self) -> Result<()> {
        self.write(|db| {
            let mut stmt = db.prepare(
                "SELECT u.*,coalesce(o.original,t.project),o.placement FROM organization_undo u
                 LEFT JOIN organization_places o ON o.thread=u.thread
                 JOIN threads t ON t.id=u.thread LIMIT 4096",
            )?;
            let records = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, Option<String>>(6)?,
                    Proposal {
                        id: r.get(0)?,
                        before: r.get(1)?,
                        previous: r.get(2)?,
                        title: r.get(3)?,
                        group: r.get(4)?,
                        project: r.get(5)?,
                        placement: None,
                        context: Context::default(),
                    },
                ))
            })?;
            let mut plan = Vec::new();
            for item in records {
                let (raw, mut p) = item?;
                p.placement = raw.map(|v| serde_json::from_str(&v)).transpose()?;
                plan.push(p);
            }
            catalog::projects(db, &plan, true)?;
            for p in &plan {
                update(db, p, true)?;
            }
            registration::forget(db, &plan)?;
            check(
                db.execute("DELETE FROM organization_undo", [])? > 0,
                "No organization to undo",
            )
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Label {
    #[serde(default)]
    destination: Option<usize>,
    id: i64,
    title: String,
    group: String,
}

fn input_item(p: &Proposal) -> Value {
    let current = p.placement.as_ref().filter(|v| v.id == p.project);
    let choices: Vec<_> = p
        .context
        .choices
        .iter()
        .enumerate()
        .map(|(i, c)| {
            json!({"choice":i.saturating_add(1), "name":c.place.name,
               "repository":c.place.repo, "evidence":c.evidence})
        })
        .collect();
    json!({
        "id":p.id, "project":p.project,
        "current_project":current.map(|v|&v.name),
        "repository":current.and_then(|v|v.repo.as_ref()),
        "candidates":choices, "latest":p.context.latest,
        "suggested_destination":p.context.choices.iter().position(|c| Some(&c.place) == p.placement.as_ref()).map(|i| i.saturating_add(1)),
        "title":clean(&p.before,80), "opening":p.title, "group":clean(&p.previous,32)
    })
}

async fn suggest(plan: &mut [Proposal]) -> Result<()> {
    let models = inference("models", None).await?;
    let model = models
        .pointer("/data/0/id")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("No local model"))?;
    for batch in plan.chunks_mut(16) {
        let items: Vec<_> = batch.iter().map(input_item).collect();
        let body = json!({"model":model,"temperature":0,"max_tokens":1800,"stream":false,
            "response_format":{"type":"json_object"},"chat_template_kwargs":{"enable_thinking":false},
            "messages":[{"role":"system","content":SKILL},
            {"role":"user","content":serde_json::to_string(&items)?}]});
        let reply = inference("chat/completions", Some(&body)).await?;
        let text = reply
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("No suggestions"))?;
        decode(batch, text)?;
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    items: Vec<Label>,
}

fn proposal(text: &str) -> Result<Answer> {
    let text = text.trim();
    let fenced = text.strip_prefix("```json");
    let input = fenced.unwrap_or(text).trim_start();
    check(input.starts_with('{'), "Expected an organization proposal")?;
    let mut stream = serde_json::Deserializer::from_str(input).into_iter::<Answer>();
    let answer = stream.next().ok_or_else(|| invalid("Empty proposal"))??;
    let rest = input
        .get(stream.byte_offset()..)
        .ok_or_else(|| invalid("Missing proposal boundary"))?;
    let suffix = if fenced.is_some() {
        rest.trim_start()
            .strip_prefix("```")
            .ok_or_else(|| invalid("Unclosed proposal block"))?
    } else {
        rest
    };
    // Some clients append a summary. Accept a separate paragraph only,
    // never a second structured answer or text ahead of the proposal.
    let tail = suffix.trim_start_matches([' ', '\t']);
    if !tail.is_empty() {
        let note = tail.trim_start();
        check(
            tail.len() <= 2048
                && (tail.starts_with("\n\n") || tail.starts_with("\r\n\r\n"))
                && note.starts_with(char::is_alphabetic)
                && !note.contains(['{', '}', '[', ']'])
                && !note.contains("```"),
            "Ambiguous organization proposal",
        )?;
    }
    Ok(answer)
}

pub(crate) fn decode(batch: &mut [Proposal], text: &str) -> Result<()> {
    let answer = proposal(text)?;
    check(
        answer.items.len() == batch.len(),
        "Incomplete organization preview",
    )?;
    let mut labels = BTreeMap::new();
    for label in answer.items {
        check(
            valid(&label.title, 60) && valid(&label.group, 24),
            "Invalid organization preview",
        )?;
        check(
            labels.insert(label.id, label).is_none(),
            "Duplicate conversation label",
        )?;
    }
    check(
        batch.iter().all(|p| {
            labels
                .get(&p.id)
                .is_some_and(|l| l.destination.is_none_or(|n| n <= p.context.choices.len()))
        }),
        "Missing conversation or invalid project choice",
    )?;
    for p in batch {
        let label = labels
            .remove(&p.id)
            .ok_or_else(|| invalid("Missing conversation label"))?;
        if let Some(n) = label.destination
            && !p.context.choices.is_empty()
        {
            p.placement = n
                .checked_sub(1)
                .and_then(|i| p.context.choices.get(i))
                .map(|c| c.place.clone());
        }
        p.title = label.title;
        p.group = label.group;
    }
    Ok(())
}
