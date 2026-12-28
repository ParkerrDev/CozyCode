# Steward

Track screen time and app usage locally on Omarchy.

Run `steward today` for a breakdown by app.

```
$ steward today
Today, Sat 10 Oct: 3h 12m

  kitty          1h 40m   52%  ████████████████████
  brave-browser   1h 2m   32%  ████████████
  code              30m   15%  ██████

$ steward status
Running. You are here, in kitty.
Today: 3h 12m (kitty 1h 40m, brave-browser 1h 2m, code 30m)
```

In the bar it is the day's total, `3h 12m`. Click it for the panel: today by
app as bars, and the week by day.

<details>
<summary><b>Install and run</b></summary>

## Install

```sh
git clone https://github.com/ParkerrDev/steward
cd steward
./install.sh                          # no root; safe to re-run
steward doctor                     # what is set up, and what works
omarchy-shell shell rescanPlugins     # so the shell finds the plugin
omarchy plugin enable steward      # the widget in the bar
```

It is built from source, so it needs Rust and a C compiler (SQLite is built
in). On Omarchy: `omarchy install dev-env rust`.

`install.sh` puts the program in `~/.local/bin`, a user service in
`~/.config/systemd/user` (started with your graphical session, and restarted
if it fails), the daily `steward-prune.timer` (it only scans: see Prune), and links the plugin into `~/.config/omarchy/plugins`. It does
not turn the plugin on: that is the last two lines above, and yours to run.
Re-running it builds again and restarts the service, so the new program is the
one running.

Its notes (what it connected to, a compositor it lost) go to the journal:
`journalctl --user -u steward`.

`./uninstall.sh` takes all of that away again. What was recorded stays, since
it is yours, unless you say `./uninstall.sh --purge`.

## The commands

| | |
|---|---|
| `steward status [--json]` | Whether it is running, whether you are here, the app in front, today's total and top apps. |
| `steward today [--json]` | Today by app. |
| `steward week [--json]` | The last seven days, one line each. |
| `steward apps [--days N] [--json]` | The apps over the last N days (default 7). |
| `steward limit APP MINUTES` | Say when APP passes MINUTES a day: see Limits. |
| `steward limit APP off` | Take that limit away. |
| `steward limits` | The limits, beside today's time in each. |
| `steward doctor` | What is set up and what works: the daemon, Hyprland, the idle protocol, the plugin. Exits 1 if something needs fixing. |
| `steward daemon` | The recorder. The service runs this; it can also be run in a terminal. |

The reports read the database and work whether or not the daemon is running.
Apps are shown by the name in their desktop entry (`brave-browser` is "Brave")
and as their class if they have none.

</details>

<details>
<summary><b>Activity and privacy</b></summary>

## How it decides

An app has your attention while it has focus, you are at the machine, and the
session is not locked. Each such stretch is a span: (app, start, end), where
the app is the focused window's class as Hyprland reports it.

- **Focus.** Hyprland's event socket tells it when focus moves. When it first
  connects, it asks once what has focus, since an event only says what changed.
  If the compositor restarts it looks again, after a wait that grows to half a
  minute, and while it is gone nothing has focus.
- **You are here** until the Wayland protocol `ext-idle-notify-v1` says you
  have had no input for two minutes. The span you were in ends when your last
  input was, not when the compositor says so: those two minutes were spent
  away. A video playing full screen holds an idle inhibitor, so watching one
  without touching anything is still being here. If the compositor does not
  offer the protocol, that is said once and you count as here whenever a window
  has focus.
- **Locked.** Hyprland has no event for it. Like Omarchy's own scripts, this
  asks the monitor list every few seconds, where a lock shows as `LOCK`.
- **Sleep** shows as a jump in the wall clock between two looks at it (it looks
  every five seconds). The span ends at the last look, since nothing is known
  after it.
- **Midnight.** No span crosses local midnight, so a day's total is the sum of
  that day's spans, and a day with a clock change in it is 23 or 25 hours long,
  as it was.
- The time zone is read when the daemon starts. After changing it (travel),
  restart the service: `systemctl --user restart steward`. Days already
  written stay the days they were.
- A span under a second is passing through a window, not attention, and is not
  kept.

## What it records

For each span: the app (the window class), when it began and ended, and the
local date it falls on. That is all.

