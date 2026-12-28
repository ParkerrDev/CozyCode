# leftovers

The files a removed pacman package left in the home folder: `~/.config/steam`,
`~/.cache/deno`, `~/.lmstudio`. One candidate per removed package, id
`leftovers:<package>`, kind `leftover`, with an item for each path, each moved
to the Trash so it can be put back.

## Where it comes from

This is a port of [pacrid](https://github.com/ParkerrDev/pacrid), at commit
`8de0b0f`, by the same author, under the GNU General Public License version 3
or later (see `LICENSE`; pacrid's repository had no licence file, only the
licence in its `Cargo.toml` and README, so `LICENSE` is the GPL's text with
that notice).

## What was kept

- The two scanners, as the two ways a path is found: the xdg-unused-data
  database (`xdg.rs`), and the package's name and its spellings in the XDG
  folders, one level deeper for a vendor's folder, and as `~/.<name>` or
  `~/.<name>rc` (`names.rs`, `index.rs`).
- The executable check: a package whose program is still on `$PATH` (a
  Flatpak, an AppImage, a build in `/usr/local`) gets nothing offered.
- The confidence scoring (`confidence.rs`) and its two rules: over 1 GB is
  always Low, and a state path is always Low. State paths are never offered
  at all.
- pacrid's own database entries, `data/apps/steam.json`.

## What changed

- It runs as the person, never as root, and from no pacman hook. Which
  packages were removed comes from `/var/log/pacman.log` (its last 64 MiB),
  so a removal by any tool is seen; a package counts when its last event there
  is a removal and pacman's local database does not list it now.
- The xdg-unused-data database is no longer cloned at build time. A snapshot
  is vendored in `data/xdg-unused-data.json`: the 336 files of
  [pawel-0/xdg-unused-data](https://github.com/pawel-0/xdg-unused-data) at
  commit `2a7fa8da1df5c156823062a65e7ac67ddffd4282` (2024-09-27), put in one
  file with each entry's file name as its `id`, under its MIT licence
  (`data/xdg-unused-data.LICENSE`). It is built in with `include_str!` and
  read into an ordinary map; no phf. Entries are found by id, name or any
  of their programs, and locations with a variable other than `$HOME` and
  the `$XDG_*_HOME` ones are skipped.
- The name index reads the home's top folders once a scan instead of probing
  every spelling of every package.
- A path is refused, with why, when the guard refuses it or something it
  holds, when an installed package owns it or anything in it, or when its
  name is an installed package's (`foo-git` removed, `foo` installed).
- Each candidate's evidence says when the package was removed, which signals
  matched each path, and how long nothing in them was read (by access time,
  under relatime). Its confidence is its least sure path's.
- `after_removal` gives the leftovers of packages the caller just removed.

## What was left out

- The terminal review, inquire, clap and tracing: the person reviews in
  steward.
- pacrid's journal, quarantine and undo: reclaim keeps the Trash and the
  journal.
- Orphaned dependencies: another crate finds those.
- Orphans under `/etc`, `/var/cache`, `/var/log` and `/var/lib`: those need
  root, and nothing here runs as root.
- The pacman hook, the PKGBUILD and the install script.
- The user config (ignored packages and paths, extra roots): the guard's
  ignore list does that job.
