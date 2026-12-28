# disk

What fills the disk, and what in it could go. Three things, for steward's
agents and panel:

- `report` and `inspect`: disktree's report of a folder (the tree to a
  depth, the largest children at each level, the category disktree colours
  each one, free space and freshness), read from the scan cache the disktree
  app and `disktree-cli` keep in `~/.cache/disktree/scan-cache.redb`.
- `Duplicates` (`disk.duplicates`): files with the same content.
- `Backups` (`disk.backups`): backups and editor leftovers.

Both scanners are `reclaim::Scanner`s: they look, change nothing, and offer
each copy or leftover for the Trash.

## Where it comes from

The report is built on [disktree](https://github.com/tobi/disktree) by Tobi
Lütke (MIT), at commit `be79d03b3c34061832474f82b83d0490015ab880`. Its
`LICENSE` is here, with its copyright line.

- Kept: disktree's scanner, `disktree-scanner`, as a git dependency pinned to
  that commit, with only its `cache-db` feature (no `io-uring`). The scan, the
  cache, freshness and free space are its own, so what the person last saw in
  the app is what an agent sees. The report's shape follows `disktree-cli`'s
  JSON output (`crates/disktree-cli/src/json_out.rs`, schema version 1), with a
  category, a reclaim reason and a count of the children left out added to
  each node.
- Ported: `category_of_name` and `reclaim_of` from
  `disktree-core/src/classify.rs`, with their lists unchanged, and the
  git-store and largest-child rules beside them, rewritten without recursion
  over disktree's arena instead of `disktree-core`'s tree.
- Left out: `disktree-core` as a dependency (it brings chrono, which
  `cargo deny` refuses as unmaintained), the GPUI app, the terminal interface,
  remote scans over SSH, the treemap, and disktree's own removal: removing is
  done by steward through `reclaim`.

The duplicate and backup scanners are new.
