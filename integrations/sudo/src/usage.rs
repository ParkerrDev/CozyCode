//! What `cozycode sudo help` says.

/// The help text, for this version.
#[must_use]
pub fn help() -> String {
    HELP.replace("{version}", env!("CARGO_PKG_VERSION"))
}

const HELP: &str = "\
cozycode sudo {version}: run privileged commands on behalf of an AI agent without
showing it your password.

SETUP
  cozycode sudo setup              Store your password. Asks once, on the terminal.
  cozycode sudo install-claude     Register the MCP server, hooks and skill with Claude Code.
  cozycode sudo status             What is configured. Never prints the credential.
  cozycode sudo doctor             Check the security posture and report gaps honestly.

USE
  cozycode sudo run -- <command>   Run one command with the credential available.
  cozycode sudo mcp                Speak MCP on stdin/stdout. Claude Code starts this for you.

CONTAINMENT
  cozycode sudo revoke             Destroy the stored credential everywhere. Use after any leak.
  cozycode sudo scrub [--paranoid] Filter stdin, removing the credential. Exit 10 if found.
  cozycode sudo scrub-transcript   Remove the credential from Claude Code session transcripts.
  cozycode sudo audit [-n N]       Show recent privileged actions.
  cozycode sudo policy ...         Inspect and edit what the agent is allowed to run.

Run `cozycode sudo doctor` after setup. It will tell you what this does not protect
against, which is worth reading before you trust it.
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_help_names_this_version_and_every_command() {
        let text = help();
        assert!(text.starts_with(&format!(
            "cozycode sudo {}: run privileged commands",
            env!("CARGO_PKG_VERSION")
        )));
        for command in [
            "setup",
            "install-claude",
            "status",
            "doctor",
            "run --",
            "mcp",
            "revoke",
            "scrub",
            "scrub-transcript",
            "audit",
            "policy",
        ] {
            assert!(
                text.contains(&format!("  cozycode sudo {command}")),
                "{command}"
            );
        }
        assert!(text.ends_with("worth reading before you trust it.\n"));
    }
}
