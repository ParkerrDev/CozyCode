//! An interactive request occupies the same turn slot as a tool permission.
//! Only tickets minted here carry structured data. A tool's command text can
//! never turn a permission into a survey, or a survey into a grant.
use crate::{Permission, Result, Store, check, rpc::invalid};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OptionCard {
    pub label: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub media: Option<String>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Question {
    pub question: String,
    #[serde(default)]
    pub options: Vec<OptionCard>,
    #[serde(default)]
    pub multiple: bool,
    #[serde(default)]
    pub approval: bool,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Answer {
    pub selected: BTreeSet<usize>,
    pub text: String,
    pub skipped: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    pub question: Question,
    pub answer: Answer,
}

impl Record {
    #[must_use]
    pub fn labels(&self) -> Vec<String> {
        self.answer
            .selected
            .iter()
            .filter_map(|i| self.question.options.get(*i))
            .map(|o| o.label.clone())
            .collect()
    }
}

impl Permission {
    #[must_use]
    pub fn is_question(&self) -> bool {
        self.ticket.starts_with("question-")
    }

    #[must_use]
    pub fn question(&self) -> Option<Question> {
        self.is_question()
            .then(|| serde_json::from_str(&self.what).ok())?
    }

    #[must_use]
    pub fn summary(&self) -> String {
        self.question()
            .map_or_else(|| self.what.clone(), |q| q.question)
    }
}

impl Question {
    pub(crate) fn validate(&self) -> Result<()> {
        check(
            !self.question.trim().is_empty() && self.question.len() <= 8192,
            "Provide a question up to 8192 bytes",
        )?;
        check(
            self.options.len() <= 12
                && (!self.approval || (self.options.is_empty() && !self.multiple)),
            "Use up to 12 choices or an approval without choices",
        )?;
        let mut seen = BTreeSet::new();
        for o in &self.options {
            check(
                !o.label.trim().is_empty()
                    && o.label.len() <= 256
                    && seen.insert(o.label.trim())
                    && o.description.len() <= 1024,
                "Provide distinct, short choices",
            )?;
            if let Some(path) = &o.media {
                check(
                    std::path::Path::new(path).is_absolute() && path.len() <= 2048,
                    "Media needs an absolute local path",
                )?;
            }
        }
        check(
            serde_json::to_string(self)?.len() <= 32768,
            "Question is too large",
        )
    }

    fn validate_answer(&self, a: &Answer) -> Result<()> {
        let n = a.selected.len();
        check(
            (self.multiple || n <= 1) && a.selected.iter().all(|i| *i < self.options.len()),
            "Choose from the options shown",
        )?;
        let empty = n == 0 && a.text.trim().is_empty();
        check(
            a.text.len() <= 4096 && empty == a.skipped,
            "Enter a short answer or skip",
        )
    }

    pub(crate) fn post(&self, db: &Connection, thread: i64, turn: &str) -> Result<Option<String>> {
        self.validate()?;
        let (kind, what) = if self.approval {
            ("confirm", self.question.clone())
        } else {
            ("question", serde_json::to_string(self)?)
        };
        check(
            db.query_row(
                "SELECT EXISTS(SELECT 1 FROM live_turns WHERE thread=? AND turn=? AND stopping=0)",
                params![thread, turn],
                |r| r.get(0),
            )?,
            "This turn is no longer active",
        )?;
        crate::access::forget_gone(db, thread)?;
        let prefix = format!("{kind}-{}-", std::process::id());
        Ok(db
            .query_row(
                "INSERT INTO bs_permissions(thread,ticket,what)
            VALUES(?,? || lower(hex(randomblob(16))),?) ON CONFLICT DO NOTHING RETURNING ticket",
                params![thread, prefix, what],
                |r| r.get(0),
            )
            .optional()?)
    }
}

pub(crate) fn owner(ticket: &str) -> Option<u32> {
    ticket
        .strip_prefix("question-")
        .or_else(|| ticket.strip_prefix("confirm-"))?
        .split_once('-')?
        .0
        .parse()
        .ok()
}

fn save(db: &Connection, thread: i64, ticket: &str, record: &Record) -> Result<()> {
    db.execute(
        "INSERT INTO thread_events(thread,message,kind,title,detail)
        SELECT thread,prompt,'decision',?1,?2 FROM live_turns JOIN reply_turns USING(thread,turn)
        WHERE thread=?3",
        params![ticket, serde_json::to_string(record)?, thread],
    )?;
    Ok(())
}

pub(crate) fn permission(db: &Connection, thread: i64, ticket: &str, allow: bool) -> Result<()> {
    check(
        !ticket.starts_with("question-"),
        "Answer this question in CozyCode on the host",
    )?;
    let what: String = db.query_row(
        "SELECT what FROM bs_permissions WHERE thread=? AND ticket=?",
        params![thread, ticket],
        |r| r.get(0),
    )?;
    let question = Question {
        question: what.chars().take(8192).collect(),
        approval: true,
        ..Question::default()
    };
    let answer = Answer {
        text: if allow { "Approved" } else { "Denied" }.into(),
        ..Answer::default()
    };
    save(db, thread, ticket, &Record { question, answer })
}

impl Store {
    /// Submit only to the request still visible on this turn.
    /// # Errors
    /// Rejects stale tickets, invalid options and answers containing saved passwords.
    pub fn submit_answer(&self, thread: i64, ticket: &str, answer: &Answer) -> Result<()> {
        check(ticket.starts_with("question-"), "Expected a question")?;
        if !answer.text.is_empty() {
            self.gate()?.attached("Answer", &answer.text)?;
        }
        self.agent_write(|db| {
            let what: Option<String> = db.query_row("SELECT what FROM bs_permissions
                JOIN live_turns USING(thread) WHERE thread=? AND ticket=? AND decision IS NULL AND stopping=0",
                params![thread,ticket], |r| r.get(0)).optional()?;
            let question: Question = serde_json::from_str(&what.ok_or_else(|| invalid("Question expired"))?)?;
            question.validate_answer(answer)?;
            let record = Record{question, answer:answer.clone()};
            save(db,thread,ticket,&record)?;
            db.execute("UPDATE bs_permissions SET decision=?,what=? WHERE ticket=?",
                params![!answer.skipped,serde_json::to_string(answer)?,ticket])?;
            Ok(())
        })
    }

    /// Answer cards for the current conversation branch, in submission order.
    /// # Errors
    /// Reports a workspace read failure.
    pub fn decisions(&self, thread: i64) -> Result<Vec<(i64, String, Record)>> {
        let db = self.db()?;
        let mut query = db.prepare(
            "SELECT message,title,detail FROM thread_events
            WHERE thread=? AND kind='decision' AND message IS NOT NULL
            AND message NOT IN (SELECT message FROM parked_messages) ORDER BY id DESC LIMIT 1024",
        )?;
        let rows = query.query_map([thread], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get::<_, String>(2)?))
        })?;
        let mut found = Vec::new();
        for row in rows {
            let (message, ticket, detail) = row?;
            if let Ok(record) = serde_json::from_str(&detail) {
                found.push((message, ticket, record));
            }
        }
        found.reverse();
        Ok(found)
    }

    pub(crate) fn ask_person(&self, thread: i64, question: &Question) -> Result<serde_json::Value> {
        let turn = self
            .inspect(thread)?
            .turn
            .ok_or_else(|| invalid("No running turn"))?;
        let db = self.writer()?;
        let mut ticket = None;
        let started = std::time::Instant::now();
        for _ in 0..=4000 {
            let expired = started.elapsed() >= std::time::Duration::from_mins(10);
            if (expired && ticket.is_none())
                || started.elapsed() >= std::time::Duration::from_mins(11)
            {
                break;
            }
            if ticket.is_none() {
                ticket = if_available(crate::store::checked_write(&db, |db| {
                    question.post(db, thread, &turn)
                }))?;
            }
            if let Some(key) = &ticket
                && let Some(answer) = if_available(collect(&db, key, expired))?
            {
                if question.approval {
                    return Ok(serde_json::json!({"approved": !answer.skipped}));
                }
                let record = Record {
                    question: question.clone(),
                    answer,
                };
                return Ok(serde_json::json!({"skipped":record.answer.skipped,
                    "selected":record.labels(),"text":record.answer.text}));
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        Err(invalid("No answer received. Nothing was approved."))
    }
}

/// A transient writer collision must not end a turn or lose its question.
/// Only retry the ticket transaction. Never replay a provider call.
pub(crate) fn if_available<T>(value: Result<Option<T>>) -> Result<Option<T>> {
    match value {
        Err(crate::Error::Storage(ref e))
            if matches!(
                e.sqlite_error_code(),
                Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
            ) =>
        {
            Ok(None)
        }
        other => other,
    }
}

/// Take the answer atomically. Polling while someone reads stays read-only.
pub(crate) fn collect(db: &Connection, ticket: &str, expire: bool) -> Result<Option<Answer>> {
    let ready: Option<bool> = db
        .query_row(
            "SELECT decision IS NOT NULL FROM bs_permissions
        JOIN live_turns USING(thread) WHERE ticket=? AND stopping=0",
            [ticket],
            |r| r.get(0),
        )
        .optional()?;
    check(ready.is_some(), "Request expired")?;
    if ready == Some(false) && !expire {
        return Ok(None);
    }
    crate::store::checked_write(db, |db| {
        let (ok, what): (Option<bool>, String) = db.query_row(
            "DELETE FROM bs_permissions WHERE ticket=? AND thread IN
            (SELECT thread FROM live_turns WHERE stopping=0) RETURNING decision,what",
            [ticket],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if ticket.starts_with("question-") && ok.is_some() {
            return Ok(Some(serde_json::from_str(&what)?));
        }
        Ok(Some(Answer {
            skipped: ok != Some(true),
            ..Answer::default()
        }))
    })
}
