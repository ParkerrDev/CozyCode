# Metal port log

## December 27, 2026

The port now ships from master. See [the build and runtime guide](../kern/README.md) for current instructions. The compiler pin, terminal package path, native rule bridge and installer fallback supersede the earlier staging notes below.

## Historical notes

### Original package

`kern/package OUT` builds the package with the Metal compiler only (about 15
seconds). It passes gate steps 4 to 8:

- `cozycode`: the Metal launcher in `kern/cli/cozycode.metl`. Its `help`
  matches the Rust help byte for byte. Build flags: `--io --spawn`.
- `cozycode-remote` (also copied as `omarchycode-remote`, the name the
  launcher starts): `kern/remote/omarchycode-remote.metl`, flags
  `--io --files`.
- `cozycode-desktop` and its `cozycode-desktop.*` data files: built by
  `kern/desktop/build.py`. The desktop finds its data as argv[0] plus a
  suffix.
- The workers the desktop build makes (store, session, send, projects,
  provider, receipt, durable, watch, accounts, limits-*, local-echo,
  open-files, preview-wire, ...) sit beside them in OUT.

To try a build by hand: `kern/package /tmp/pkg && /tmp/pkg/cozycode help`.

The compiler is `$KERN` after `source kern/env.sh`, with
`--include "$KERN_TREE"`. If a build reports E06 ("unable to read source or
publish executable"), the `-o` path is not writable: write to /tmp or into
this repository.

### Original follow-up

First concrete task: the four `black-box: terminal ...` tests run
`cozycode tui THREAD...` in a PTY. The launcher sends `tui` to
`../terminal-x86_64/viewer` (line ~3243 of `kern/cli/cozycode.metl`), the
old bundle's two-folder layout, and the package builds no terminal programs
yet, so the child exits at once and the test reads EIO. Build the terminal
programs from `kern/terminal` (see `kern/terminal/build.py`) into the
package, point the launcher at them in its own folder, and rerun
`python3 tests/terminal.py /tmp/cozycode-pkg/cozycode`.

The first failing gate steps are the black-box tests. Each one runs a test
from `tests/` against `/tmp/cozycode-pkg/cozycode`. Run one by hand, read the
first failure, and find which command or worker it needs:

    kern/package /tmp/cozycode-pkg
    cd ~/.local/share/cozycode-harness/pristine
    python3 tests/terminal.py /tmp/cozycode-pkg/cozycode 2>&1 | tail -n 40

The launcher starts workers by name from its own folder (for example
`github-create`, `p3-metal`, `omarchycode-remote`). The earlier offline
preview had 87 programs; the names are listed by
`tar -tzf ~/.t3/projects/omarchycode/target/rune-current/upgrade8fc9ab0/cpu_wire_bundle/cozycode-x86_64.tar.gz`.
A worker that is missing from the package is the usual reason a command
fails. Port it into `kern/`, add it to `kern/package`, rebuild, rerun the
test, commit.

Older generated sources for many workers are under
`~/.t3/projects/omarchycode/target/rune-current/upgrade8fc9ab0/*/x86_64/*.metl`
(newest by date is usually right). That tree is hidden during the gate, so
copy what you use into `kern/` and build it from there.

## Entries

- 2026-12-21: added `kern/package`, the launcher and remote sources, and the
  Inter faces the desktop build needs (`kern/assets/rune`). Gate steps 4 to 8
  pass.

- 2026-12-22: the first unattended run (about 12 hours at low effort, saved
  on branch `metal-port-qwen-attempt1`) never got past gate step 8. Its code
  was reverted because it was full of debug marks; what it learned:
  - `tests/terminal.py` starts `cozycode tui` with an empty home and a
    providers.json naming Echo, and expects `Echo  /  1`: the Rust app
    creates the first project and thread by itself on a fresh store, so
    the Metal terminal must too (see `src/` for how the Rust one does it).
  - The launcher must give the viewer the store path before the thread id.
  - Writing single debug bytes to stderr and guessing cost hours. Read the
    Rust source for the behavior first, then write a small failing check of
    your own, then fix it. Never commit debug output.

- 2026-12-22: continued the terminal tui gate step. `cozycode tui` under a PTY
  gets past the spawn: the viewer writes `84+pid` (gate saw `\xf4` = 84+160),
  so `spawn` succeeds and the renderer starts, but it never paints the first
  frame, so `tests/terminal.py` times out waiting for `Echo  /  1`. Ruled out:
  spawn mode (0 and 80 behave the same), the terminal binary (it renders fine
  from the minimal `examples/spawn` spawner), and spec NUL termination
  (`end_arg` writes `spec[n]=0`). The viewer passes the tty as `--tty 4 5` via
  `passfd(0)`/`passfd(1)` after the ttywatch fd takes 3. Next: the renderer's
  stderr is a pipe under mode 0, so rebuild with stderr inherited to see the
  new debug marks and find where it stalls, most likely the startup-byte read
  from the viewer or the first frame write.
