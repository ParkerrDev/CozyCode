# CozyCode in Metal

The [Metal compiler](https://github.com/ParkerrDev/metal-lang) and its Rune library build the port in this folder. The application and port share `master`. The compiler revision is in [metal.rev](metal.rev). Both the original `.kn` files and the newer `.metl` modules compile with that revision.

## Choosing an engine

On x86-64 Linux, `bin/install` and the Linux update packager try to build a matching worker set. They use a checkout at the pin if present, otherwise they fetch it, build the compiler and prepare the solver. Set `METAL_TREE` to a trusted checkout of the pinned revision to reuse it.

Run `cozycode engine` to see which set is installed. The launcher uses Metal for supported commands and table workspaces. The normal desktop can also use the native prompt and file type rules. A missing or mismatched set uses Rust. Set `COZYCODE_ENGINE=rust` for a Rust-only install or process. Set `COZYCODE_ENGINE=metal` when packaging to make an unavailable compiler a build error.

For `cozycode models`, the Metal worker uses `artificial-analysis-mcp` when the helper is on PATH and `AA_API_KEY` is set. It prints up to 50 matches and keeps each query in the workspace for offline retries. Without that setup the CLI uses the Rust public data source and SQLite score cache. An authenticated request that has already started stays on its original provider. Run `kern/analysis/check` to exercise the worker with a local fixture.

**Keep your current database in place.** The native desktop works on its own tables. It does not open a current SQLite workspace. The 87-table reference schema and catalog in [store/reference/sqlite](store/reference/sqlite) are the exact inputs from commit `1242fcd6181ed028e97d1e9215d45c4925a876b1`. The current Rust schema contains additional data, including tasks, goals and permissions. A new native workspace is separate. The usual `cozycode open`, terminal and pairing flows keep using the current SQLite store.

## Running the port

Use unused absolute paths for the first run. Keep the recovery directory private. Local echo exercises a turn with sample replies.

```sh
cozycode --new-workspace "$HOME/cozy-tables" --recovery "$HOME/cozy-recovery" --local-echo
cozycode --workspace "$HOME/cozy-tables" --recovery "$HOME/cozy-recovery"
cozycode --store "$HOME/cozy-tables" tui
```

To build and test the workers on their own, run from the repository root with a pinned compiler checkout. The destination must be new.

```sh
export METAL_TREE="$HOME/Dev/GitHub/metal-lang"
COZYCODE_ENGINE=metal bin/build-metal target/cozycode-metal
target/cozycode-metal/cozycode --version
kern/check
```

The full suite includes Rune measurements and cross-architecture tests. It uses the Cargo checkout of Rune, the Metal cross compiler, its solver and qemu-aarch64-static. Individual directories also have focused checks. The [boundary inventory](../docs/boundaries.md) separates the application sources from the build and test drivers.

## Folders

| Folder | What it ports | Rust reference |
| --- | --- | --- |
| [core](core) | Local rules for thread names, thread links, citations, drafts, send grace, branches, the model catalog | `src/names.rs`, `src/thread_link.rs`, `src/citation.rs`, `src/drafts*`, `src/send_grace.rs`, `src/branches.rs`, `src/model.rs` |
| [provider](provider) | Provider runs, starting the agent command lines, reading their event streams and turning them into thread events | `src/provider*`, `src/run.rs`, `src/turn.rs`, `src/harness.rs` |
| [store](store) | The thread store and history on Metal tables with an importer for the historical schema | `src/store.rs`, `src/schema.sql`, `src/history*`, `src/recovery*` |
| [projects](projects) | Local projects, ordered folder identities and opening a new conversation | `src/folder.rs`, `src/store.rs` |
| [sync](sync) | Offline exchange of explicitly saved project drafts, parallel edits and removals | `src/drafts.rs` |
| [branch](branch) | Durable forks, edits, retries, snapshots and rewinds using the store lock and log | `src/branches.rs`, `src/history*` |
| [recovery](recovery) | Private per-window editors and autosave timing | `src/session.rs`, `src/session/drafts.rs`, `desktop/src/session.rs` |
| [watch](watch) | Run one saved text turn through the provider, reduce output and persist its receipt | `src/run.rs`, `src/turn.rs` |
| [send](send) | Countdown, queued follow-ups and private interrupted release recovery | `src/send_grace.rs`, `desktop/src/session.rs` |
| [statistics](statistics) | Usage, cost, model rankings and first-request averages | `src/statistics.rs` |
| [accounts](accounts) | Local provider definitions, picker visibility and version checks | `src/accounts.rs` |
| [limits](limits) | Pooled usage windows, account cards, optional Codex queries and offline reset review | `desktop/src/limits.rs` |
| [rune-needs](rune-needs) | Layout, text measurement, navigation and direction checks for shared Rune | Both pinned Rune versions |
| [terminal](terminal) | Split panes, search, wrapped history, private editing, recovery and opt-in delivery with attachments | `src/tui` |
| [desktop](desktop) | The desktop window, built on the Rune port in Metal | `desktop/src` |

The [offline desktop](desktop/README.md#offline-window) opens saved panes or selected conversations from an imported store. The [local workspace](desktop/README.md#local-workspace) can start from a folder without importing a database. It saves pane order, creates threads, edits and forks messages, and searches sent prompts. It also opens [reports as unsent drafts](desktop/README.md#crash-diagnosis) and shows [usage and launch choices](desktop/README.md#usage-and-launch-choices). The [send controls](desktop/README.md#sending-a-prompt) require private recovery and an explicit provider executable. The [terminal](terminal/README.md) opens the same local tables read-only by default. [Direct text turns](terminal/README.md#opt-in-direct-text-turns) require a private editor and an explicit provider. The [terminal file picker](terminal/README.md#attach-files-to-a-draft) keeps unsent copies local. The gateway and model comparison have separate native workers. The phone, GitHub integration and desktop features that depend on the current SQLite schema still use Rust.
