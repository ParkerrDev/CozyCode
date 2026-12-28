//! Keep draining the provider stream while the person considers a request.
use super::{Session, Watch, approval, field, send};
use crate::{
    Result, check,
    questions::{self, Question, Record},
    rpc::invalid,
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use tokio::process::ChildStdin;

const ASK: &str = "item/tool/requestUserInput";
struct Pending {
    id: Value,
    reply: Option<approval::Reply>,
    items: VecDeque<(String, Question)>,
    answers: serde_json::Map<String, Value>,
    ticket: Option<String>,
    since: Instant,
}

fn choices(data: &Value) -> Result<VecDeque<(String, Question)>> {
    let items = data
        .pointer("/params/questions")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("Missing questions"))?;
    check((1..=12).contains(&items.len()), "Invalid question count")?;
    let mut questions = VecDeque::new();
    for item in items {
        check(
            !item.get("isSecret").is_some_and(|v| v != false),
            "Use private entry",
        )?;
        let id = field(item, "/id")?;
        check(
            id.len() <= 256 && !questions.iter().any(|(key, _)| key == id),
            "Invalid question id",
        )?;
        let options = item
            .get("options")
            .filter(|v| !v.is_null())
            .cloned()
            .map(serde_json::from_value)
            .transpose()?
            .unwrap_or_default();
        let q = Question {
            question: field(item, "/question")?.to_owned(),
            options,
            ..Question::default()
        };
        q.validate()?;
        questions.push_back((id.to_owned(), q));
    }
    Ok(questions)
}

impl Pending {
    fn parse(session: &Session, data: &Value) -> Result<Self> {
        let method = field(data, "/method")?;
        let id = data
            .get("id")
            .filter(|id| id.is_i64() || id.is_string())
            .ok_or_else(|| invalid("Missing request id"))?;
        // Each app-server process owns just one ephemeral thread and turn.
        // MCP events alone may explicitly lack a correlated turn.
        let unbound =
            method == approval::MCP && data.pointer("/params/turnId") == Some(&Value::Null);
        check(
            !session.turn.is_empty()
                && field(data, "/params/threadId")? == session.thread
                && (unbound || field(data, "/params/turnId")? == session.turn),
            "Stale request",
        )?;
        let (items, reply) = if method == ASK {
            (choices(data)?, None)
        } else {
            let (q, reply) = approval::parse(data, method)?;
            (VecDeque::from([(String::new(), q)]), Some(reply))
        };
        Ok(Self {
            id: id.clone(),
            reply,
            items,
            answers: serde_json::Map::new(),
            ticket: None,
            since: Instant::now(),
        })
    }

    fn post(&mut self, watch: &Watch) -> Result<Option<Value>> {
        let Some((_, q)) = self.items.front() else {
            return Err(invalid("Empty request"));
        };
        if self.ticket.is_none() {
            let (ticket, automatic) = watch.write(|db| {
                if let Some(reply) = &self.reply
                    && reply.permitted_by_sudo()
                    && watch.permits_tool(db)?
                {
                    return Ok((None, Some(reply.result(true))));
                }
                Ok((q.post(db, watch.id, &watch.turn)?, None))
            })?;
            if let Some(result) = automatic {
                return Ok(Some(json!({"id": self.id, "result": result})));
            }
            self.ticket = ticket;
            if self.ticket.is_some() {
                self.since = Instant::now();
            }
        }
        Ok(None)
    }

    fn poll(&mut self, watch: &Watch) -> Result<Option<Value>> {
        if let Some(automatic) = self.post(watch)? {
            return Ok(Some(automatic));
        }
        let Some(ticket) = &self.ticket else {
            return Ok(None);
        };
        let expired = self.since.elapsed() >= Duration::from_mins(10);
        if !expired
            && let Some(reply) = &self.reply
            && reply.permitted_by_sudo()
            && watch.take_sudo_tool(ticket)?
        {
            self.ticket = None;
            return Ok(Some(json!({"id":self.id,"result":reply.result(true)})));
        }
        let Some(answer) = questions::collect(&watch.db, ticket, expired)? else {
            return Ok(None);
        };
        self.ticket = None;
        if let Some(reply) = &self.reply {
            return Ok(Some(
                json!({"id":self.id,"result":reply.result(!answer.skipped)}),
            ));
        }
        let (key, question) = self
            .items
            .pop_front()
            .ok_or_else(|| invalid("Empty question"))?;
        let record = Record { question, answer };
        let mut values = record.labels();
        if !record.answer.text.trim().is_empty() {
            values.push(record.answer.text);
        }
        self.answers.insert(key, json!({"answers":values}));
        self.since = Instant::now();
        Ok(self
            .items
            .is_empty()
            .then(|| json!({"id":self.id,"result":{"answers":self.answers}})))
    }
}

