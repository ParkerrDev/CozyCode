#!/bin/bash
# install.sh and uninstall.sh, against a scratch HOME and nowhere else: the
# program lands where it should, the plugin is linked and not turned on, a
# re-run changes nothing it should not, and removing leaves what was recorded.
# systemctl and the shell's commands are stand-ins that note being called, and
# must not be, since HOME is not the account's own.
#
#   tests/install.sh
set -euo pipefail

ROOT=$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)
SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/steward-install.XXXXXX")
trap 'rm -rf "$SCRATCH"' EXIT

HOME_DIR=$SCRATCH/home
mkdir -p "$HOME_DIR" "$SCRATCH/bin"
failures=0
check() { # check DESCRIPTION COMMAND...
  local what=$1
  shift
  if "$@"; then
    printf '  ok    %s\n' "$what"
  else
    printf '  FAIL  %s\n' "$what"
    failures=$((failures + 1))
  fi
}

for program in systemctl omarchy omarchy-shell; do
  printf '#!/bin/sh\necho "%s $*" >> "%s/calls"\n' "$program" "$SCRATCH" >"$SCRATCH/bin/$program"
  chmod +x "$SCRATCH/bin/$program"
done

(cd "$ROOT" && cargo build --quiet)
export STEWARD_PREBUILT=$ROOT/target/debug/steward
quiet() { "$@" >/dev/null 2>&1; }
run() {
  env -i HOME="$HOME_DIR" PATH="$SCRATCH/bin:/usr/bin:/bin" STEWARD_PREBUILT="$STEWARD_PREBUILT" "$@"
}

echo "install"
run "$ROOT/install.sh" >"$SCRATCH/install.out" 2>&1 || { cat "$SCRATCH/install.out"; exit 1; }
check "the program is installed and runs" test -x "$HOME_DIR/.local/bin/steward"
check "it says its version" run "$HOME_DIR/.local/bin/steward" version
check "the unit is written" grep -q 'ExecStart=%h/.local/bin/steward daemon' "$HOME_DIR/.config/systemd/user/steward.service"
check "the unit runs with the graphical session" grep -q 'WantedBy=graphical-session.target' "$HOME_DIR/.config/systemd/user/steward.service"
check "the plugin is linked to this checkout" test "$(readlink "$HOME_DIR/.config/omarchy/plugins/steward")" = "$ROOT/omarchy"
check "the plugin's manifest is reachable through the link" test -f "$HOME_DIR/.config/omarchy/plugins/steward/manifest.json"
check "systemctl and the shell were not touched" test ! -e "$SCRATCH/calls"
check "the plugin is not turned on for the person" grep -q 'omarchy plugin enable steward' "$SCRATCH/install.out"
if command -v omarchy >/dev/null 2>&1 && [ -x /usr/share/omarchy/bin/omarchy-plugin-validate ]; then
  check "Omarchy accepts the plugin" /usr/share/omarchy/bin/omarchy-plugin-validate "$ROOT/omarchy"
fi

echo "install again"
before=$(stat -c %i "$HOME_DIR/.local/bin/steward")
run "$ROOT/install.sh" >"$SCRATCH/install2.out" 2>&1 || { cat "$SCRATCH/install2.out"; exit 1; }
check "a re-run replaces the program by rename" test "$(stat -c %i "$HOME_DIR/.local/bin/steward")" != "$before"
check "a re-run leaves the plugin link as it was" test "$(readlink "$HOME_DIR/.config/omarchy/plugins/steward")" = "$ROOT/omarchy"
check "a re-run leaves no stray files in the bin directory" test "$(ls -A "$HOME_DIR/.local/bin")" = "steward"

