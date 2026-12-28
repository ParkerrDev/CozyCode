//! Refresh the running app server in place. Reload replies are independent
//! of startup, approvals and steering, including on older Codex releases.
use super::{Session, send};
use crate::{Result, run::Request};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use tokio::process::ChildStdin;

const MCP: &str = "cozy-mcp";
const SKILLS: &str = "cozy-skills";
const NOTICE: &str = "cozy-reloaded";

#[derive(Default)]
pub(super) struct Refresh {
    previous: Option<crate::abilities::Stamp>,
    pending: Option<Instant>,
    mcp: Option<bool>,
    skills: Option<bool>,
    again: bool,
    requested: bool,
}

impl Refresh {
    pub(super) fn new(req: &Request) -> Self {
        Self {
            previous: Some(stamp(req)),
            ..Self::default()
        }
    }

    pub(super) async fn poll(
        &mut self,
        req: &Request,
        state: &Session,
        stdin: &mut ChildStdin,
    ) -> Result<()> {
        if state.turn.is_empty() || req.lean {
            return Ok(());
        }
        let current = stamp(req);
        if let Some(old) = self.previous.replace(current) {
            self.again |= old != current;
            self.requested |= old.signal != current.signal;
        }
        if self
            .pending
            .is_some_and(|start| start.elapsed() > Duration::from_secs(30))
        {
            self.pending = None;
        }
        if !self.again || self.pending.is_some() {
            return Ok(());
        }
        self.again = false;
        self.pending = Some(Instant::now());
        self.mcp = None;
        self.skills = None;
        send(stdin, json!({"id":MCP,"method":"config/mcpServer/reload"})).await?;
        send(
            stdin,
            json!({"id":SKILLS,"method":"skills/list","params":{
            "cwds":[req.roots.first()],"forceReload":true}}),
        )
        .await
    }

    pub(super) async fn reply(
        &mut self,
        state: &Session,
        data: &Value,
        stdin: &mut ChildStdin,
    ) -> Result<bool> {
        let ok = data.get("result").is_some();
        match data.get("id").and_then(Value::as_str) {
            Some(MCP) => self.mcp = Some(ok),
            Some(SKILLS) => self.skills = Some(ok),
            Some(NOTICE) => return Ok(true),
            _ => return Ok(false),
        }
        if let (Some(mcp), Some(skills)) = (self.mcp, self.skills) {
            self.pending = None;
            if !self.again && std::mem::take(&mut self.requested) && !state.turn.is_empty() {
                let text = if mcp && skills {
                    "CozyCode refreshed MCP configuration and skill discovery. Search tools again and read changed skills before use."
                } else {
                    "CozyCode could not refresh all tools. Check the provider configuration before relying on the new tools."
                };
                send(stdin,json!({"id":NOTICE,"method":"turn/steer","params":{
                    "threadId":state.thread,"expectedTurnId":state.turn,"input":[{"type":"text","text":text}]}})).await?;
            }
        }
        Ok(true)
    }
}

fn stamp(req: &Request) -> crate::abilities::Stamp {
    let folder = req.roots.first().map_or_else(PathBuf::new, PathBuf::from);
    let signal = req.watch.as_ref().and_then(|w| w.scratch.as_deref());
    req.profile.ability_stamp(&folder, signal)
}
