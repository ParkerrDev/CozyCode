//! Where each agent looks for skills and keeps its config, honouring the
//! environment variables OpenCode honours.
//!
//! `XDG_CONFIG_HOME` moves OpenCode's config folder and its skills root with
//! it (the context's `config_home` already says where that is), and so do
//! `XDG_CACHE_HOME` and `XDG_DATA_HOME` for its fetched skills and its MCP
//! token file. `OPENCODE_CONFIG_DIR` adds a second root and takes none away.
//! `OPENCODE_CONFIG` and `OPENCODE_CONFIG_CONTENT` each merge a further
//! config in. `OPENCODE_DISABLE_EXTERNAL_SKILLS` stops OpenCode reading
//! Claude Code's and the shared `~/.agents` roots.

use crate::model::{Agent, Scope};
use reclaim::Context;
use std::path::{Path, PathBuf};

/// The environment variables the inventory reads, read once and passed in,
/// so tests can say what they are.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Environment {
    pub opencode_config_dir: Option<String>,
    pub opencode_config: Option<String>,
    /// The inline config: parsed for its `mcp` table and never shown.
    pub opencode_config_content: Option<String>,
    pub opencode_disable_external_skills: bool,
}

impl Environment {
    /// The variables as this process has them.
    #[must_use]
    pub fn from_process() -> Self {
        let get = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
        Self {
            opencode_config_dir: get("OPENCODE_CONFIG_DIR"),
            opencode_config: get("OPENCODE_CONFIG"),
            opencode_config_content: get("OPENCODE_CONFIG_CONTENT"),
            opencode_disable_external_skills: get("OPENCODE_DISABLE_EXTERNAL_SKILLS").is_some(),
        }
    }

    /// The folder `OPENCODE_CONFIG_DIR` adds, where it is absolute and is not
    /// the default one.
    #[must_use]
    pub fn extra_opencode_dir(&self, context: &Context) -> Option<PathBuf> {
        let extra = self.opencode_config_dir.as_deref()?.trim_end_matches('/');
        let extra = Path::new(extra);
        (extra.is_absolute() && extra != opencode_dir(context)).then(|| extra.to_path_buf())
    }
}

/// How an inventory is taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub env: Environment,
    /// The token estimate's divisor: 4 matches Claude Code's browser, 3 is
    /// closer to how newer models count dense technical prose.
    pub divisor: u32,
    /// Where processes are listed: `/proc`.
    pub proc_root: PathBuf,
}

impl Options {
    /// The process's own environment, a divisor of 4, and `/proc`.
    #[must_use]
    pub fn from_process() -> Self {
        Self {
            env: Environment::from_process(),
            divisor: 4,
            proc_root: PathBuf::from("/proc"),
        }
    }
}

/// One folder of skills, and the agents that read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Root {
    pub path: PathBuf,
    pub agents: Vec<Agent>,
    pub scope: Scope,
    /// The plugin it belongs to, for a Claude Code plugin's skills.
    pub plugin: Option<PluginRoot>,
}

/// What a plugin's root carries onto its skills.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginRoot {
    pub id: String,
    pub name: String,
    pub marketplace: String,
    pub sha: Option<String>,
}

/// OpenCode's config folder.
#[must_use]
pub fn opencode_dir(context: &Context) -> PathBuf {
    context.config_home.join("opencode")
}

/// Claude Code's folder.
#[must_use]
pub fn claude_dir(context: &Context) -> PathBuf {
    context.home.join(".claude")
}

fn root(path: PathBuf, agents: &[Agent], scope: Scope) -> Root {
    Root {
        path,
        agents: agents.to_vec(),
        scope,
        plugin: None,
    }
}

/// Every folder of skills the agents read, other than plugins', in a fixed
/// order. Cursor reads nine folders, four of them other agents'; Pi, Qwen
/// Code and Antigravity read only their own.
#[must_use]
pub fn skill_roots(context: &Context, env: &Environment) -> Vec<Root> {
    use Agent::{Antigravity, Claude, Codex, Cursor, Grok, Opencode, Pi, Qwen};
    let home = &context.home;
    let external = !env.opencode_disable_external_skills;
    let claude: &[Agent] = if external {
        &[Claude, Cursor, Opencode]
    } else {
        &[Claude, Cursor]
    };
    let shared: &[Agent] = if external {
        &[Codex, Cursor, Opencode]
    } else {
        &[Codex, Cursor]
    };
    let mut roots = vec![
        root(home.join(".claude/skills"), claude, Scope::User),
        root(
            opencode_dir(context).join("skills"),
            &[Opencode],
            Scope::User,
        ),
        root(home.join(".codex/skills"), &[Codex, Cursor], Scope::User),
        root(home.join(".agents/skills"), shared, Scope::Shared),
        root(
            context.cache_home.join("opencode/skills"),
            &[Opencode],
            Scope::Fetched,
        ),
        root(home.join(".pi/agent/skills"), &[Pi], Scope::User),
        root(home.join(".cursor/skills"), &[Cursor], Scope::User),
        root(
            home.join(".cursor/skills-cursor"),
            &[Cursor],
            Scope::Bundled,
        ),
        root(home.join(".cursor/cloud-skills"), &[Cursor], Scope::Fetched),
        root(home.join(".grok/skills"), &[Grok, Cursor], Scope::User),
        root(home.join(".qwen/skills"), &[Qwen], Scope::User),
        root(
            home.join(".gemini/config/skills"),
            &[Antigravity],
            Scope::User,
        ),
    ];
    if let Some(extra) = env.extra_opencode_dir(context) {
        roots.push(root(extra.join("skills"), &[Opencode], Scope::User));
    }
    roots
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opencode_reads_the_others_unless_told_not_to() {
        let context = Context::under(Path::new("/home/me"), 0).unwrap();
        let mut env = Environment::default();
        let roots = skill_roots(&context, &env);
        assert!(roots[0].agents.contains(&Agent::Opencode));
        assert_eq!(roots.len(), 12);
        env.opencode_disable_external_skills = true;
        env.opencode_config_dir = Some("/elsewhere/oc/".into());
        let roots = skill_roots(&context, &env);
        assert!(!roots[0].agents.contains(&Agent::Opencode));
        assert_eq!(
            roots.last().unwrap().path,
            Path::new("/elsewhere/oc/skills")
        );
        env.opencode_config_dir = Some("relative".into());
        assert_eq!(skill_roots(&context, &env).len(), 12);
    }
}
