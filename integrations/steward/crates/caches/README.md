# caches

Finds developer caches that can be cleaned on Linux, as two reclaim scanners:
`caches.project` (caches inside Git projects, such as `target`, `node_modules`
and `__pycache__`) and `caches.global` (tool caches such as uv, npm, cargo and
mise). It never cleans anything itself: it offers reclaim candidates, and
reclaim carries them out.

## Ported from

[Plonge](https://github.com/mattt/plonge) by Mattt, at commit 0ac2088, under
the MIT license (see `LICENSE`). `rules/default.toml` is Plonge's rules file,
unchanged.

## Kept

- The rules file format, merged with the user's own rules from
  `~/.config/steward/caches.toml`.
- Projects found from mise's tracked configs and from Git repositories under
  search roots.
- Every Git check: a cache is ignored and holds no tracked file, has no
  repository at any depth inside it, is not a link, stays inside its project
  and matches no `refuse_inside` pattern.
- Activity from the HEAD reflog, Claude transcripts and Codex sessions, held
  against `quiet_hours`.
- The `/proc` check for folders a running program is using, public as
  `procs::users_of`.
- Global rules: prune and clear commands, `delete_contents` with Plonge's
  refusals, checks with `require` and `refuse`, and the temporary folder rule.

## Changed

- Findings use reclaim's model: `Delete`, `EmptyDir` and `Run` actions, with
  sizes from `reclaim::size::measure`.
- A Git repository anywhere inside a cache refuses it, Swift Package Manager
  checkouts included.
- Patterns support `*` and `?` but not character classes.
- The ZON reader is a small line reader that finds one field.
- Codex sessions count as activity.
- Temporary files are Medium risk, and `keep_names` rules give one item per
  entry so the kept names are never touched.
- Repositories are found under search roots as well as from mise.

## Left out

- The MCP server and its preview tokens, and Plonge's own clean and apply
  steps.
- The disk command, Paseo, goreleaser, Xcode, macOS `lsof` and `ps`, and the
  Swift Package Manager checkout analysis.
