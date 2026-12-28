---
name: prune
description: Find what is unused on this machine and offer it to the user for cleanup with steward's prune, through its MCP tools (prune_*, disk_*, conversations, workspaces, skills_inventory, mcp_servers, agent_usage, agent_audit, memory, screen_time). Use when the user asks why the disk is full, what takes space, what to clean up or delete, which apps, games, packages, downloads, screenshots, caches or big files go unused, which agent conversations, worktrees or scratch folders are left over, which skills or MCP servers are duplicated, costly or never used, how the agent harnesses' setups drift apart, what eats memory, how much screen time an app got, or which of Omarchy's default apps, web apps, tools, agent CLIs and services they never use (an Omarchy default audit). Agents scan, read, note and suggest; the user ticks what goes, and the agent carries it out only after a second, explained yes.
---

# prune

CozyCode's bundled Steward looks for what nobody uses and
keeps it as proposals in `~/.local/share/steward/prune.db`, each with its
evidence. A daily timer only scans. The user decides in the bar's steward
panel (Suggestions tab) or with `steward prune approve`.

## The one rule

**The user decides; you carry out only what they confirmed twice.** Never
approve, deny, keep, apply or undo on your own judgment. There are no MCP
tools for it, on purpose, and `steward prune approve --by` refuses an
agent's name. The one way you act is the two-step gate below: the user ticks
boxes, you explain the consequences, they say yes a second time, and then you
run the CLI with `--by confirmed-agent`. Never delete or move what a proposal
lists by hand (`rm`, `mv`, `trash`): only `steward prune apply` does it, so
the guard checks every path again first.

## Tools (MCP server `steward`)

| Want | Tool |
|---|---|
| Fresh findings (can take minutes; pass sources to narrow it) | `prune_scan` |
| What is offered, biggest first | `prune_proposals` |
| One proposal in full | `prune_proposal` |
| Add your view (note, priority 1 to 5) | `prune_note` |
| Offer your own Trash candidates, with facts and dates | `prune_suggest` |
| What the user decided, and what it taught | `prune_history`, `prune_prefs` |
| Disk use under a folder, one folder's tree | `disk_report`, `disk_inspect` |
| Agents' conversations, near duplicates, a digest of a cluster | `conversations`, `conversation_clusters`, `conversation_merge` |
| Worktrees and scratch folders, in use or not | `workspaces` |
| Skills and plugins per agent, their token cost | `skills_inventory` |
| MCP servers per agent (never secrets) | `mcp_servers` |
| What the agents really use: MCP calls and result tokens per server and tool, skill invocations, per harness over 7/30/90 days, what a turn costs | `agent_usage` |
| Every harness's setup (program, config, instructions file, MCP servers, skills) and where they drift | `agent_audit` |
| RAM, swap, apps by memory, stuck processes | `memory` |
| Screen time today, this week, per app | `screen_time` |

Sizes are bytes, times are seconds since the epoch: convert both before you
show them. Sizes are logical: on a compressed btrfs, what the disk gains can
be well under what prune reports (build folders compress 2 to 3 times), and
what goes to the Trash still takes space until the Trash is emptied. Say so
when you give a total.

## How to answer

1. Read before scanning: `prune_proposals` is usually fresh from the daily
   scan. Scan only when asked or when the last scan is old.
2. Lead with what is big and safe, and say the risk and confidence each
   proposal carries. Some sources overlap (`caches.global`,
   `sweep.user-cache`, `sweep.dev-cache`), so do not add their sizes up.
3. `usage.apps`, `usage.packages`, `usage.downloads` and `usage.files` stay empty
   until the screen time record passes their thresholds (60 to 180 days).
   Empty is not "nothing unused".
4. For a finding of your own, `prune_suggest` with evidence; never act on it.
5. `conversation_merge` writes a digest and opens a proposal; it deletes
   nothing.
6. End with checkboxes, not a report (see below).

## Checkboxes

The user picks by ticking boxes, never by reading a list and typing IDs.

1. Ask with `AskUserQuestion`, `multiSelect: true`. One question per risk
   group, in this order: low risk, medium risk, high risk or needs root.
   That gives at most 4 questions of 4 boxes each, so put the 16 biggest
   proposals in boxes, merge small ones of one source into a single box
   ("10 more Rust target folders, 18 GiB"), and leave out what is too small
   to matter.
2. Each box: the label is the title and size ("openair target/, 17.6 GiB"),
   the description is the evidence in one line (last used, what rebuilds
   it, whether it can be undone). Lead each question with its group, e.g.
   "Low risk, rebuilt on the next build: which should go?"
