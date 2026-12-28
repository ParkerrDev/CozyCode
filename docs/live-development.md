# Changing CozyCode from an open conversation

A request like “put Usage first and tighten the gaps between messages” can
be made from the conversation you want to change. The window keeps its
draft, selection, thread and running worker. The change is local to this
workspace and survives an upgrade. Ask to undo the last layout change to
go back.

## Which changes reach which process?

| Request | What reads the change | When it takes effect |
| --- | --- | --- |
| Change controls, spacing, color or prompt hint | [Layout](../src/live_ui.rs) and [file watcher](../desktop/src/worker/customization.rs) | On save in each open desktop using the workspace |
| Change shortcuts or appearance | `keybindings.json` and `preferences.json` | On save. Invalid layouts and shortcuts leave the open window's last valid state in place. |
| Change a button, panel or theme in an enabled extension | The desktop reads the manifest and invalidates that extension's old panels. Scripts are separate commands. | On manifest save. A script edit applies at its next invocation. Installing an extension still leaves it off. |
| Add an MCP server, skill or tool | [Codex refresh](../src/provider/codex/reload.rs) and [installed MCP server](../src/mcp/reload.rs) | Supported Codex sessions can refresh mid-turn. The installed server picks up a replacement between requests. Other clients may need a new turn. |
| Change Rust view code | [Rune development launcher](../bin/dev) | A compatible function body can patch the preview in place. Structural changes rebuild and relaunch that preview. |
| Change the provider adapter, routing or turn logic | [Local worker](../desktop/src/worker/background/upgrade.rs) | After installation, the next local turn in a compatible Linux window can use the new backend. |
| Change compiled window code, startup, native bindings or migrations | [Desktop update](desktop-updates.md) | Restart the installed window. Incompatible migrations also require older clients and workers to finish. |

The first upgrade from a build that predates these readers needs a window
restart. A running provider finishes with the code that launched it. Remote
hosts, macOS and the phone have separate installations.

## Make a small change by prompt

1. With the thread's normal settings permission, call `get_settings` with
   `{"query":"live_ui"}`. Read the overrides in `value`, the defaults and
   required controls in `areas`, the numeric bounds in `sizes` and the
   `revision`. For a list use the saved order if present, otherwise its default.
2. Call `change_setting` with `name` set to `live_ui`. Send only the fields
   being changed. Include the revision you read as `if_revision` inside
   `value` when another editor might be working. On conflict, read again and
   preserve the other changes. A list replaces that area's order and hides
   omitted optional controls.

```json
{
  "name": "live_ui",
  "value": {
    "tools": ["usage", "settings", "pulls", "issues", "notices", "computers", "extensions"],
    "message_gap": 9,
    "color.accent": "#d6844c"
  }
}
```

3. Check the returned `now` and `revision`. To restore one default, pass
   `{"message_gap":null}` as the value. Use the string `"undo"` to swap with
   the previous saved layout, or JSON `null` for all defaults. These affect
   only the layout. A manually damaged file can be repaired or reset.

The same fields can be written directly to `live-ui.json` in the workspace.
The settings tool validates the whole result before an atomic save and
retains one previous version. Direct file edits bypass this history. The
16 KiB document contains data only. It cannot execute scripts, change a
permission, redefine Send or hide the access selector. The desktop watches
the parent directory so replacement by a text editor works. A separate
pending flag survives a full provider output queue. Repeated events are
coalesced before the next draw.

## Reproduce a layout before changing a real window

The installed desktop has a small fixture runner. It uses a temporary sample
conversation, checks the draft and the requested controls, and exits. Use
a new output directory. Omitting the directory runs the checks without
requesting a GPU for screenshots.

```sh
proof="$(mktemp -d)/layout"
cozycode-desktop --check-layout tests/live-ui.json "$proof"
cozycode-desktop --check-layout "$proof/test.json"
```

The two images show the same sample before and after. `controls.json`
records control keys and rectangles. `test.json` includes any newly visible
or hidden controls. Use a complete layout in the fixture, combining current
overrides with the desired change. Review the images for clipping and
spacing. Keep the assertions that capture the intended behavior in the
project's tests. A visibility test alone cannot prove a visual match.

## Iterate on a Rust view

Run `bin/dev` from a checkout. On Omarchy, an agent uses
`agent-ws run --desk NAME bin/dev` in its own desk. The launcher builds the
Rune CLI from the same pinned checkout as the app, reuses the project's
target directory, and gives the preview its own home, config, workspace,
echo provider, sample draft and inspection socket. Keep secrets out of the
preview. The build still uses your toolchain and inherited environment.

For guarded patches use `bin/dev --mode hot` with the compatible `dx`
0.7.10. Automatic mode can use watch and restart when hot reload is
unavailable. The terminal prints the disposable layout path and inspector
command. Use its socket path for these commands.

```sh
bin/dev inspect --socket "$socket" windows
bin/dev inspect --socket "$socket" tree
bin/dev inspect --socket "$socket" capture-save "$COZYCODE_SCRATCH/view.runecap"
```

Use [desktop/rune.toml](../desktop/rune.toml) to see the patchable files.
Change a label in `desktop/src/top.rs`, check the tree and the draft, then
reverse the edit. Compare the process ID before and after. A restart
reported by Rune is a rebuild, even when the restored window looks the
same. Stop the launcher when finished. It closes its private process
session and deletes the temporary workspace. Treat inspector output as
private because it can include text from the preview.

## What the development cycle exposed

| Repeated problem | Smallest useful check |
| --- | --- |
| Changing a task card, toolbar or composer required a release build and a restart | Check the layout fixture first. For a new control, use the development preview before publishing the compiled window. |
| Logo file references filled the chat, while actual screenshots were hidden | Embed only deliberate media. Expand the completed tool for captured images and edits. Verify a normal link stays a link and a small image keeps its size. |
| One login had a different reading in the bar and Settings | Rust computes the same provider groups for both. Run `node omarchy/check.mjs` and `node omarchy/check-accounts.mjs target/debug/omarchycode`. Compare the installed parser and readings with `node omarchy/check-installed.mjs`. |
| An update during a queued follow-up could lose a message or duplicate a provider request | Test the old and new worker protocol before dispatch, then exercise reconnect and the queue. Never replay an uncertain send. |
| An agent installed its own tool but continued using the old one | Call `reload_tools`, discover tools again, then run `python3 -B tests/live_reload.py target/debug/omarchycode` to exercise replacement in a private workspace. |

The current Rune revision already has guarded patches, a live element tree,
captures and offscreen rendering. Those cover the preview and diagnostics.
The installed layout, provider protocol, tool permissions and recovery rules
belong to CozyCode. A Rune fork would add a second runtime to maintain
without removing those boundaries. Revisit that decision if a reproducible
view change cannot be inspected or patched through the upstream interfaces.
