# sweep

Omarchy Cleaner, in Rust, on reclaim's model.

It is a port of [Omarchy Cleaner](https://github.com/momostifler96/omarchy-cleaner)
by momoledev, at commit `1993016` (version 0.2.1), MIT licensed. The licence,
with its copyright line, is in `LICENSE` beside this file.

## What was kept

- Every disk module, as a `reclaim::Scanner` named `sweep.<id>`: `user-cache`,
  `dev-cache`, `aur-cache`, `downloaded-assets`, `trash`, `pacman-cache`,
  `journal`, `coredumps`, `orphans`, `snapper`, `docker`, `broken-entries` and
  `large-files`. Each keeps Cleaner's title, description, risk, default
  selection and mode, and its lists of cache names. A module whose tool is
  missing says so in a note.
- The never-touched rules: `~/.cache/omarchy`, `~/.cache/quickshell`, and cache
  entries named `*.bak`, `*.backup`, `*.orig` or `*.old`. `protect` adds them to
  the guard removals go through; the rest (the home folder, its pillars, the
  ignore list, links, other filesystems) is reclaim's guard already.
- The root helper's fixed verbs, with their whole argument list checked before
  anything runs: numbers of at most six digits, never a path. Each verb maps
  to fixed programs, run without a shell, with a fixed `PATH` and `LC_ALL=C`.
- The maintenance tasks, and the memory view: RAM, swap and file cache, apps by
  PSS grouped by systemd unit with Cleaner's display names, stuck processes
  explained, and the guarded quit and kill.

## What changed

- Scans hand back `reclaim::Findings`: one candidate per module, `sweep.<id>:all`,
  whose items each carry their action. Cleaner's JSON CLI is replaced by serde
  types (`SweepScan`, `MemoryReport`, `RootOutcome`, `TaskOutcome`).
- A new root verb, `remove-packages NAME...`: each name must be a valid package
  name, installed, and not protected (the base system, the kernel, Hyprland,
  Omarchy's own packages and every package Omarchy's install lists name).
- Orphans are offered one package at a time through `remove-packages`, so the
  person can keep any of them, and protected packages are never offered.
- Docker is offered by type, each with its own prune (`image`, `container`,
  `builder`), in place of one `docker system prune`.
- `drop-caches` runs `sysctl -q -w vm.drop_caches=3`, since nothing here runs a
  shell to write to `/proc`.
- Sizes are blocks allocated (what removing frees), not apparent sizes.
- A few more session components are never quit: steward itself, hyprlock,
  the GTK portal and the polkit agent.

## What was left out, and why

Cleaner's state files, history, scheduled scan, `link` and `unlink`, config and
ignore commands, notifications and its panel: steward owns all of these.
`gio trash` is not used: reclaim moves things to the Trash itself and keeps a
journal of them.
