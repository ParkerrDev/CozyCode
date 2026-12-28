//! What `CozyCode` itself did in a thread, kept with the thread: an Action
//! answered without a model, an Action or skill was learned or changed, or a
//! self-improvement run looked at a reply. Written only after it happened.
use crate::{Brain, Result, Store};
use rusqlite::{Connection, params};
use serde::Serialize;
use serde_json::Value;

/// Events one thread shows, the newest kept.
const SHOWN: u32 = 1024;
const TITLE: usize = 120;
const DETAIL: usize = 16_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Kind {
    ActionRan,
    ActionLearned,
    ActionChanged,
    Improvement,
    SkillCreated,
    SkillChanged,
    SkillUndone,
    /// The message begins a new session: earlier ones are not sent again.
    FreshSession,
}

impl Kind {
    const ALL: [(Self, &'static str); 8] = [
        (Self::ActionRan, "action-ran"),
        (Self::ActionLearned, "action-learned"),
        (Self::ActionChanged, "action-changed"),
        (Self::Improvement, "improvement"),
        (Self::SkillCreated, "skill-created"),
        (Self::SkillChanged, "skill-changed"),
        (Self::SkillUndone, "skill-undone"),
        (Self::FreshSession, "fresh-session"),
    ];

    fn name(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(kind, _)| *kind == self)
            .map_or("improvement", |(_, name)| name)
    }

