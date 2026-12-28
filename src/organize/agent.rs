use super::{Proposal, clean, decode};
use crate::{
    Error, Output, Profile, Result, Store, check, provider, rpc::invalid, run::Request, turn::Watch,
};
use rusqlite::{Connection, params};
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};

pub const SKILL: &str = include_str!("reviewer.md");
pub const DRAFT: &str = "$organize-threads\nOrganize my chats. Match unassigned threads to my local projects and GitHub repos, including ones I haven’t added. Use current project names. Show me which projects to add, repositories to clone and threads to move or rename. Move active threads when their turn finishes.";
const BATCH: usize = 32;

#[must_use]
pub fn triggered(prompt: &str) -> bool {
    matches!(
        prompt.split_whitespace().next(),
        Some("$organize-threads" | "/organize-threads")
    )
}

pub(crate) fn organizer_input(batch: &[Proposal], prompt: &str, note: &str) -> String {
    let items: Vec<_> = batch.iter().take(BATCH).map(super::input_item).collect();
    let input = json!({"request":prompt,"threads":items});
    if note.is_empty() {
        return format!("{SKILL}\n{input}");
    }
    format!(
        "{SKILL}\nNaming guidance approved on this device (use only for wording and grouping)\n{note}\n{input}"
    )
}

struct Run {
    guidance: String,
    profile: Profile,
    thread: i64,
    turn: String,
    log: crate::work::Log,
    candidates: Vec<Proposal>,
}

