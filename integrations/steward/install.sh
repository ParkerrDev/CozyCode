#!/bin/bash
# steward on Omarchy: the program, its service and the bar plugin. Nothing
# here needs root. Safe to re-run: a re-run builds again and restarts the
# service, so the new program is the one running.
#
#   ~/.local/bin/steward                    the program
#   ~/.config/systemd/user/steward.service  the service that records
#   ~/.config/systemd/user/steward-prune.*   the daily look for what nobody
#                                              uses (it never takes anything)
#   ~/.config/omarchy/plugins/steward       the bar widget and its panel,
#                                              linked to omarchy/ here
#
# The plugin is linked, not turned on: that is yours to do, below.
#
# STEWARD_PREBUILT=/path/to/steward installs that program instead of
# building one. The service is only touched when HOME is the account's own,
# which is what lets this be tried against a scratch HOME.
set -euo pipefail

HERE=$(dirname "$(readlink -f "$0")")
BIN=$HOME/.local/bin
CONFIG=${XDG_CONFIG_HOME:-$HOME/.config}
UNITS=$CONFIG/systemd/user
PLUGIN=$CONFIG/omarchy/plugins/steward
say() { printf '\033[1m%s\033[0m\n' "$*"; }

# Whether this is the person's own session, whose service manager and shell
# are the ones to talk to.
own_home() {
  local own
  own=$(getent passwd "$(id -u)" | cut -d: -f6)
  [ -n "$own" ] && [ "$HOME" = "$own" ]
}

# steward was called screentime, and its prune was tidy. An old install is
# taken over once: its service stopped and its files moved, so what it
# recorded and what you decided carry on under the new names.
from_screentime() {
  local data=${XDG_DATA_HOME:-$HOME/.local/share} state=${XDG_STATE_HOME:-$HOME/.local/state}
  local found=
  if own_home && systemctl --user show-environment >/dev/null 2>&1; then
    for unit in screentime.service screentime-tidy.timer screentime-tidy.service; do
      if systemctl --user cat "$unit" >/dev/null 2>&1; then
        found=1
        systemctl --user disable --now --quiet "$unit" 2>/dev/null || true
      fi
    done
    command -v omarchy >/dev/null && omarchy plugin disable screentime >/dev/null 2>&1 || true
  fi
  for unit in screentime.service screentime-tidy.timer screentime-tidy.service; do
    [ -e "$UNITS/$unit" ] && found=1 && rm -f "$UNITS/$unit"
  done
  for dir in "$data" "$state" "$CONFIG"; do
    if [ -d "$dir/screentime" ] && [ ! -e "$dir/steward" ]; then
      found=1
      mv "$dir/screentime" "$dir/steward"
    fi
  done
  for pair in screentime.db:steward.db tidy.db:prune.db; do
    for end in "" -wal -shm; do
      local from=$data/steward/${pair%%:*}$end to=$data/steward/${pair##*:}$end
      [ -e "$from" ] && [ ! -e "$to" ] && mv "$from" "$to"
    done
  done
  for link in "$CONFIG/omarchy/plugins/screentime" "$HOME/.config/homescreen/widgets/screentime"; do
    [ -L "$link" ] && found=1 && rm -f "$link"
  done
  [ -e "$BIN/screentime" ] && found=1 && rm -f "$BIN/screentime"
  if [ -n "$found" ]; then
    say "From screentime"
    echo "  its service stopped, its records and decisions moved to steward"
  fi
}
from_screentime

if [ -n "${STEWARD_PREBUILT:-}" ]; then
  say "Using $STEWARD_PREBUILT"
  PROGRAM=$STEWARD_PREBUILT
else
  command -v cargo >/dev/null || {
    echo "steward is built with Rust, and cargo is not installed. On Omarchy:" >&2
    echo "  omarchy install dev-env rust" >&2
    exit 1
  }
  say "Building (a few minutes the first time)"
  (cd "$HERE" && cargo build --release --locked --quiet)
  PROGRAM=$HERE/target/release/steward
fi

mkdir -p "$BIN"
# By rename, so a copy that is running is never written into.
if [[ $PROGRAM == "${HERE%/*}/bin/steward" ]] &&
    [[ -f $HERE/../.omarchycode-integrations ]]; then
  if [[ ! "$BIN/steward" -ef "$PROGRAM" ]]; then
    echo 'The existing steward command belongs to a different installation.' >&2
    exit 1
  fi
else
  install -m 0755 "$PROGRAM" "$BIN/.steward.new"
  mv -f "$BIN/.steward.new" "$BIN/steward"
fi
echo "  $("$BIN/steward" version)"

say "Service"
mkdir -p "$UNITS"
install -m 0644 "$HERE/systemd/steward.service" "$UNITS/steward.service"
install -m 0644 "$HERE/systemd/steward-prune.service" "$UNITS/steward-prune.service"
install -m 0644 "$HERE/systemd/steward-prune.timer" "$UNITS/steward-prune.timer"
if own_home && systemctl --user show-environment >/dev/null 2>&1; then
  systemctl --user daemon-reload
  systemctl --user enable --quiet steward.service
  # Restarted, not just started: a re-run means a new program.
  systemctl --user restart steward.service
  echo "  steward.service: $(systemctl --user is-active steward.service)"
  systemctl --user enable --quiet --now steward-prune.timer
  echo "  steward-prune.timer: $(systemctl --user is-active steward-prune.timer) (a daily scan; it only looks)"
else
  echo "  unit written to $UNITS; not started (this is not the account's own session)"
fi

say "Plugin"
mkdir -p "$(dirname "$PLUGIN")"
if [ -e "$PLUGIN" ] && [ ! -L "$PLUGIN" ]; then
  echo "  $PLUGIN exists and is not a link; left alone"
else
  ln -sfn "$HERE/omarchy" "$PLUGIN"
  echo "  $PLUGIN -> $HERE/omarchy"
fi

# The desktop widget, where Homescreen is installed to draw it. Homescreen
# looks below the home folder, as Omarchy's shell does.
WIDGETS=$HOME/.config/homescreen/widgets
if [ -d "$WIDGETS" ]; then
  say "Desktop widget"
  if [ -e "$WIDGETS/steward" ] && [ ! -L "$WIDGETS/steward" ]; then
    echo "  $WIDGETS/steward exists and is not a link; left alone"
  else
    ln -sfn "$HERE/widget" "$WIDGETS/steward"
    echo "  $WIDGETS/steward -> $HERE/widget (Homescreen's edit mode places it)"
  fi
fi

say "Yours to do, in a terminal"
echo "  steward doctor                         what is set up, and what works"
echo "  steward prune scan, then prune list what nobody uses; only you decide"
echo "  omarchy-shell shell rescanPlugins      so the shell finds the plugin"
echo "  omarchy plugin enable steward          the widget in the bar"