#[derive(Default)]
pub(super) struct Queue {
    waiting: VecDeque<Pending>,
    withdrawn: Option<String>,
}

impl Queue {
    pub(super) fn active(&self) -> bool {
        self.withdrawn.is_some() || !self.waiting.is_empty()
    }

    /// The server may withdraw an asynchronous question without ending the turn.
    pub(super) fn resolved(&mut self, watch: &Watch, state: &Session, data: &Value) -> Result<()> {
        if data.get("method").and_then(Value::as_str) == Some("serverRequest/resolved")
            && data.pointer("/params/threadId").and_then(Value::as_str) == Some(&state.thread)
            && let Some(id) = data.pointer("/params/requestId")
            && let Some(at) = self.waiting.iter().position(|q| q.id == *id)
            && let Some(request) = self.waiting.remove(at)
            && let Some(ticket) = request.ticket
        {
            // Only the first request can have a ticket. Delay the next
            // question until this ticket has been withdrawn.
            self.withdrawn = Some(ticket);
            self.clear_withdrawn(watch)?;
        }
        Ok(())
    }

    fn clear_withdrawn(&mut self, watch: &Watch) -> Result<()> {
        if let Some(ticket) = &self.withdrawn
            && questions::if_available(
                watch
                    .change("DELETE FROM bs_permissions WHERE ticket=?", [ticket])
                    .map(Some),
            )?
            .is_some()
        {
            self.withdrawn = None;
        }
        Ok(())
    }

    pub(super) async fn receive(
        &mut self,
        session: &Session,
        gate: &crate::keep::Gate,
        data: &Value,
        input: &mut ChildStdin,
    ) -> Result<bool> {
        if self.waiting.len() < 16
            && let Ok(request) = Pending::parse(session, data)
            && !self.waiting.iter().any(|pending| pending.id == request.id)
            && request
                .items
                .iter()
                .all(|(_, q)| gate.attached("Approval", &q.question).is_ok())
        {
            self.waiting.push_back(request);
            return Ok(true);
        }
        send(
            input,
            json!({"id":data.get("id"),"error":{"code":-32601,"message":"CozyCode could not display this request. No user decision was made."}}),
        )
        .await?;
        Ok(false)
    }

