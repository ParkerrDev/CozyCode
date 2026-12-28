# skills

Every skill, plugin and MCP server the coding agents on this machine load,
what each one adds to every turn, and the copies of a skill nobody needs
twice.

It is a port of [Agent Skills Manager](https://github.com/oliwier-xiao/agent-skills-manager)
by oliwier-xiao, MIT licensed (see `LICENSE`), from commit `b5525c0`. That
project is a Python helper, `bin/agent-skills`, behind a QML panel for the
Omarchy bar. This crate is the helper, in Rust, with the panel's data as serde
types. The panel itself is not here: steward has one panel for everything.

## What it does

`skills::inventory(&context)` reads, and changes nothing:

- the skill roots of Claude Code, OpenCode, Codex, Cursor, Pi and Grok, the
  shared `~/.agents/skills`, Codex's `.system` skills, Cursor's bundled and
  fetched skills, OpenCode's fetched skills, and the skills inside installed
  Claude Code plugins (at the install path `installed_plugins.json` records);
- which agent sees each skill, and in which state (`skillOverrides`, a
  disabled plugin);
- the tokens each skill's listing adds to every turn, per agent: name,
  description and `when_to_use`, divided by 4 (or 3), rounded half up;
- the invoke command in each agent's spelling, and the choices an
  `argument-hint` documents;
- MCP servers by name: which agents load each, its transport, its command or
  URL with anything secret-shaped hidden, whether it is on, and whether
  OpenCode's stored token has expired;
- which agents are running now, from `/proc/<pid>/comm`;
- flags that need a look: drift between copies, a name mismatch, no or a long
  description, an unquoted colon in the frontmatter, an expired token, a
  duplicate;
- what agent-sync manages, from its hub's `skills.json`, `mcp.json` and
  `state.json`, and from which machine.

No secret is reported: environment tables and header tables are never read
into the output, and the token file is asked only for an expiry.

`skills::Duplicates` is the scanner `skills.duplicates`. Copies of a skill are
found by name, by a fingerprint of the folder (`SKILL.md` and every file
beside it), or by a description that is the same once case and punctuation
are set aside. The copy kept is the one that reaches the most agents, and
another copy is offered for the Trash only when every agent that reads it
reads a copy that stays. A link to a copy, or a root that is a link to
another root, is the same folder and never a duplicate. Copies agent-sync
manages, plugin and bundled copies, and copies reached only through links are
refused with the reason.

## Kept, changed and left out

Kept: the roots and which agents read them, the environment variables
(`XDG_CONFIG_HOME`, `XDG_CACHE_HOME`, `XDG_DATA_HOME`, `OPENCODE_CONFIG_DIR`,
`OPENCODE_CONFIG`, `OPENCODE_CONFIG_CONTENT`,
`OPENCODE_DISABLE_EXTERNAL_SKILLS`), the careful file reading (no link
followed at a `SKILL.md`, no fifo blocked on, one hard link, owner and mode
checked), JSONC, the forgiving frontmatter reader, the token estimate, the
invocations, argument hints, drift and variants, the keyword classifier, the
secret redaction, and the bounds on every walk.

Changed: Grok is an agent of its own (its `~/.grok/skills` and the MCP
servers in `~/.grok/config.toml`); Cursor's MCP servers are read from
`~/.cursor/mcp.json`; servers agent-sync writes under OpenCode's
`mcp.servers` are read; an agent's config file reached through a link (a
dotfiles checkout) is followed and then judged by the same rules; a disabled
plugin's skills read as `off`; Cursor's bundled skills count as built in.

Left out:

- The category store and the notes (`~/.config/agent-skills`). They are the
  panel's own state, and the panel that keeps state now is steward's.
- Enable and disable. Agent Skills Manager writes no agent's config at all,
  so there is no write path to port.
- The update prompt and the clipboard: they are the panel's.
- A `skills.unused` scanner. The only record of a skill being used is Claude
  Code's (`skillUsage` in `~/.claude.json`, and Skill tool calls in its
  transcripts, which it prunes). Codex, OpenCode, Cursor, Pi and Grok leave no
  record of reading a skill, so "never invoked" cannot be told from "invoked
  by an agent that does not say". The usage Claude Code records is in the
  inventory instead.
