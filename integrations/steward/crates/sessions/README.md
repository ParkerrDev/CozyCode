# sessions

Every coding agent's and chat app's conversations on this machine, and the
working copies agents made, for steward's reclaim scanners, its panel and
its MCP tools.

## Origin

New code, written for steward: it is not a port of any other project, so
nothing upstream was kept, changed or left out. MIT, as the rest of the
repository (see `LICENSE`).

## What it reads

Each store is read without being changed. SQLite is opened read-only, or read
from a temporary copy when opening it in place would make SQLite create a file
beside it. Reads are bounded (head and tail of a big file, capped rows and
files) and cached by path, modification time and size in
`sessions-cache-v1.json` under the state folder the integrator passes.

| Tool | Store | Removal |
| --- | --- | --- |
| Claude Code | `~/.claude/projects/*/*.jsonl`, subagent files | Trash |
| Codex | `state_N.sqlite`, `thread_history_N.sqlite`, rollouts | rows (forget) and files |
| T3 Code | `~/.t3/userdata/statev2.sqlite` | report only |
| OpenCode | `~/.local/share/opencode/opencode.db` | rows (forget) |
| Cursor | agent transcripts in `~/.cursor/projects`, editor `state.vscdb` | Trash, editor report only |
| Antigravity | `~/.gemini/antigravity-cli` | Trash |
| Grok | `~/.grok/sessions` | Trash |
| Copilot, Qwen, Gemini CLI, Kimi, Pi | their JSON and JSONL session files | Trash |
| Zed | `threads.db` | report only |
| Aider | `.aider.chat.history.md` in repositories | Trash |
| ChatGPT | an export's `conversations.json` in Downloads | report only |

Context is the last input token count the tool recorded, where it records one,
or the characters seen divided by four, marked as an estimate.

## What it does

- Clusters: conversations in one project whose prompts share enough three word
  shingles (Jaccard), deterministic.
- `merge`: writes a cluster into one Markdown file in a folder the caller
  names; a tool's own files are never touched.
- `forget`: removes one conversation's rows from Codex's or OpenCode's
  databases, after a backup, in one transaction per database, and refuses while
  the tool runs, while a process holds a database open, or when a table refers
  to the conversation in a way the crate does not know.
- Workspaces: agents' worktrees and scratch folders, with size, last change,
  linked conversation and what removing would lose (changes, untracked files,
  commits on no remote or branch, stashes), refused while a process uses them.

## Left out

- Codex archived rollouts compressed with zstd are counted, not read.
- Antigravity's protobuf conversations and Zed's threads are not decoded.
- Cursor's `sdk-agent-store` blobs are noted, not read.
- A ChatGPT export still in its zip is not opened.
- T3 Code, Zed, Cursor's editor and ChatGPT are report only: their stores are
  event logs or app databases that only the app should change.
- Codex `forget` leaves rows in its memories and logs databases, which hold
  derived data and are rebuilt or rotated by Codex.