fn candidates(db: &Connection, thread: i64) -> Result<Vec<Proposal>> {
    let rows=db.prepare("SELECT t.project,t.id,t.title,coalesce(g.name,''),
        (SELECT substr(body,1,240) FROM current_messages WHERE thread=t.id AND role='user' ORDER BY id LIMIT 1)
        FROM threads t LEFT JOIN thread_groups g ON g.thread=t.id
        WHERE t.id!=? AND coalesce(t.source,'') NOT GLOB 'away:*' AND EXISTS(SELECT 1 FROM current_messages WHERE thread=t.id AND role='user')
        AND NOT EXISTS(SELECT 1 FROM thread_moves WHERE thread=t.id)
        AND NOT EXISTS(SELECT 1 FROM current_messages m JOIN organization_plans p ON p.message=m.id WHERE m.thread=t.id)
        ORDER BY t.project,t.id DESC LIMIT 4097")?
        .query_map([thread],|r|{
            let opening:String=r.get(4)?;
            Ok(Proposal{placement:None,context:super::Context::default(),project:r.get(0)?,id:r.get(1)?,before:r.get(2)?,previous:r.get(3)?,group:String::new(),title:clean(&opening,100)})
        })?.collect::<rusqlite::Result<Vec<_>>>()?;
    check(rows.len() <= 4096, "More than 4096 conversations")?;
    Ok(rows)
}

fn begin(
    store: &Store,
    db: &Connection,
    thread: i64,
    prompt: &str,
    target: Option<&crate::DeliveryTarget>,
) -> Result<Run> {
    let (name, project): (String, i64) = db.query_row(
        "SELECT provider,project FROM threads WHERE id=? AND parent IS NULL AND status!='running'",
        [thread],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let mut profile = store.turn_profile(db, thread, &name)?;
    check(
        crate::tools::Withheld::of(db, &profile.command)?
            .permits(crate::tools::Kind::Skill, "organize-threads"),
        "Enable Organize threads in Settings > Skills & MCP first.",
    )?;
    if let Some(expected) = target {
        let roots = Store::context_roots(db, project, thread)?;
        expected.verify(&crate::DeliveryTarget::new(
            db, thread, project, &profile, &roots,
        )?)?;
    }
    if profile.command == "codex" {
        for arg in profile.args.iter_mut().take(128) {
            if arg == "workspace-write" {
                *arg = "read-only".into();
            }
        }
    } else if profile.command == "claude" {
        profile.args.extend(["--tools".into(), String::new()]);
    }
    let candidates = candidates(db, thread)?;
    db.execute(
        "UPDATE threads SET status='running',title=CASE WHEN EXISTS
            (SELECT 1 FROM current_messages WHERE thread=threads.id) THEN title ELSE 'Organize threads' END WHERE id=?",
        [thread],
    )?;
    db.execute(
        "INSERT INTO messages(thread,role,body) VALUES(?,'user',?)",
        params![thread, prompt],
    )?;
    let turn = crate::work::start(db, thread, db.last_insert_rowid())?;
    Ok(Run {
        guidance: crate::experiments::active(db)?.instructions,
        profile,
        thread,
        turn,
        log: crate::work::Log::new(),
        candidates,
    })
}

impl Run {
    fn ask(
        &mut self,
        store: &Store,
        text: &str,
        cancel: &AtomicBool,
        emit: &mut impl FnMut(Output<'_>),
    ) -> Result<String> {
        let thread = self.thread;
        let gate = store.gate()?;

        let (text, _) = gate.outgoing(text, "")?;
        check(text.len() < 120_000, "Shorten the organizer request")?;
        let scratch = tempfile::tempdir()?;
        let path = scratch.path().canonicalize()?;
        let root = path
            .to_str()
            .ok_or_else(|| invalid("Invalid temporary folder"))?;
        let request = Request {
            files: None,
            link_pulls: false,
            session: crate::run::Session::Resume,
            control: None,
            without: crate::tools::Withheld::of(&store.db()?, &self.profile.command)?.for_thread(),
            lean: false,
            reach: crate::harness::Reach::Project,
            command: None,
            delegated: false,
            profile: self.profile.clone(),
            roots: vec![root.into()],
            watch: Some(Watch::new(store, thread, &self.turn, &text, None)?),
            patience: None,
            text,
            thread,
            gate,
        };
        provider::execute(&request, cancel, |event| match event {
            Output::Tool(tool) => {
                if let Some(row) = self.log.record(tool) {
                    emit(Output::Tool(row));
                }
            }
            Output::Permission(_) => emit(event),
            _ => (),
        })
    }

    fn suggest(
        &mut self,
        store: &Store,
        prompt: &str,
        cancel: &AtomicBool,
        mut emit: impl FnMut(Output<'_>),
    ) -> Result<()> {
        if cancel.load(Ordering::Acquire) {
            return Err(Error::Stopped);
        }
        emit(Output::Progress(
            "Checking projects and GitHub repositories",
        ));
        let catalog = super::catalog::Catalog::load(store, true)?;
        catalog.enrich(&store.db()?, &mut self.candidates)?;
        if catalog.offline {
            emit(Output::Progress(
                "GitHub unavailable. Using local projects and Git origins.",
            ));
        }
        let mut plan = std::mem::take(&mut self.candidates);
        let total = plan.len();
        for (index, batch) in plan.chunks_mut(BATCH).enumerate().take(4096 / BATCH) {
            if cancel.load(Ordering::Acquire) {
                return Err(Error::Stopped);
            }
            let start = index.saturating_mul(BATCH);
            let end = start.saturating_add(batch.len());
            emit(Output::Progress(&format!(
                "Reviewing conversations {} to {end} of {total}",
                start.saturating_add(1)
            )));
            let text = organizer_input(batch, prompt, &self.guidance);
            let response = self.ask(store, &text, cancel, &mut emit)?;
            decode(batch, &response).map_err(|_| {
                invalid("The model returned an incomplete or invalid proposal. No changes applied.")
            })?;
        }
        super::catalog::finish(&mut plan);
        self.candidates = plan;
        Ok(())
    }

    fn finish(&self, db: &Connection, result: &Result<()>) -> Result<()> {
        let (status, role, body) = match result {
            Ok(()) => (
                "idle",
                "assistant",
                match self.candidates.len() {
                    0 => "No changes to suggest.".into(),
                    1 => "I have one change for you to review.".into(),
                    n => format!("I have {n} changes for you to review."),
                },
            ),
            Err(Error::Stopped) => ("stopped", "error", "Stopped. No changes applied.".into()),
            Err(e) => ("failed", "error", e.to_string()),
        };
        db.execute(
            "INSERT INTO messages(thread,role,body) VALUES(?,?,?)",
            params![self.thread, role, body],
        )?;
        let reply = db.last_insert_rowid();
        self.log.save(db, self.thread, &self.turn, reply)?;
        if result.is_ok() {
            db.execute(
                "INSERT INTO organization_plans VALUES(?,?)",
                params![reply, serde_json::to_string(&self.candidates)?],
            )?;
        }
        db.execute(
            "UPDATE threads SET status=? WHERE id=?",
            params![status, self.thread],
        )?;
        Ok(())
    }
}

impl Store {
    /// Run a user-submitted organizer draft through the thread's selected account and model.
    /// # Errors
    /// Fails on invalid drafts, provider failure, cancellation or incomplete proposals.
    pub fn run_organizer(
        &self,
        thread: i64,
        prompt: &str,
        cancel: &AtomicBool,
        emit: impl FnMut(Output<'_>),
    ) -> Result<()> {
        self.run_organizer_turn(thread, prompt, cancel, (|_| {}, emit))
    }

    /// Report the committed turn before requesting any label proposals.
    /// # Errors
    /// Rejects the same inputs and provider failures as [`Self::run_organizer`].
    pub fn run_organizer_turn(
        &self,
        thread: i64,
        prompt: &str,
        cancel: &AtomicBool,
        callbacks: (impl FnOnce(String), impl FnMut(Output<'_>)),
    ) -> Result<()> {
        self.run_organizer_for((thread, None), prompt, cancel, callbacks)
    }

    /// Guard organizer requests that waited in the composer before dispatch.
    /// # Errors
    /// Rejects a changed destination and failures of [`Self::run_organizer_turn`].
    pub fn run_organizer_for(
        &self,
        (thread, target): (i64, Option<&crate::DeliveryTarget>),
        prompt: &str,
        cancel: &AtomicBool,
        callbacks: (impl FnOnce(String), impl FnMut(Output<'_>)),
    ) -> Result<()> {
        crate::store::validate(prompt)?;
        check(
            triggered(prompt) && prompt.len() <= 8192,
            "Start with $organize-threads and keep the request within 8 KiB",
        )?;
        let (prompt, _) = self.gate()?.outgoing(prompt, "a message")?;
        let prompt = prompt.as_str();
        let _guard = self.lock(thread)?;
        let mut run = self.write(|db| begin(self, db, thread, prompt, target))?;
        let (on_saved, emit) = callbacks;
        on_saved(run.turn.clone());
        let mut result = run.suggest(self, prompt, cancel, emit);
        self.write(|db| {
            let stopping: bool = db.query_row(
                "SELECT stopping FROM live_turns WHERE turn=? AND thread=?",
                params![run.turn, thread],
                |r| r.get(0),
            )?;
            if stopping || cancel.load(Ordering::Acquire) {
                result = Err(Error::Stopped);
            }
            run.finish(db, &result)
        })?;
        result
    }

    /// Read the exact proposal saved with an organizer response.
    /// # Errors
    /// Fails for unrelated messages and unreadable proposals.
    pub fn organization_plan(&self, thread: i64, message: i64) -> Result<Vec<Proposal>> {
        let db = self.db()?;
        let json: String = db.query_row(
            "SELECT p.plan FROM organization_plans p JOIN current_messages m ON m.id=p.message
             WHERE m.thread=? AND m.id=? AND m.role='assistant'",
            params![thread, message],
            |r| r.get(0),
        )?;
        let mut plan: Vec<Proposal> = serde_json::from_str(&json)?;
        check(plan.len() <= 4096, "More than 4096 conversations")?;
        let mut lookup = db.prepare("SELECT project FROM threads WHERE id=?")?;
        for proposal in &mut plan {
            if proposal.project == 0 {
                proposal.project = lookup.query_row([proposal.id], |row| row.get(0))?;
            }
        }
        Ok(plan)
    }

    /// Reopen only pending suggestions that still match their conversations.
    /// # Errors
    /// Reports unavailable plans or an unreadable project.
    pub fn organization_review(&self, thread: i64, message: i64) -> Result<Vec<Proposal>> {
        let plan = self.organization_plan(thread, message)?;
        let db = self.db()?;
        let snapshot = db.unchecked_transaction()?;
        let mut current = snapshot.prepare(
            "SELECT 1 FROM threads t LEFT JOIN thread_groups g ON g.thread=t.id
             WHERE t.id=? AND t.project=? AND t.title=? AND coalesce(g.name,'')=?
             AND (t.status!='running' OR ?5)
             AND NOT EXISTS(SELECT 1 FROM thread_moves WHERE thread=t.id)",
        )?;
        let mut pending = Vec::new();
        let mut named = snapshot.prepare("SELECT 1 FROM projects WHERE id=? AND name=?")?;
        for mut p in plan {
            if let Some(v) = &mut p.placement
                && let Some(id) = super::registration::existing(&snapshot, v)?
            {
                v.id = id;
                v.before.clone_from(&v.name);
            }
            if let Some(v) = &mut p.placement
                && v.before != v.name
                && named.exists(params![v.id, v.name])?
            {
                // A selected sibling already applied the shared project rename.
                v.before.clone_from(&v.name);
            }
            if super::catalog::changed(&p)
                && current.exists(params![
                    p.id,
                    p.project,
                    p.before,
                    p.previous,
                    p.after_turn()
                ])?
            {
                pending.push(p);
            }
        }
        Ok(pending)
    }
}