```sql
CREATE TABLE span (
  id       INTEGER PRIMARY KEY,
  app      TEXT NOT NULL,     -- the window class
  title    TEXT,              -- NULL unless titles are turned on
  start_ms INTEGER NOT NULL,  -- Unix time in milliseconds
  end_ms   INTEGER NOT NULL,  -- Unix time in milliseconds
  day      TEXT NOT NULL      -- the local date: YYYY-MM-DD
) STRICT;
```

It is `~/.local/share/steward/steward.db`, in a directory only you can
enter, and `sqlite3` reads it. A span that is still open has its row brought up
to date every half minute, so a crash or a power cut loses almost nothing. One
program writes (the daemon); everything else opens the file read-only.

## What it deliberately does not record

- **Window titles.** They hold what you are reading and who you are talking
  to. They are not stored unless you turn that on (`store_titles = true`, see
  below), and then a change of title is a change of span. The title is dropped
  as soon as the event is read, so with the setting off it is never kept, let
  alone written.
- **What you type or click.** The compositor tells it only that you went idle
  and that you came back.
- **Anything else on the screen:** no screenshots, no page addresses, no
  files, no network, no account. Nothing leaves the machine, and it opens no
  connection to anywhere but your compositor.
- **Time away.** Idle, locked and asleep are gaps, not categories.

</details>

<details>
<summary><b>Settings and limits</b></summary>

## Settings

All optional. `~/.config/steward/config.toml`:

```toml
idle_timeout_seconds = 120                  # away after this long without input (10 to 3600)
store_titles = false                        # keep window titles with each span
ignore = ["org.omarchy.screensaver"]        # classes that never count
```

A setting this does not know is an error, so a typo is not silent. Restart the
service after a change: `systemctl --user restart steward`.

## Limits

```sh
steward limit brave-browser 90     # tell me at an hour and a half a day
steward limits
steward limit brave-browser off
```

When an app's time today reaches its limit, the daemon sends one desktop
notification (`notify-send`) and does nothing else: nothing is closed, blocked
or hidden. It says so once per app per day, even if the daemon restarts. The
limits are in `~/.config/steward/limits.toml`, which the daemon reads again
when it changes. Classes that differ only in case count as one app.

</details>

<details>
<summary><a name="prune"></a><b>Prune</b></summary>

`steward prune` looks for what nobody uses and offers it to you, with the
reason beside it. It never removes anything by itself. A daily timer
(`steward-prune.timer`, at idle IO priority) only scans; what it finds waits
in `~/.local/share/steward/prune.db` as proposals, each with its evidence,
its items, a risk and a confidence.

What it looks for, one source each (`steward prune sources`):

| | |
|---|---|
| `usage.apps`, `usage.packages` | Apps never in front and packages whose programs never ran, from the screen time record and access times. Nothing is offered while the record is younger than the threshold. |
| `usage.games` | Steam games not played for a while. Steam uninstalls them. |
| `usage.screenshots`, `usage.downloads`, `usage.files` | Screenshots and downloads never opened after they were saved, and large files not read for months. |
| `leftovers` | Files a removed package left in the home (pacrid, and the xdg-unused-data list). |
| `caches.project`, `caches.global` | Build output and package caches, in projects and in the home (Plonge). |
| `sweep.*` | User and developer caches, the AUR and pacman caches, the journal, core dumps, orphan packages, snapper, Docker, the Trash, broken desktop entries, large files (Omarchy Cleaner). |
| `sessions.conversations`, `sessions.similar`, `sessions.workspaces` | Agents' old conversations, near duplicates to merge first, and worktrees and scratch folders left behind. |
| `disk.duplicates`, `disk.backups` | Files with the same content, and editor and backup leftovers. Hashing opens files with `O_NOATIME`, so it does not spoil the access times the other sources read. |
| `skills.duplicates` | The same agent skill installed twice. |

How a proposal is decided:

1. `steward prune list` and `show ID` give the evidence and every item.
2. `approve ID` asks you on the terminal (or `--yes`), and `--exclude KEY`
   leaves single items out. `deny` means not now: it comes back only if it
   grows. `keep` means never again, for a proposal or for a path glob.
