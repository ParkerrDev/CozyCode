#!/bin/bash
# Take steward off this machine: stop its service and remove the program,
# the unit and the plugin link. What it recorded stays, since it is yours,
# unless --purge is given. Safe to re-run.
#
#   ./uninstall.sh [--purge]
#
# --purge also removes the databases (every day recorded, and prune.db), what
# prune journaled and backed up, the settings and the limits. The service and
# the shell are only touched when HOME is the account's own, as in install.sh.
set -euo pipefail

BIN=$HOME/.local/bin
CONFIG=${XDG_CONFIG_HOME:-$HOME/.config}
DATA=${XDG_DATA_HOME:-$HOME/.local/share}
STATE=${XDG_STATE_HOME:-$HOME/.local/state}
PLUGIN=$CONFIG/omarchy/plugins/steward
say() { printf '\033[1m%s\033[0m\n' "$*"; }

own_home() {
  local own
  own=$(getent passwd "$(id -u)" | cut -d: -f6)
  [ -n "$own" ] && [ "$HOME" = "$own" ]
}

purge=no
for arg in "$@"; do
  case $arg in
    --purge) purge=yes ;;
    *) echo "usage: ./uninstall.sh [--purge]" >&2; exit 2 ;;
  esac
done

say "Plugin"
if own_home && command -v omarchy >/dev/null 2>&1 && [ -L "$PLUGIN" ]; then
  # Off the bar first, so no entry is left pointing at nothing.
  omarchy plugin disable steward >/dev/null 2>&1 || true
fi
if [ -L "$PLUGIN" ]; then
  rm -f "$PLUGIN"
  echo "  removed the link $PLUGIN"
elif [ -e "$PLUGIN" ]; then
  echo "  $PLUGIN is not a link; left alone"
fi
WIDGET=$HOME/.config/homescreen/widgets/steward
if [ -L "$WIDGET" ]; then
  rm -f "$WIDGET"
  echo "  removed the link $WIDGET"
fi

say "Service"
if own_home && systemctl --user show-environment >/dev/null 2>&1; then
  systemctl --user disable --now steward.service >/dev/null 2>&1 || true
  systemctl --user disable --now steward-prune.timer >/dev/null 2>&1 || true
fi
rm -f "$CONFIG/systemd/user/steward.service"
rm -f "$CONFIG/systemd/user/steward-prune.service" "$CONFIG/systemd/user/steward-prune.timer"
if own_home && systemctl --user show-environment >/dev/null 2>&1; then
  systemctl --user daemon-reload
fi
echo "  removed steward.service and the steward-prune timer"

say "Program"
rm -f "$BIN/steward"
echo "  removed $BIN/steward"

if [ "$purge" = yes ]; then
  say "What it recorded"
  rm -rf "$DATA/steward" "$CONFIG/steward" "$STATE/steward"
  rm -rf "${XDG_RUNTIME_DIR:-/nonexistent}/steward"
  echo "  removed $DATA/steward, $STATE/steward and $CONFIG/steward"
else
  echo
  echo "Kept, since it is yours: $DATA/steward (the databases, prune.db too),"
  echo "$STATE/steward (what prune took, and backups) and $CONFIG/steward."
  echo "./uninstall.sh --purge removes those too."
fi
