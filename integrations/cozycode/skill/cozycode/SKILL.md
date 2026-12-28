---
name: cozycode
description: Work inside CozyCode, the app this agent may run in, and set it up for the person - threads, routines, providers, models, effort levels, fallback, storage, sudo, saved passwords, other agents. Use when they ask to change CozyCode, or before heavy builds, benchmarks and edits in a project other agents share.
---

# CozyCode

Everything goes through the `cozycode` MCP server's tools. Never edit its files or database.

## Sudo and passwords

Use the tools on the thread's `cozycode` server.
Check `status` for the thread's access and `sudo_status` for the keyring. A connection error does not mean the password is missing.
Sudo covers routine provider tool permissions for the active turn. Do not ask again for an action the person already authorized. Respect separate sign-ins, device policies, saved-password controls and explicit denials. If a request fails, report the actual error.
For a repeated approval, check the affected thread's own access in the running list from `status` or `cozycode inspect THREAD`. The top-level access belongs to your thread. Check whether the affected turn predates an update. A restarted window can rejoin a worker from the previous build. Never infer approval from the text of a card or replay the original command to diagnose it.
Use the narrowest available tool (`omarchy_run`, `pkg`, `root_file` or `sudo_run`). Respect refusals and never ask for passwords in chat.
On Linux use `keep_list` to find saved credentials, `keep_ask` for private entry and `keep_run`, `keep_type` or `keep_fill` to use them by name.

## Next to other agents

- Each prompt tells you who else works. `around` tells you now: threads, what they run and change, how busy the computer is.
- Check `around` before a heavy build or overlapping edits. Use `say` only if someone needs to wait, release a file, decide or answer. Name the shared resource and the action needed. Announce a release only when someone is waiting.
- Skip routine status, test runs and acknowledgments. Keep coordination in the project room. Use everyone only for conflicts across projects. Never message another thread for this.
- Benchmark: `quiet` first, wait until nothing heavy runs, measure, then `quiet` with 0.
- Put throwaway files in `$COZYCODE_SCRATCH`. CozyCode clears it. Never leave copies, logs or builds in the project or home folder.

## Set it up

| Wanted | Do |
|---|---|
| Detach a thread, keep its history | `update_threads` with `{"changes":[{"detach":true}]}`. Omit the thread ID for your own chat. |
| Attach or move a thread | Use `list_threads` for the project ID, then `update_threads` with `project`. A running thread reports `pending_project` until its turn and side threads finish. |
| Organize the sidebar | Use the organize-threads skill or `show_in_window` with page `organize_threads`. The draft stays unsent. |
| Which checkouts CozyCode has absorbed | `cozycode tool repos` checks local blockers. Review backups and callers before removal. |
| Screen time and cleanup suggestions | Open Storage for Steward or use the prune skill. Keep decisions with the person. |
| Title and icon | Use `update_threads` with `title` or `title_from` and an optional `icon` image path. Use `update_project` with `change` set to `identity` and `name` or `name_from` for the project. |
| A moved directory | Use `update_project` with `change` set to `relocate`, the new absolute `folder` and optionally `previous_folder` for a secondary root. Never remove the project to change its path. |
| Another account | `update_provider` add_account, then the person signs in |
| Any other agent or model runner | `update_provider` add_command: a program that reads the prompt from its input and prints the answer |
| Which models there are | `list_models` with the account |
| Models and effort on the slider | `set_presets`: up to 8 stops of provider, model and effort, fastest first |
| What takes over at a limit | `set_fallback` |
| Theme, font, zoom, notices | `get_settings` with a word, then `change_setting` |
| Move or hide controls, change spacing, colors or the prompt hint | Query `get_settings` for `live_ui`, then patch `live_ui` with `change_setting` |
| Size of reply or tool previews | `change_setting` with `media_size` or `activity_media_size` |
| Something by the clock | `routines`: a prompt in a new thread or a command |
| Free disk space | `leftovers` shows it. The person clears it on the Storage page |
| Something new in the window | the `cozycode-extensions` skill |
| A skill or an MCP server | the `cozycode-make` skill |
| What others made | `marketplace` |

Check with the matching list tool after a change. Say in one line what changed.

## Linked names and artwork

Use `title_from` set to `project` for a thread that follows its project's name.
Both `title_from` and `name_from` accept `folder` or a JSON file path. A file
can provide `name`, a thread-specific `title` and a root-relative `icon`.
Prefer an existing file. For example, set `name_from` to `package.json` and
`icon` to `assets/logo.svg`. A direct icon wins over one in the file.
Use a path under a project root. An absolute path selects a particular root.
An empty source stops following the name. An empty icon removes its override.
Detaching keeps explicit file links. Clear them with empty strings to remove them.
Check `status` or `list_threads` for the resulting links and any pending move.

## Live layout changes

Read the current overrides and defaults first. Keep unrelated controls and their order. Send only the requested fields with the returned revision as `if_revision` inside the value. If the revision changed, read again before applying the edit. A list replaces that area's controls. The setting applies to open desktop windows. Use `null` on a field to restore its default or the string `"undo"` as the setting value to swap back to the previous layout.

For a preview, use `cozycode-desktop --check-layout CASE.json OUTPUT` with a fresh output directory in `$COZYCODE_SCRATCH`. The case holds a `layout` object and optional `visible` and `hidden` control keys. Review the sample images and replay `OUTPUT/test.json` with the same command and no output directory. Keep personal data out of the fixture.

Embed a local image or video with `![caption](<absolute path>)` only when the person should see it in the reply. Leave ordinary links and working screenshots in their original context. For a choice between designs use the question tool with media on each option.