3. `apply ID` does it, but first looks again: an item that is gone, whose
   action changed, whose size moved by more than a tenth, or whose modified
   time changed is refused, not acted on. Files go to the Trash, a program item
   (Steam's own uninstall, say) is run without a shell, and what needs root goes through one `pkexec`
   call to `steward root`, which knows a fixed list of verbs.
4. `undo ID` puts back what went to the Trash.

What you approve and deny teaches it, per source and kind: each denial (or
undo) moves the bar up by half, each approval down a little, over the last 20
decisions. For the usage sources the bar is days; for the others it is the
smallest proposal offered. `prune prefs` shows it and `prune prefs --reset`
forgets it. Keeping is a rule, not a lesson.

### Agents

Agents propose; only you approve. `steward mcp` serves tools to an agent on
standard input and output: it can look (`prune_scan`, `prune_proposals`,
`prune_proposal`, `prune_history`, `prune_prefs`, `disk_report`, `disk_inspect`,
`conversations`, `conversation_clusters`, `workspaces`, `skills_inventory`,
`mcp_servers`, `agent_usage`, `agent_audit`, `memory`, `screen_time`), write a digest of similar
conversations (`conversation_merge`), add a note (`prune_note`) and suggest
files for the Trash (`prune_suggest`, low confidence, every path checked by the
same guard). There is no tool to approve, deny, keep, apply or undo, and
`approve --by` refuses an agent's name. When you have ticked proposals and
confirmed a second time, an agent may carry them out through the CLI with
`--by confirmed-agent`, so the history shows who ran them.

The skill in `skill/prune` tells agents when and how to use these tools.
Register `steward mcp` as an MCP server and link the skill for your
agents (agent-sync does both on strixy).

For Claude Code:

```sh
claude mcp add steward -- steward mcp
```

For Codex, in `~/.codex/config.toml`:

```toml
[mcp_servers.steward]
command = "steward"
args = ["mcp"]
```

`steward prune agent` runs it the other way round: it hands your agent the
open proposals and stores the order and notes it sends back. It is off until
you turn it on (below).

### Agent usage and the harness audit

`steward agents usage [--json]` says what the coding agents on this machine
really use, read from every harness's own transcripts: calls to each MCP
server and tool, the bytes and estimated tokens their results put into
context, when each was last used, and how often each skill was invoked, over
7, 30 and 90 days and all time, per harness and in total. `steward agents
audit [--json]` says how each harness is set up and where they drift apart.
The MCP tools `agent_usage` (`section`: `summary`, `mcp`, `skills`,
`harnesses`, paged) and `agent_audit` (`section`: `summary`, `harnesses`,
`all`) answer the same, and every run, and the daily scan, put a short form
in the `agents` summary the panel reads (`usage` and `audit`; see
`src/prune/summary.rs`). `steward agents skills` and `steward agents mcp`
still list what is installed and configured; these two add what is used.

What counts:

- An MCP call is a tool call whose name resolves to a server: Claude Code's
  `mcp__<server>__<tool>`, Codex's `mcp__<server>` namespace, OpenCode's
  `<server>_<tool>`, Grok's `use_tool` with `<server>__<tool>`, Cursor's
  `CallDynamicTool`, Antigravity's `mcp_<server>_<tool>`, and every call
  inside a Code Mode script (`tools.<server>.<tool>(...)`,
  `tools["<server>"].<tool>(...)`, `tools.mcp__<server>__<tool>(...)`), so
  one Codex `exec` or OpenCode `execute` counts each call it makes. T3 Code's
  per-thread servers (`t3-code-<id>`) count as one, `t3-code`.
- A skill invocation is its skill tool (Claude Code's `Skill`, OpenCode's
  `skill`), a read of its `SKILL.md` (by a read tool or a shell command that
  does not write it), or `/name` or `$name` typed in a prompt. Reads of the
  files beside a `SKILL.md` count as its references. Claude Code's own
  `skillUsage` counter is kept beside it as a second source.
- A result's tokens are its characters divided by 4 (the `divisor`).
- What a turn costs before any work (`always_on`): the skills' names and
  descriptions, the MCP tool definitions sent every turn, the names of the
  tools a harness loads only on demand (`mcp_deferred`), and the global
  instructions file.

MCP tool definitions are measured by asking each stdio server for
`tools/list` (started with a 20 second limit, at most once a day, eight at
a time; servers reached over HTTP are not started), or else from the
definitions transcripts record. The answer is kept in
`~/.local/share/steward/mcp-tools-v1.json` with only each tool's name and
length: no environment value, header or token is printed or stored.

Transcripts are read on several threads and kept in
`~/.local/state/steward/harness-usage-v1.json`, keyed on each file's path,
modification time and length; a JSON lines transcript that only grew is read
on from where the last read stopped, so a warm run takes a fraction of a
second.

| harness | read from | not recorded there |
|---|---|---|
| Claude Code | `~/.claude/projects/**/*.jsonl` | |
| Codex | `~/.codex/sessions/**/*.jsonl`, `~/.codex/archived_sessions/*.jsonl[.zst]` | |
| OpenCode | `~/.local/share/opencode/opencode.db` (`session_part`, and the older `part`) | |
| Cursor | `~/.cursor/projects/*/agent-transcripts/` | times (dated by the file) and results |
| Grok | `~/.grok/sessions/**/chat_history.jsonl` | times (dated by the file) |
| Pi | `~/.pi/agent/sessions/**/*.jsonl` | |
| Qwen Code | `~/.qwen/tmp/*/chats/` | |
| Antigravity | `~/.gemini/antigravity-cli/conversations/*.db`, `history.jsonl` | results, repeated identical calls, times (dated by the file) |

T3 Code runs Claude Code, Codex, OpenCode, Grok, Antigravity and ACP agents
such as Freebuff, so their calls are in those harnesses' own transcripts.

The usage report (`schema` 1; fields are only ever added):

```
{schema, generated_at, divisor,
 totals: {harnesses, mcp_servers, mcp_servers_used, mcp_calls,
          mcp_result_tokens, skills, skills_used, skill_invocations,
          always_on: [{harness, skills, mcp_definitions, mcp_deferred,
                       instructions, total}]},
 mcp: [{server, configured, agents, calls, result_bytes, result_tokens,
        last_used, by_harness: [{harness, calls, ...}],
        tools: [{tool, calls, ..., by_harness}],
        definitions: {tools, measured, chars, tokens, deferred_tokens,
                      source, fetched_at, error}}],
 skills: [{skill, installed, agents, tool, read, mention, total, last_used,
           by_harness: [{harness, tool, read, mention, total, last_used}],
           claude_counter: {count, last_used_at},
           cost: {always_on_tokens, body_tokens, reference_tokens,
                  references: [{path, reads, tokens}]}}],
 harnesses: [{harness, sources, reread, tool_calls, mcp_calls,
              skill_invocations, first_event, last_event, gaps}],
 notes: [{what, detail}]}
```

Every count over time (`calls`, `result_bytes`, `result_tokens`, `tool`,
`read`, `mention`, `total`, `mcp_calls` and the totals) is
`{d7, d30, d90, all}`. Servers come most called over 30 days first, skills
most invoked.

The audit (`schema` 1):

```
{schema, generated_at, divisor, shared_instructions,
 totals: {harnesses, installed, mcp_servers, skills, drift, always_on},
 harnesses: [{harness, label, installed, binary, binary_resolves_to,
              config_dir, config_present,
              instructions: {path, exists, symlink, resolves_to, shared,
                             bytes, tokens},
              mcp_servers, skills, skills_loaded, always_on, running,
              providers: [{id, driver, enabled, program}],
              copies: [{path, symlink, target, system_copy, linked}],
              unknown}],
 drift: [{kind: "mcp-missing" | "skill-missing", subject, has, lacks}
       | {kind: "instructions-not-shared", harness, path, resolves_to}
       | {kind: "instructions-missing", harness, path}
       | {kind: "t3-copy-not-linked", path, system_copy}],
 notes}
```

The harnesses are `claude`, `codex`, `opencode`, `cursor`, `grok`, `pi`,
`qwen`, `antigravity`, `t3` and `freebuff`. `shared_instructions` is
`~/.agents/AGENTS.md`: an instructions file is shared when it resolves there.
`providers` is T3 Code's provider instances, and `copies` the files in
T3 Code's own config folders for a harness, each with whether it links to
the harness's own copy.

### Its settings

In the same `~/.config/steward/config.toml`, all optional, shown with their
defaults:

```toml
[prune]
sources = { "disk.duplicates" = true }   # turn a source off with false; unnamed ones are on
project_roots = []                       # where caches.project looks; empty is its own list
duplicate_roots = []                     # where disk.duplicates and disk.backups look; empty is the home
duplicate_min_mb = 1                     # the smallest file compared (1 to 1048576)
workers = 4                              # scanners at once (1 to 16)
budget_seconds = 120                     # what one scanner is expected to take (5 to 3600)

[prune.thresholds]                        # days 1 to 3650; what your decisions teach moves them
apps_days = 60
games_days = 90
packages_days = 90
packages_installed_days = 30
screenshots_days = 30
downloads_days = 30
files_days = 180
files_min_mb = 256

[prune.agent]
enabled = false
command = ["claude", "-p"]               # any program that reads a prompt on standard input
timeout_seconds = 300                    # 10 to 3600
max_output_kb = 256                      # 1 to 4096
```

A setting it does not know, or a number out of range, is an error.

</details>

<details>
<summary><b>Status and Omarchy</b></summary>

## The status interface

This is what other projects rely on. `steward status --json` prints one JSON
object on one line, and the daemon keeps the same object in
`$XDG_RUNTIME_DIR/steward/status.json`, written by rename every few seconds,
for anything that would rather watch a file than ask.

```json
{"schema":1,"running":true,"present":true,"app":"kitty","today_seconds":11520,
 "top_apps":[{"app":"kitty","name":"Kitty","seconds":6000},
             {"app":"brave-browser","name":"Brave","seconds":3720}],
 "date":"2026-10-10","updated":1791701276}
```

| field | |
|---|---|
| `schema` | `1`. It changes only if a field is removed or changes meaning. New fields may be added, so ignore ones you do not know. |
| `running` | Whether the daemon is running. From the command it is exact: it asks the kernel, not the file. |
| `present` | Whether you are at the machine: not idle, not locked out. `false` when the daemon is not running. |
| `app` | The class of the window in front, or `null` if none has focus or the daemon is not running. Set whether or not you are present. |
| `today_seconds` | Whole seconds of attention today, over every app. |
| `top_apps` | The apps with the most time today, the most first, at most five: `app` (the class), `name` (the name to show: its desktop entry's, or the class again) and `seconds`. |
| `date` | The local date `today_seconds` is of: `YYYY-MM-DD`. |
| `updated` | When this was made, in seconds since the Unix epoch. |

When the daemon is not running, `status --json` still answers, with `running`
false and today's totals from the database. If you read the file yourself,
treat one whose `updated` is more than 30 seconds old as a daemon that is gone:
a daemon that is stopped cleanly writes `"running":false` first, but one that is
killed cannot.

`today --json`, `week --json` and `apps --json` print the day by app
(`{"date","seconds","apps":[{"app","name","seconds"}]}`), the week by day
(`{"seconds","days":[{"date","weekday","seconds"}]}`) and a stretch by app
(`{"from","to","days","seconds","apps":[...]}`). They are what the panel uses,
and keep their fields too.

## The Omarchy plugin

`omarchy/` is a shell plugin with one bar widget. The label is today's total,
dim while you are away or the daemon is not running, and stacked (`3h` over
`12m`) on a vertical bar. Hover it for where you are now. Click it for the
panel, which has five tabs:

- **Time**: today by app as bars, the week by day, and where you are
  (`steward today --json`, `week --json`).
- **Suggestions**: what prune offers, from `prune panel --json`. The head says
  how much is open ("up to", since items overlap and some are only to look
  at), when the last scan ran, and has Scan now (`prune scan --json`, with a
  progress line). Chips filter by kind (`prune list --kind K --json`). Each
  suggestion shows its size, source, risk and confidence, an agent's
  priority and notes, and its first piece of evidence; clicked, it opens to
  all of them and its items, each of which can be left out or put back
  (`prune exclude` and `prune include ID KEY --by panel`). Approve runs `prune
  approve ID --yes --by panel`, and nothing is taken until Apply, which asks
  once more ("Apply: trash 3 files, 2.1 MiB?") before `prune apply ID --by
  panel --json` and then shows what was done. Deny and Keep forever are
  `prune deny` and `prune keep`. What was applied lately, or tried, stays
  below with its outcome, and Undo (`prune undo ID --json`) where it can put
  things back. An item that needs root says that polkit will ask for the
  password. The panel never approves anything by itself: "safe to take as it
  is" is only shown.
- **Disk**: space left and the largest folders, from the last scan's summary,
  or the daemon's disk index read now with Read report (`disk report
  --json`).
- **Memory**: RAM and swap, and apps by memory (`memory --json`). Quit sends
  an app's unit a polite quit (`memory quit UNIT --json`), only where the
  command says it may, and only on a second click.
- **Agents**: conversations by tool and the skills and MCP servers each agent
  loads, with lists of conversations, similar ones, skills and servers
  (`agents conversations`, `clusters`, `skills`, `mcp`, each `--json`).

`Tab` and `Shift+Tab` walk the tabs, and past either end go on to the bar's
next panel, `1` to `5` pick one, `h` and `l` walk the kinds, `j` and `k`
scroll, `r` reads the tab again and `Esc` closes it. Long lists scroll inside
the panel. When a command fails, the panel shows what it said.

It runs nothing of its own. The label watches the status file, and the panel
runs `steward` (or `$STEWARD_BIN`, when set) without blocking the shell.
Every colour, font and spacing is one of Omarchy's own style values, so it
follows the theme.

It lands at the right end of the bar. `omarchy bar move steward --after
omarchy.clock` puts it somewhere else, and `omarchy plugin disable steward`
takes it off.

</details>

<details>
<summary><b>Development and licenses</b></summary>

## Layout

One core, and thin faces over it. The core is a library (`src/lib.rs`): it
knows about spans, the database and the status object, and it never prints.

```
src/tracker.rs     the pure logic that cuts time into spans (a fake clock tests it)
src/source.rs      the trait a source of signals implements
src/hyprland.rs    focus and the lock, from Hyprland's two sockets
src/idle.rs        presence, from ext-idle-notify-v1
src/engine.rs      what to do with each message: spans, totals, status, limits
src/daemon.rs      the engine, driven by sources on threads of their own
src/store.rs       the database: one writer, read-only readers
src/status.rs      the status object
src/report.rs      the day, the week and the apps
src/limits.rs      daily limits
```

The program (`src/main.rs`) is the faces the core has: `cli.rs` for the
commands and `out.rs` as the one way to standard output. Another compositor is
another implementation of `Source`, and nothing else changes.

Prune is in the core too:

```
src/prune/          proposals, scanning, learning, the executor, the MCP tools
crates/reclaim     the candidate model, the guard, the Trash and the journal
crates/leftovers, caches, sweep, disk, sessions, skills
                   the scanners, each ported from its source (see Sources)
crates/harness     what the agents use, from their transcripts, and the harness audit
src/cli/           the prune, look (disk, agents, memory) and serve (mcp, root) commands
```

```
omarchy/           the plugin (BarWidget.qml and a file for each tab, Model.js
                   for their logic, tests/model.mjs to check it)
systemd/           the service, and the prune scan's service and timer
install.sh, uninstall.sh
```

## Checks

```sh
scripts/check-rust      # format, clippy with no warnings, tests, docs, cargo deny
scripts/check-repo      # the plugin's JavaScript, install.sh and uninstall.sh, Omarchy's validator
```

The tests include the tracker against a fake clock (focus changes, idle and
return, a sleep, midnight, a day with a clock change, and a replayable random
script that checks no span is ever malformed), the database, the status
contract, presence against a fake Wayland compositor (the idle timeout it asks
for, going idle and coming back, a compositor without the protocol), and the
real daemon run against a Hyprland that is two Unix sockets in a temporary
directory.

Not checked by any of these, because they take a person at a real session: the
QML in the live shell (it has been run in an offscreen Quickshell with
Omarchy's own style modules, with the popup window stood in for), and the lock
detection while the screen is actually locked.

## Requirements

Omarchy, so Hyprland and its shell. The recorder needs Hyprland's sockets and,
for presence, a compositor that offers `ext-idle-notify-v1`; `steward
doctor` says which it has found.

## Sources and licences

The program as a whole is under the GNU General Public License, version 3 or
later (`LICENSE`), because one of its parts is. Each part keeps its own
licence, in its folder:

| | | |
|---|---|---|
| `crates/leftovers` | [pacrid](https://github.com/ParkerrDev/pacrid), this project's author's own | GPL-3.0-or-later |
| `crates/leftovers/data` | [xdg-unused-data](https://github.com/pawel-0/xdg-unused-data), a snapshot | MIT |
| `crates/caches` | [Plonge](https://github.com/mattt/plonge), by Mattt | MIT |
| `crates/sweep` | [Omarchy Cleaner](https://github.com/momostifler96/omarchy-cleaner), by momoledev | MIT |
| `crates/skills` | [Agent Skills Manager](https://github.com/oliwier-xiao/agent-skills-manager), by oliwier-xiao | MIT |
| `crates/disk` | [disktree](https://github.com/tobi/disktree), by Tobi Lütke | MIT |
| `crates/sessions`, `crates/harness`, `crates/reclaim`, `src` | this project | MIT, and GPL-3.0-or-later as part of the whole |

Each crate's README says what was ported, from which commit, and what changed.

</details>
