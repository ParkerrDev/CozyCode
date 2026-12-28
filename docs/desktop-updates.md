# Updating a running CozyCode desktop

A window, a provider process and an installed executable can each be on a
different build. The key question is whether they can still use the same
workspace. The marketing version alone cannot answer it. Two local builds
can both be 0.1.0 and expect different SQLite objects.

## What happens to a message

1. The desktop saves the request and its destination. If the standard
   Linux executable has been replaced, a new turn can start on the installed
   build. Under the shared installation lock, the candidate checks the
   workspace read-only and reports its protocol and SQL fingerprint over an
   inherited socket. Only a matching candidate receives the request. Failure
   or a three-second timeout before submission falls back to
   `/proc/self/exe`. After submission the only safe action is to reconnect.
   The chosen worker owns the provider and the thread lock until it finishes.
2. The worker records a turn ID in SQLite. Other clients can read progress,
   inspect a permission request or ask that specific turn to stop. A running
   row with a held thread lock belongs to a worker. A row whose lock is free
   may need recovery.
3. A restarting window saves its panes, drafts, queued messages and pending
   model changes in its own numbered session. It waits for dispatch, Stop
   and pending layout writes. A local action that depends on the current
   window must finish first.
4. The replacement reconnects to the sockets for that session. A joined
   worker replays its existing answer and permission state. The desktop
   checks the recorded predecessor and destination before sending a queued
   prompt. A successful reply that arrived during restart can release the
   queue. A failed turn, another send, a changed destination or an older
   queue without a verifiable predecessor needs review.

See [worker negotiation](../desktop/src/worker/background/upgrade.rs),
[background workers](../desktop/src/worker/background.rs),
[desktop sessions](../desktop/src/session.rs) and
[delivery targets](../src/run.rs).

For changes that take effect in an open window, see
[live development](live-development.md).

## Failures and safeguards

| Failure | What prevents it or makes it recoverable |
| --- | --- |
| A manual check misses recent edits for hours | A manual check compares the checkout immediately. A background check rechecks unsettled changes after a minute. Local replacement detection works even with network checks off. |
| Source changes while building | The source installer compares the hash before building and again before publication. It includes terminal sources. A changed checkout stops the install. |
| A source build and a downloaded package race | Both Linux installers take an exclusive lock on the install directory. A second one exits with status 75. Restart takes a shared lock while preparing the new process. |
| A partial package fails late | The Linux installers stage the programs, check the UI in isolation and check the real schema read-only. They save previous files before renaming the staged files. Ordinary failures and handled termination signals restore the tracked files and remove newly added aliases. |
| Every tool open competes with the worker for the SQLite writer | A current WAL workspace checks thread locks from a read transaction. Only startup work such as cleanup, migration and abandoned turns requires the writer. Recovery checks locks again before changing status. |
| An older worker rejects a new table while saving a reply | The exact earlier conversation layout can use temporary views. Other migrations check for active worker and session locks before changing persistent declarations. Unsupported versions and unrecognized objects remain errors. |
| The next executable is missing, broken or cannot read the session | The current window starts it over a private socket. It has to read the workspace and validate the numbered session before confirming readiness. The current window stays open on refusal. A failed save cancels the waiting child. |
| The old window takes too long to close | The next desktop waits for explicit permission after the old window releases the session. There is no timer that opens a second desktop. Factory reset has a separate bounded wait that fails closed. |
| The Mac installer succeeds but restart looks in the Linux bin directory | The Mac updater returns the executable inside the installed Tasto.app bundle. The installer checks the signed candidate against the workspace before moving the previous bundle. |

## Database rules

The [declaration checker](../src/store/declarations.rs) compares the actual
SQL definitions with the definitions compiled into the program. Keep that
check on every write. Never fix an incompatibility by lowering user_version,
deleting a WAL, deleting a lock file or replaying a prompt.

The [candidate check](../src/store/upgrade.rs) opens the existing database
read-only. It does not perform recovery, create a database or reserve a
session. Startup rechecks under the SQLite writer lock before migration.
The two checks serve different purposes. Work can start after installation,
and the window can stay on the previous build indefinitely.

When only the prompt version tables, indexes and view are missing, the
compatibility views let normal work continue without adding declarations
that an earlier process would reject. After the previous turns and windows
close, an idle open can install the persistent layout. Until then, editing
an older message may require a restart. If a different migration is required,
finish running work and close older windows and terminals before using the
installer again. A future layout needs a compatible build.

## If the workspace cannot open

A failed initial read used to leave a window with no worker and no way to
retry. **Retry** (or the reload shortcut) now reads the store and overview
in the background. It restores the saved session only after a successful
read. This does not repeat a reset request. An unsupported schema still
requires a compatible build.