    pub(super) async fn tick(&mut self, watch: &Watch, input: &mut ChildStdin) -> Result<()> {
        self.clear_withdrawn(watch)?;
        if self.withdrawn.is_none()
            && let Some(request) = self.waiting.front_mut()
            && let Some(reply) = questions::if_available(request.poll(watch))?
        {
            self.waiting.pop_front();
            send(input, reply).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const EXEC: &str = "item/commandExecution/requestApproval";
    const FILE: &str = "item/fileChange/requestApproval";
    use crate::{Store, questions::Answer};
    use anyhow::Context;

    fn running(store: &Store) -> anyhow::Result<(Session, Watch)> {
        let id = store.thread(1, "Codex", None)?;
        let db = store.writer()?;
        let prompt = db.query_row(
            "INSERT INTO messages(thread,role,body) VALUES(?,'user','Pick') RETURNING id",
            [id],
            |row| row.get(0),
        )?;
        let turn = crate::work::start(&db, id, prompt)?;
        Ok((
            Session {
                thread: "session".into(),
                turn: "one".into(),
                ..Session::default()
            },
            Watch::new(store, id, &turn, "Pick", None)?,
        ))
    }

    fn request(method: &str) -> Value {
        json!({"id":"q1","method":method,"params":{"threadId":"session","turnId":"one",
        "command":"pwd","cwd":"/tmp","reason":"Verify the folder","questions":[
            {"id":"a","question":"Choose","options":[{"label":"A"},{"label":"B"}]},
            {"id":"b","question":"Any notes?","options":null}
        ]}})
    }

    fn connector() -> Value {
        json!({"id":0,"method":approval::MCP,"params":{
            "threadId":"session","turnId":"one","serverName":"github","mode":"form",
            "message":"Run this tool?",
            "_meta":{"codex_approval_kind":"mcp_tool_call","tool_name":"create_repository",
                     "tool_params":{"name":"example","private":true}},
            "requestedSchema":{"type":"object","properties":{}}
        }})
    }

    #[test]
    fn connector_prompts_reach_the_window_on_full_access_threads() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::at(dir.path())?;
        let (state, watch) = running(&store)?;
        store.set_thread_reach(watch.id, Some(crate::Reach::Computer))?;
        let mut window = crate::access::Outside::default();
        for (allow, action) in [(true, "accept"), (false, "decline")] {
            let mut data = connector();
            if !allow {
                *data.pointer_mut("/params/turnId").context("turn")? = Value::Null;
            }
            let mut request = Pending::parse(&state, &data)?;
            assert!(request.poll(&watch)?.is_none());
            assert!(window.look(&watch));
            let shown = window.shown.as_ref().context("window prompt")?;
            for part in ["github", "create_repository", "example", "private"] {
                assert!(shown.what.contains(part));
            }
            store.decide(watch.id, &shown.ticket, allow)?;
            assert!(store.decide(watch.id, &shown.ticket, !allow).is_err());
            assert_eq!(
                request.poll(&watch)?,
                Some(json!({"id":0,"result":{
                "action":action,"content":allow.then(||json!({})),"_meta":null}}))
            );
            assert!(window.look(&watch));
            assert!(window.shown.is_none());
        }
        assert_eq!(store.decisions(watch.id)?.len(), 2);
        Ok(())
    }

    #[test]
    fn sudo_uses_one_call_or_one_turn_and_leaves_no_fake_user_decision() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::at(dir.path())?;
        let (state, watch) = running(&store)?;
        store.set_thread_reach(watch.id, Some(crate::Reach::Sudo))?;
        let mut access = request("item/permissions/requestApproval");
        let profile = json!({"network":{"enabled":true}});
        access
            .pointer_mut("/params")
            .and_then(Value::as_object_mut)
            .context("params")?
            .insert("permissions".into(), profile.clone());
        for (data, expected) in [
            (
                connector(),
                json!({"action":"accept","content":{},"_meta":null}),
            ),
            (request(EXEC), json!({"decision":"accept"})),
            (request(FILE), json!({"decision":"accept"})),
            (access, json!({"scope":"turn","permissions":profile})),
        ] {
            let mut pending = Pending::parse(&state, &data)?;
            assert_eq!(
                pending.poll(&watch)?,
                Some(json!({"id":data.get("id"),"result":expected}))
            );
            assert!(store.permission(watch.id)?.is_none());
        }
        assert!(watch.ask("shell tool")?.is_none());
        assert!(store.decisions(watch.id)?.is_empty());
        Ok(())
    }