3. An item inside a proposal that must not go with the rest (agent work in
   a cache folder, a folder still in use) gets its own box worded as "keep
   X out", and its proposal's command carries `--exclude KEY`.
4. A free-text answer ("nothing important") is not a tick: leave that group
   alone. Nothing ticked means nothing to do; say so in one line.

## Are you sure

The user does not run commands; you do, after a second yes.

1. For what was ticked, read each proposal in full (`prune_proposal`) and
   check the claims you will make (a duplicate with `cmp`, a worktree with
   `git status`). Then ask once more with `AskUserQuestion` (single select:
   "Yes, delete all of it" / "No, stop"). The question itself lists, per
   ticked item, what goes, its size, and its consequence in plain words:
   what has to be downloaded or rebuilt again and how long that costs, what
   can be undone from the Trash (`undoable`) and what cannot, what is lost
   for good, and which proposals need root (elevate asks for it). Give the
   total freed without counting overlap twice. Say "none" when an item has
   no consequence beyond the rebuild.
2. On yes, for each ticked proposal run
   `steward prune approve ID --yes --by confirmed-agent [--exclude KEY]...`,
   then `steward prune apply ID --by confirmed-agent` for each one you
   approved (never `--approved`, which would also apply older approvals the
   user did not tick now). Anything else, or no answer, means stop: approve
   nothing.
3. Report what each apply did: freed, skipped by the guard, failed, and the
   disk's free space before and after (`df -h ~`). Tell the user what can be
   put back with `steward prune undo ID`.

## Omarchy default audit

When the user asks what Omarchy installed that they never use or don't need.
prune does not offer these: steward's root verbs refuse a package that is in
Omarchy's install lists, so they are audited here and removed with
Omarchy's own commands.

1. Gather the evidence with `omarchy-audit.py` (next to this file; read
   only, prints JSON): web apps and TUIs from `~/.local/share/applications`,
   every installed package in `/usr/share/omarchy/install/omarchy-*.packages`
   with its size, programs, launchers, units, screen seconds, shell uses and
   last read, the default mise tools in
   `/etc/mise/conf.d/omarchy-tools.toml` with their installed size, and the
   enabled services with the package that owns each.
2. Weigh it, and say how much each source is worth:
   - The screen time record covers only since it began (`screen_time`); an
     app used before that looks unused.
   - atuin's shell history is old but misses what agents, launchers, T3 and
     scripts run (codex shows no shell uses yet T3 runs it daily).
   - atime is relatime and mass reads (a backup, an index, a search across
     /usr) touch thousands of files on one day; count only a last read that
     is not one of those days.
   - Some packages are libraries or parts of others (`required_by`); keep
     what the desktop itself needs (Hyprland, the bar, portals, audio,
     networking, fonts, input methods unless their add-ons) out of the boxes.
3. Offer it with the same checkboxes, grouped by kind rather than risk: web
   apps, apps, tools and services, agent CLIs. Each description says the
   evidence ("0 s on screen, no shell use, installed 2025-08").
4. Before the "are you sure", run `pacman -Rsp PKGS` (not `-Rnsp`: `--nosave`
   cannot go with `--print`) to list the dependencies that would go too, and
   name the big ones (Obsidian takes its Electron with it). Check what each
   one touches (`xdg-mime query default` for a mail or browser web app, the
   `docker` group and `/var/lib/docker` for Docker). The consequences to
   state: web apps only lose their launcher; packages need root and come
   back only by reinstalling, and a later Omarchy migration may add one
   back; default mise tools are lazy, so running one installs it again.
5. On yes, remove with Omarchy's commands, never with steward or by hand:
   - web apps: `omarchy-webapp-remove "NAME"` (no root)
   - TUIs: `omarchy-tui-remove "NAME"` (no root)
   - packages: elevate's `omarchy_run` with
     `["pkg", "drop", PKG, ...]` (it runs `pacman -Rns`)
   - mise tools: `mise uninstall --all TOOL` for each one
   (`omarchy remove preinstalls` and `omarchy-mise-default-tools disable`
   remove everything at once, so use them only when the user ticked all.)
6. Report what went, `df -h ~` before and after, and that the sizes are
   logical (btrfs compression makes the disk gain smaller).

## Without the MCP server

Use `cozycode tool steward` in place of `steward` when the standalone command is unavailable.

The same reads are in the CLI (`steward help`): `steward prune list`,
`prune show ID`, `prune sources`, `prune history` (each takes `--json`),
`prune prefs`, and `steward agents
conversations|clusters|workspaces|skills|mcp --json`. The same rule holds.
