# harness

What every coding agent on this machine really uses, read from its own
transcripts, and how each harness is set up, for steward's `agents usage`
and `agents audit` commands, its MCP tools and its panel.

## Origin

New code, written for steward: it is not a port of any other project, so
nothing upstream was kept, changed or left out. MIT, as the rest of the
repository (see `LICENSE`).

## What it reads

Transcripts are only read. SQLite is opened read-only through the sessions
crate, archived Codex rollouts are decompressed as they stream, and every
read is bounded (line length, lines, rows, files). What each transcript held
is cached in `harness-usage-v1.json` under the state folder the integrator
passes, keyed on path, modification time and length; a JSON lines file that
only grew is read on from where the last read stopped.

The only processes it starts are the stdio MCP servers it asks for
`tools/list`, at most once a day, each in its own process group and killed
after 20 seconds. Their answers are kept in `mcp-tools-v1.json` under the
data folder, with each tool's name and length only.

The formats and what each cannot record are in steward's README, under
"Agent usage and the harness audit", and in each module of `src/formats`.

`cargo run -p harness --example report -- usage|audit [DIR]` prints either
report for the running user, with DIR as both caches' folder.
