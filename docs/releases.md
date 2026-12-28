# Shipping CozyCode

Use [master](https://github.com/ParkerrDev/CozyCode/tree/master) for current
development and [Releases](https://github.com/ParkerrDev/CozyCode/releases/latest)
for stable installs. A release tag identifies tested source even as work on
master continues. If a change needs wider testing, publish a GitHub prerelease
such as `v0.3.0-rc.1`. The desktop skips prereleases.

## Everyday changes

1. Fetch `origin` and check `git status -sb`. Start from the latest master.
2. Finish one change, add its regression tests and review the staged diff.
   Commit it separately from unrelated work. Use a lowercase subject.
3. Run `bin/check-repository` and the relevant [local checks](../GUIDE.md#verify).
   Push each tested checkpoint with `git push origin master` when authorized.
   If the remote advanced, reconcile the changes and retest.
4. Compare `git rev-parse HEAD` with `git ls-remote origin refs/heads/master`.
   GitHub repeats the quick checks on pushes and pull requests. Full builds
   and signing keys stay on the builder.

## Stable desktop releases

1. Update the version in the Rust workspace packages, lockfile, Apple bundle
   and Metal launcher. Commit the release notes. Run `bin/test` and
   `bin/check-repository` before pushing. Use a clean checkout of the pushed commit.
2. Follow [the builder setup](desktop-updates.md#one-build-for-two-desktops)
   and run `COZYCODE_SHARE_BUILDS=1 bin/install`. Keep the signed desktop
   index with the two archives from that build.
3. Run `bin/check-update` and `bin/check-release`. The checks exercise a
   new Linux install, upgrades, interruption, the signed index and the Mac
   bundle version. On an Apple silicon Mac, unpack the Mac archive in an
   empty directory. Run `./install` with a disposable home. To make the
   disk image, unpack its inner `desktop.tar.gz` and run
   `bin/mac-dmg Tasto.app CozyCode-mac.dmg` from the same revision.
   Verify the mounted app and the version it reports.
4. Create a draft with `gh release create vX.Y.Z --draft --target "$(git rev-parse HEAD)" --title "CozyCode X.Y.Z" --notes-file NOTES`.
   Attach the DMG, `p3code-linux-x86_64.tar.gz`, `p3code-macos-aarch64.tar.gz`
   and `SHA256SUMS`. Keep the archive names for existing updaters.
5. Compare each uploaded digest with its local file before publishing.
   Automatic GitHub updates require immutable releases. Check the repository
   setting before publication. Verify the live tag, platform downloads
   and release status after publishing. Ship fixes under a new version.