## Limits and recovery

- Individual Linux file replacements are atomic. The complete installation
  spans multiple paths. A power loss or uncatchable kill during publication
  can still leave mixed files. Rerun the same verified installer to repair
  them. It does not rewind conversation data. System service reloads and
  external hook side effects are outside the file rollback.
- The readiness check covers executable startup, schema compatibility and
  session decoding. It does not open a second GUI, test the graphics driver
  or rehearse every data migration. If the desktop later fails to draw,
  relaunch the installed build before retrying any message.
- The worker socket protocol still requires compatible frame types.
  Bump `WIRE` in the negotiation module for incompatible changes. Keep
  added fields optional, preserve older decoders and test both directions
  when changing it. The desktop cannot recover a killed provider process
  from its socket.
- A build predating the readiness protocol still uses its own restart path
  for the first transition. Older installers do not honor the new lock.
- On Linux, a source build failure is logged in
  `~/.local/share/omarchycode/update.log`. A failed step can be retried from
  Settings > About. A failed restart leaves the installed build available.

## Reproduce without a personal workspace

Use `cargo test -p omarchycode --lib store::upgrade` for held writers,
abandoned turns and incompatible schemas. Run the desktop tests with
`cargo test -p omarchycode-desktop update::` for restart, cancellation and
queue delivery. After a release build, run `bin/package-update` and
`bin/check-update /path/to/previous/bin` on Linux. That check uses a private
home, holds the installation lock, simulates a future database and a failed
file move, and replaces the CLI during an active turn. It checks the same
turn ID and exactly one saved reply.

## One build for two desktops

The Linux source installer can produce both a Linux x86_64 archive and an
Apple silicon archive from the same checkout. Both get the same version and
build number. The sidebar and Settings > About show the running binary's
number, which changes only after restart. Run `cozycode-desktop --version`
on Linux to check the installed binary separately.

1. On the Linux builder, install the normal build tools, the Apple silicon
   Rust target, clang, LLVM, lld, a macOS SDK, Python 3.11 or later and
   Python cryptography with raw Ed25519 key serialization. Set `SDKROOT`
   if the SDK is outside the usual xtool cache.
2. Run `COZYCODE_SHARE_BUILDS=1 bin/install`. The installer generates
   `~/.config/cozycode/desktop-ed25519` with private permissions. Keep
   this file on the builder. Both apps embed its public key. Later source
   installs, including those launched from About, detect the key and
   publish both packages. `COZYCODE_SHARE_BUILDS=0 bin/install` makes a
   standalone Linux build and leaves the last shared release intact.
3. Restart the builder's existing CozyCode sync service after its first
   upgrade. On the Mac, install the matching first build from a trusted
   copy of `target/cozycode-macos-aarch64.tar.gz`. Unpack it in an empty
   folder and run its `install` script. Existing app identifiers, signing
   mode and workspace checks are preserved. A pre-channel client needs
   this step once. Changing the builder's key requires a new trusted
   installation on each client.
4. Use the existing computer sync pairing. Enable automatic sync for that
   computer and automatic update checks for background discovery. Signed
   clients check every five minutes while interactive. Settings > About >
   Check for updates also checks manually synced computers. Choose
   **Download update**, then confirm **Restart to update** to install.
   This path uses the existing sync listener and needs no GitHub release.

To test a paired client without launching a window, run
`cozycode-desktop --check-shared-update` on Linux or
`~/Applications/CozyCode.app/Contents/MacOS/omarchycode-desktop --check-shared-update`
on the Mac. The command checks the signed index even if the installed build
is already current. It never downloads an archive, installs an update or
falls back to GitHub. A missing key means the client needs its first shared
build. If no computer offers a signed build, check the sync pairing, the
builder's running sync service and the published index.

After a shared install on Linux, run
`python3 -B tests/installed_channel.py ~/.local/bin ~/.local/share/omarchycode/desktop-builds/index.json`.
It uses an isolated gateway to check that the installed desktop accepts
the current index and rejects a changed copy.

The source installer stages both archives and a signed index under
`~/.local/share/omarchycode/desktop-builds` alongside its local upgrade.
It checks the source fingerprint again before publication. A failed
build leaves the previous release available. The sync service exposes
only the index and two fixed package names to sync clients. View and
control pairings cannot download them. There is no remote install or
upload operation.

A changed checkout takes precedence on the builder. A signed client
verifies the index against its embedded key, compares version and then
build, and selects the newest compatible package. A transfer must match
both the declared size and SHA-256 digest before extraction. If a build
changes during transfer, check again. The normal workspace, installation
lock and restart checks still apply. Standalone clients retain the
checkout and immutable GitHub release paths.