echo "a plugin directory that is not ours is left alone"
rm "$HOME_DIR/.config/omarchy/plugins/steward"
mkdir "$HOME_DIR/.config/omarchy/plugins/steward"
echo mine >"$HOME_DIR/.config/omarchy/plugins/steward/notes"
run "$ROOT/install.sh" >"$SCRATCH/install3.out" 2>&1
check "it is still a directory with the person's file in it" test -f "$HOME_DIR/.config/omarchy/plugins/steward/notes"
check "and it said so" grep -q 'is not a link; left alone' "$SCRATCH/install3.out"
rm -rf "$HOME_DIR/.config/omarchy/plugins/steward"
run "$ROOT/install.sh" >/dev/null 2>&1

echo "what it recorded"
mkdir -p "$HOME_DIR/.local/share/steward" "$HOME_DIR/.config/steward"
echo data >"$HOME_DIR/.local/share/steward/steward.db"
echo limits >"$HOME_DIR/.config/steward/limits.toml"

echo "uninstall"
run "$ROOT/uninstall.sh" >"$SCRATCH/uninstall.out" 2>&1 || { cat "$SCRATCH/uninstall.out"; exit 1; }
check "the program is gone" test ! -e "$HOME_DIR/.local/bin/steward"
check "the unit is gone" test ! -e "$HOME_DIR/.config/systemd/user/steward.service"
check "the plugin link is gone" test ! -e "$HOME_DIR/.config/omarchy/plugins/steward"
check "the database is kept" test -f "$HOME_DIR/.local/share/steward/steward.db"
check "the limits are kept" test -f "$HOME_DIR/.config/steward/limits.toml"
check "and it said they were kept" grep -q 'Kept, since it is yours' "$SCRATCH/uninstall.out"
check "systemctl and the shell were not touched" test ! -e "$SCRATCH/calls"

echo "uninstall again, and purge"
check "a second removal is harmless" quiet run "$ROOT/uninstall.sh"
check "an unknown option is refused" bash -c "! env -i HOME='$HOME_DIR' PATH=/usr/bin:/bin '$ROOT/uninstall.sh' --nope 2>/dev/null"
run "$ROOT/uninstall.sh" --purge >/dev/null 2>&1
check "purge removes the database" test ! -e "$HOME_DIR/.local/share/steward"
check "purge removes the settings" test ! -e "$HOME_DIR/.config/steward"
echo "an old screentime install is taken over"
mkdir -p "$HOME_DIR/.local/share/screentime" "$HOME_DIR/.local/state/screentime" "$HOME_DIR/.config/screentime" "$HOME_DIR/.config/systemd/user" "$HOME_DIR/.local/bin"
echo spans >"$HOME_DIR/.local/share/screentime/screentime.db"
echo decisions >"$HOME_DIR/.local/share/screentime/tidy.db"
echo "[limits]" >"$HOME_DIR/.config/screentime/limits.toml"
echo old >"$HOME_DIR/.config/systemd/user/screentime.service"
echo old >"$HOME_DIR/.local/bin/screentime"
run "$ROOT/install.sh" >"$SCRATCH/install4.out" 2>&1
check "the recording moved" grep -q spans "$HOME_DIR/.local/share/steward/steward.db"
check "the decisions moved" grep -q decisions "$HOME_DIR/.local/share/steward/prune.db"
check "the limits moved" test -f "$HOME_DIR/.config/steward/limits.toml"
check "the old folders are gone" test ! -e "$HOME_DIR/.local/share/screentime" -a ! -e "$HOME_DIR/.config/screentime"
check "the old unit and program are gone" test ! -e "$HOME_DIR/.config/systemd/user/screentime.service" -a ! -e "$HOME_DIR/.local/bin/screentime"
check "and it said so" grep -q 'From screentime' "$SCRATCH/install4.out"
run "$ROOT/uninstall.sh" --purge >/dev/null 2>&1
check "nothing outside the scratch home was written" test -z "$(find "$HOME_DIR" -type f -not -path '*/.config/*' -not -path '*/.local/*' | head -1)"

echo
if [ "$failures" -eq 0 ]; then
  echo "install: all checks passed"
else
  echo "install: $failures check(s) failed"
  exit 1
fi