    #[test]
    fn sudo_does_not_answer_anonymous_forms_unbound_requests_or_user_questions()
    -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::at(dir.path())?;
        let (state, watch) = running(&store)?;
        store.set_reach(crate::Reach::Sudo)?;
        for path in ["/params/turnId", "/params/_meta"] {
            let mut data = connector();
            *data.pointer_mut(path).context("field")? = Value::Null;
            let mut pending = Pending::parse(&state, &data)?;
            assert!(pending.poll(&watch)?.is_none());
            let shown = store.permission(watch.id)?.context("confirmation")?;
            store.decide(watch.id, &shown.ticket, false)?;
            let reply = pending.poll(&watch)?.context("reply")?;
            assert_eq!(reply.pointer("/result/action"), Some(&json!("decline")));
        }
        let mut question = Pending::parse(&state, &request(ASK))?;
        assert!(question.poll(&watch)?.is_none());
        assert!(
            store
                .permission(watch.id)?
                .context("question")?
                .is_question()
        );
        Ok(())
    }

    #[test]
    fn permissions_follow_live_access_without_overruling_a_ticket() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::at(dir.path())?;
        let (state, watch) = running(&store)?;
        store.set_reach(crate::Reach::Sudo)?;
        let mut queued = Pending::parse(&state, &connector())?;
        store.set_thread_reach(watch.id, Some(crate::Reach::Project))?;
        assert!(queued.poll(&watch)?.is_none());
        let shown = store.permission(watch.id)?.context("confirmation")?;
        store.decide(watch.id, &shown.ticket, false)?;
        store.set_thread_reach(watch.id, None)?;
        let reply = queued.poll(&watch)?.context("reply")?;
        assert_eq!(reply.pointer("/result/action"), Some(&json!("decline")));
        assert!(
            Pending::parse(&state, &connector())?
                .poll(&watch)?
                .is_some()
        );
        let old = Watch::new(&store, watch.id, "old", "test", None)?;
        assert!(Pending::parse(&state, &connector())?.poll(&old).is_err());
        assert!(old.ask("stale").is_err());
        store.stop_turn(watch.id, &watch.turn, crate::turn::Origin::Local)?;
        assert!(Pending::parse(&state, &connector())?.poll(&watch).is_err());
        assert!(watch.ask("stopped").is_err());
        Ok(())
    }

    #[test]
    fn sudo_resumes_a_pending_call_without_answering_personal_confirmations() -> anyhow::Result<()>
    {
        let dir = tempfile::tempdir()?;
        let store = Store::at(dir.path())?;
        let (state, watch) = running(&store)?;
        let mut call = Pending::parse(&state, &connector())?;
        assert!(call.poll(&watch)?.is_none());
        let ticket = store.permission(watch.id)?.context("pending")?.ticket;
        store.set_thread_reach(watch.id, Some(crate::Reach::Sudo))?;
        let block = store.writer()?;
        block.execute_batch("BEGIN IMMEDIATE")?;
        assert!(questions::if_available(call.poll(&watch))?.is_none());
        block.execute_batch("ROLLBACK")?;
        let result = call.poll(&watch)?.context("auto")?;
        assert_eq!(result.pointer("/result/action"), Some(&json!("accept")));
        assert!(store.permission(watch.id)?.is_none());
        assert!(store.decide(watch.id, &ticket, true).is_err());
        assert!(store.decisions(watch.id)?.is_empty());

        let mut unbound = connector();
        *unbound.pointer_mut("/params/turnId").context("id")? = Value::Null;
        let mut prompt = Pending::parse(&state, &unbound)?;
        assert!(prompt.poll(&watch)?.is_none());
        assert!(prompt.poll(&watch)?.is_none());
        assert!(store.permission(watch.id)?.is_some());
        Ok(())
    }

    #[test]
    fn a_writer_collision_preserves_the_pending_question_and_answer() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::at(dir.path())?;
        let (state, watch) = running(&store)?;
        let mut request = Pending::parse(&state, &connector())?;
        let blocking = store.writer()?;
        blocking.execute_batch("BEGIN IMMEDIATE")?;
        assert!(questions::if_available(request.poll(&watch))?.is_none());
        blocking.execute_batch("ROLLBACK")?;
        assert!(request.poll(&watch)?.is_none());
        let shown = store.permission(watch.id)?.context("posted")?;
        store.decide(watch.id, &shown.ticket, true)?;
        blocking.execute_batch("BEGIN IMMEDIATE")?;
        assert!(questions::if_available(request.poll(&watch))?.is_none());
        blocking.execute_batch("ROLLBACK")?;
        assert_eq!(
            request
                .poll(&watch)?
                .context("reply")?
                .pointer("/result/action"),
            Some(&json!("accept"))
        );
        assert_eq!(store.decisions(watch.id)?.len(), 1);
        Ok(())
    }

    #[test]
    fn invalid_or_stale_connector_forms_cannot_be_approved() -> anyhow::Result<()> {
        let state = Session {
            thread: "session".into(),
            turn: "one".into(),
            ..Session::default()
        };
        for (key, value) in [
            ("/params/threadId", json!("other")),
            ("/params/turnId", json!("earlier")),
            ("/params/mode", json!("url")),
            ("/params/mode", json!("openai/userVerification")),
            (
                "/params/requestedSchema/properties",
                json!({"password":{"type":"string"}}),
            ),
            ("/params/_meta/codex_approval_kind", json!("other")),
            ("/params/message", json!("x".repeat(8192))),
        ] {
            let mut data = connector();
            *data.pointer_mut(key).context("field")? = value;
            assert!(Pending::parse(&state, &data).is_err());
        }
        Ok(())
    }

    #[test]
    fn extra_permissions_use_only_the_reviewed_turn_and_scope() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::at(dir.path())?;
        let (state, watch) = running(&store)?;
        let mut data = request("item/permissions/requestApproval");
        data.pointer_mut("/params")
            .and_then(Value::as_object_mut)
            .context("params")?
            .insert(
                "permissions".into(),
                json!({"network":{"enabled":true},"fileSystem":null}),
            );
        for (allowed, granted) in [
            (true, json!({"network":{"enabled":true}})),
            (false, json!({})),
        ] {
            let mut pending = Pending::parse(&state, &data)?;
            assert!(pending.poll(&watch)?.is_none());
            let p = store.permission(watch.id)?.context("question")?;
            assert!(p.what.contains("network"));
            store.decide(watch.id, &p.ticket, allowed)?;
            assert_eq!(
                pending.poll(&watch)?,
                Some(json!({"id":"q1","result":{"permissions":granted,"scope":"turn"}}))
            );
        }
        Ok(())
    }

    #[test]
    fn native_questions_keep_ids_and_validate_answers() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::at(dir.path())?;
        let (state, watch) = running(&store)?;
        let id = watch.id;
        let mut pending = Pending::parse(&state, &request(ASK))?;
        assert!(pending.poll(&watch)?.is_none());
        let ticket = store.permission(id)?.context("first")?.ticket;
        assert!(store.decide(id, &ticket, true).is_err());
        for selected in [vec![], vec![0, 1], vec![2]] {
            let a = Answer {
                selected: selected.into_iter().collect(),
                ..Answer::default()
            };
            assert!(store.submit_answer(id, &ticket, &a).is_err());
        }
        let a = Answer {
            selected: [1].into(),
            ..Answer::default()
        };
        store.submit_answer(id, &ticket, &a)?;
        assert!(store.submit_answer(id, &ticket, &a).is_err());
        assert!(pending.poll(&watch)?.is_none());
        assert!(pending.poll(&watch)?.is_none());
        let second = store.permission(id)?.context("second")?.ticket;
        assert!(store.submit_answer(id, &ticket, &a).is_err());
        store.submit_answer(
            id,
            &second,
            &Answer {
                text: "Thanks".into(),
                ..Answer::default()
            },
        )?;
        assert_eq!(
            pending.poll(&watch)?,
            Some(json!({"id":"q1","result":{"answers":{
            "a":{"answers":["B"]},"b":{"answers":["Thanks"]}}}}))
        );
        assert_eq!(store.decisions(id)?.len(), 2);
        Ok(())
    }

    #[test]
    fn approvals_respond_only_to_the_reviewed_turn() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::at(dir.path())?;
        let (state, watch) = running(&store)?;
        for (method, allowed, decision) in [(EXEC, false, "decline"), (FILE, true, "accept")] {
            let mut pending = Pending::parse(&state, &request(method))?;
            assert!(pending.poll(&watch)?.is_none());
            let p = store.permission(watch.id)?.context("permission")?;
            assert!(p.what.contains("Verify the folder"));
            assert!(
                store
                    .decide_on_turn(watch.id, "old", &p.ticket, true)
                    .is_err()
            );
            store.decide_on_turn(watch.id, &watch.turn, &p.ticket, allowed)?;
            assert_eq!(
                pending.poll(&watch)?,
                Some(json!({"id":"q1","result":{"decision":decision}}))
            );
        }
        let cards = store.decisions(watch.id)?;
        assert_eq!(cards.first().context("deny")?.2.answer.text, "Denied");
        assert_eq!(cards.last().context("approve")?.2.answer.text, "Approved");
        assert!(Pending::parse(&state, &request("unknown")).is_err());
        let mut secret = request(ASK);
        *secret.pointer_mut("/params/questions/0").context("item")? =
            json!({"id":"a","question":"Password","isSecret":true});
        assert!(Pending::parse(&state, &secret).is_err());
        Ok(())
    }

    #[test]
    fn a_withdrawn_question_cannot_be_answered() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::at(dir.path())?;
        let (state, watch) = running(&store)?;
        let mut pending = Pending::parse(&state, &request(ASK))?;
        assert!(pending.poll(&watch)?.is_none());
        let key = store.permission(watch.id)?.context("request")?.ticket;
        let mut queue = super::Queue {
            waiting: VecDeque::from([pending]),
            withdrawn: None,
        };
        let blocking = store.writer()?;
        blocking.execute_batch("BEGIN IMMEDIATE")?;
        queue.resolved(
            &watch,
            &state,
            &json!({"method":"serverRequest/resolved",
            "params":{"threadId":"session","requestId":"q1"}}),
        )?;
        assert!(queue.active());
        assert!(queue.waiting.is_empty());
        blocking.execute_batch("ROLLBACK")?;
        queue.clear_withdrawn(&watch)?;
        assert!(!queue.active());
        assert!(
            store
                .submit_answer(
                    watch.id,
                    &key,
                    &Answer {
                        skipped: true,
                        ..Answer::default()
                    }
                )
                .is_err()
        );
        assert!(store.decisions(watch.id)?.is_empty());
        Ok(())
    }
}
