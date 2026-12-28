# CozyCode

Work on `master`. Fetch before starting and check for other changes in the
worktree. Commit each finished, tested change with a short lowercase subject.
Stage only the files for that change. Keep private prompts, local settings,
keys and build output out of Git.

Run `bin/check-repository` and the relevant local tests before pushing.
For Rust changes, run formatting, strict Clippy and affected tests. For UI
changes, also run the desktop layout and rendering checks. Use `bin/test`
for cross-cutting changes. Resolve failures locally.

Push tested checkpoints to `origin/master` during development when publishing
is authorized. Fetch again first. Never force-push shared history. Verify
the remote commit after pushing. Use [versioned releases](docs/releases.md)
for installers. Publish a release only when requested.
