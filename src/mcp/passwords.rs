//! Passwords share the thread's server, including changes to access mid-turn.
use super::Server;
use crate::Result;
use keep::{fill::AgentBrowser, person::Desktop, store::SecretTool, tools::Deps};
use serde_json::{Value, json};

impl Server<'_> {
    pub(super) fn passwords_allowed(&self) -> Result<bool> {
        let Some(id) = self.here else {
            return Ok(false);
        };
        if !self.store.agent_control()? || !self.reach()?.free() {
            return Ok(false);
        }
        let db = self.store.db()?;
        let provider: String =
            db.query_row("SELECT provider FROM threads WHERE id=?", [id], |r| {
                r.get(0)
            })?;
        let profile = self.store.profile(&provider)?;
        // Honor an existing opt-out even after the separate server is gone.
        Ok(!db.query_row(
            "SELECT EXISTS(SELECT 1 FROM tools_off WHERE agent=? AND kind='server' AND name='keep')",
            [profile.command], |r| r.get::<_, bool>(0),
        )?)
    }

    pub(super) fn passwords(&self, name: &str, args: &Value) -> Value {
        if !self.passwords_allowed().unwrap_or(false) {
            return json!({"isError": true, "content": [{"type":"text",
                "text": "CozyCode password tools are unavailable to this thread."}]});
        }
        let _ = cozycode_sudo::harden::harden_process();
        let deps = Deps {
            keyring: &SecretTool,
            person: &Desktop,
            browser: &AgentBrowser::default(),
        };
        keep::mcp::result_of(&deps, &json!({"name": name, "arguments": args}))
    }
}