    fn parse(text: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .find(|(_, name)| *name == text)
            .map(|(kind, _)| *kind)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Happened {
    pub id: i64,
    /// The last message when it happened. The row stands below it.
    pub after: Option<i64>,
    pub kind: Kind,
    pub title: String,
    pub detail: String,
    /// Unix seconds.
    pub at: i64,
}

/// Waits for the next message, which has no row of its own yet.
const ARMED: &str = "fresh-armed";

/// The message that is being sent begins the session the person asked for.
/// What the agent kept of the earlier one goes.
pub(crate) fn begin_fresh(db: &Connection, thread: i64, message: i64) -> Result<()> {
    let armed = db.execute(
        "UPDATE thread_events SET kind=?3,message=?2,at=unixepoch() WHERE thread=?1 AND kind=?4",
        params![thread, message, Kind::FreshSession.name(), ARMED],
    )?;
    if armed > 0 {
        db.execute("DELETE FROM bs_sessions WHERE thread=?", [thread])?;
    }
    Ok(())
}

/// The first message an agent is told about. While a fresh session waits for
/// its message, none of the earlier ones are.
pub(crate) fn fresh_from(db: &Connection, thread: i64) -> Result<i64> {
    Ok(db.query_row(
        "SELECT CASE WHEN EXISTS(SELECT 1 FROM thread_events WHERE thread=?1 AND kind=?3)
         THEN 9223372036854775807 ELSE coalesce((SELECT max(message) FROM thread_events
          WHERE thread=?1 AND kind=?2 AND message NOT IN (SELECT message FROM parked_messages)),0) END",
        params![thread, Kind::FreshSession.name(), ARMED],
        |r| r.get(0),
    )?)
}

/// [`fresh_from`] for a thread that may also be told what its parent said: a
/// session that began there before the thread did hides what came earlier.
pub(crate) fn told_from(db: &Connection, thread: i64, parent: Option<i64>) -> Result<i64> {
    let own = fresh_from(db, thread)?;
    let above: i64 = db.query_row(
        "SELECT coalesce(max(e.message),0) FROM thread_events e JOIN handoffs h ON h.child=?1
         WHERE e.thread=?2 AND e.kind=?3 AND e.message<=h.last_message
         AND e.message NOT IN (SELECT message FROM parked_messages)",
        params![thread, parent, Kind::FreshSession.name()],
        |r| r.get(0),
    )?;
    Ok(own.max(above))
}

/// A copy of a thread keeps where its sessions began.
pub(crate) fn copy_fresh(db: &Connection, origin: i64, thread: i64, cutoff: i64) -> Result<()> {
    db.execute(
        "INSERT INTO thread_events(thread,message,kind,title,at)
         SELECT ?1,n.id,e.kind,e.title,e.at FROM thread_events e
         JOIN current_messages n ON n.source=printf('fork:%d:%d',?1,e.message)
         WHERE e.thread=?2 AND e.kind=?4 AND e.message<=?3",
        params![thread, origin, cutoff, Kind::FreshSession.name()],
    )?;
    Ok(())
}

fn cut(text: &str, limit: usize) -> &str {
    text.get(..text.floor_char_boundary(limit)).unwrap_or(text)
}

impl Store {
    /// Have the next message of a thread begin a new session, or not.
    /// # Errors
    /// Returns storage errors.
    pub fn arm_fresh(&self, thread: i64, fresh: bool) -> Result<()> {
        self.write(|db| {
            db.execute(
                "DELETE FROM thread_events WHERE thread=? AND kind=?",
                params![thread, ARMED],
            )?;
            if fresh {
                db.execute(
                    "INSERT INTO thread_events(thread,kind,title) VALUES(?,?,'New session')",
                    params![thread, ARMED],
                )?;
            }
            Ok(())
        })
    }

    /// Keep one event below the thread's last message.
    pub(crate) fn tell(&self, thread: i64, kind: Kind, title: &str, detail: &str) -> Result<()> {
        self.change(
            "INSERT INTO thread_events(thread,message,kind,title,detail)
             VALUES(?1,(SELECT max(id) FROM current_messages WHERE thread=?1),?2,?3,?4)",
            params![
                thread,
                kind.name(),
                cut(title.trim(), TITLE),
                cut(detail.trim(), DETAIL)
            ],
        )?;
        Ok(())
    }

    /// Everything `CozyCode` did in a thread, oldest first.
    /// # Errors
    /// Returns storage errors.
    pub fn story(&self, thread: i64) -> Result<Vec<Happened>> {
        let db = self.db()?;
        let mut stmt = db.prepare(
            "SELECT id,message,kind,title,detail,at FROM thread_events WHERE thread=?1
             AND (message IS NULL OR message NOT IN (SELECT message FROM parked_messages))
             ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![thread, SHOWN], |r| {
            Ok((
                r.get::<_, String>(2)?,
                Happened {
                    id: r.get(0)?,
                    after: r.get(1)?,
                    kind: Kind::Improvement,
                    title: r.get(3)?,
                    detail: r.get(4)?,
                    at: r.get(5)?,
                },
            ))
        })?;
        let mut found = Vec::new();
        for row in rows {
            let (name, event) = row?;
            // A newer version may write kinds this one does not know.
            if let Some(kind) = Kind::parse(&name) {
                found.push(Happened { kind, ..event });
            }
        }
        found.reverse();
        Ok(found)
    }

    /// Note a finished engine request that ran or changed something.
    pub(crate) fn tell_brain(&self, thread: i64, action: &Brain, data: &Value, report: &str) {
        let name = data
            .get("action")
            .or_else(|| data.get("name"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let active = data.get("status").and_then(Value::as_str) == Some("active");
        let (kind, title) = match action {
            Brain::Run(_) => (Kind::ActionRan, format!("Ran Action {name}")),
            Brain::Pick(_, number) if *number > 0 => {
                (Kind::ActionRan, format!("Ran Action {name}"))
            }
            Brain::Observe(..) | Brain::ObserveMatching(..) | Brain::ObserveTotal(..) => {
                (Kind::ActionLearned, learned(name, active))
            }
            Brain::Undo(revision) => (
                Kind::ActionChanged,
                format!("Undid learned revision {revision}"),
            ),
            Brain::Correct(revision) => (
                Kind::ActionChanged,
                format!("Corrected learned revision {revision}"),
            ),
            Brain::Forget(revision) => (
                Kind::ActionChanged,
                format!("Forgot learned revision {revision}"),
            ),
            Brain::Import(..) => (Kind::ActionChanged, format!("Imported {name}")),
            _ => return,
        };
        // It already happened, so a missing note must not turn it into a failure.
        let _kept = self.tell(thread, kind, &title, report);
    }

    /// Note a self-improvement run that ended with an error.
    pub(crate) fn tell_stopped(&self, thread: i64, error: &crate::Error) {
        let title = "Self-improvement run stopped";
        let _kept = self.tell(thread, Kind::Improvement, title, &error.to_string());
    }

    /// Note an example taken from a reply. `review` is true when a
    /// self-improvement run took it on its own.
    pub(crate) fn tell_lesson(&self, thread: i64, (name, data): (&str, &Value), review: bool) {
        let active = data.get("status").and_then(Value::as_str) == Some("active");
        if review {
            let _kept = self.tell(
                thread,
                Kind::Improvement,
                "Self-improvement run checked this reply",
                &format!("It verified the reply as an example for {name}."),
            );
        }
        let detail = if active {
            "Matching requests can now run on this computer without a model."
        } else {
            "It needs another example with different inputs before it can run."
        };
        let _kept = self.tell(thread, Kind::ActionLearned, &learned(name, active), detail);
    }
}

fn learned(name: &str, active: bool) -> String {
    if active {
        format!("Learned Action {name}")
    } else {
        format!("Verified an example for Action {name}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn events_stay_with_the_thread_in_order() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::at(dir.path().join("app"))?;
        let thread = store.thread(1, "Codex", None)?;
        let ran = json!({"action":"count-lines","revision":3,"text":"12"});
        store.tell_brain(
            thread,
            &Brain::Run("count lines".into()),
            &ran,
            "count lines\n12",
        );
        store.tell_brain(thread, &Brain::Stats, &json!({}), "read only");
        let lesson = json!({"status":"active"});
        store.tell_lesson(thread, ("name-branch", &lesson), true);
        let told: Vec<_> = store
            .story(thread)?
            .into_iter()
            .map(|e| (e.kind, e.title))
            .collect();
        assert_eq!(
            told,
            [
                (Kind::ActionRan, "Ran Action count-lines".to_owned()),
                (
                    Kind::Improvement,
                    "Self-improvement run checked this reply".to_owned()
                ),
                (Kind::ActionLearned, "Learned Action name-branch".to_owned()),
            ]
        );
        store.delete_thread(thread)?;
        assert_eq!(store.story(thread)?, []);
        Ok(())
    }

    #[test]
    fn a_fresh_session_leaves_what_was_said_before_it_out() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::at(dir.path().join("app"))?;
        let thread = store.thread(1, "Codex", None)?;
        let say = |words: &str| -> anyhow::Result<i64> {
            Ok(store.write(|db| {
                db.execute(
                    "INSERT INTO messages(thread,role,body) VALUES(?,'user',?)",
                    params![thread, words],
                )?;
                Ok(db.last_insert_rowid())
            })?)
        };
        let told = || {
            let lab = crate::lab::Lab::default();
            let (text, _) =
                crate::run::context(&store.db()?, (thread, None), ("now", "now"), &lab)?;
            anyhow::Ok(text)
        };
        say("old words")?;
        assert!(told()?.contains("old words"));
        store.arm_fresh(thread, true)?;
        assert_eq!(told()?, "now");
        store.arm_fresh(thread, false)?;
        assert!(told()?.contains("old words"));
        store.arm_fresh(thread, true)?;
        assert_eq!(store.story(thread)?, []);
        let first = say("new words")?;
        store.write(|db| begin_fresh(db, thread, first))?;
        let text = told()?;
        assert!(text.contains("new words") && !text.contains("old words"));
        let told = store.story(thread)?;
        let marks: Vec<_> = told.iter().map(|e| (e.kind, e.after)).collect();
        assert_eq!(marks, [(Kind::FreshSession, Some(first))]);
        Ok(())
    }
}
