#!/usr/bin/env bash
# Builds Photos as it is in this folder and starts it to try it, with settings, library and cache of its own: nothing of yours is used
# but the folder that's named. (It has to be run in a desktop session, on Wayland or X11.)
#   tools/linux/photos.sh ~/some/copies
#   tools/linux/photos.sh                   the folder from the last time; the first time, 72 made-up photos
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
[ -n "${WAYLAND_DISPLAY:-}${DISPLAY:-}" ] || { echo "There's no desktop here: start it in a terminal on the desktop, not over ssh." >&2; exit 1; }
if [ -x "${DDP_TOOLS:-/var/tmp/ddp-linux-test}/cargo/bin/cargo" ]; then . "$HERE/env.sh"; fi
cd "$HERE/../.."
B="${DDP_TOOLS:-/var/tmp/ddp-linux-test}/box-try"; mkdir -p "$B"/config/drivedeck-photos "$B"/{data,cache}
S="$B/config/drivedeck-photos/settings.json"
if [ $# -eq 0 ] && [ ! -f "$S" ]; then
  [ -d "$B/samples" ] || cargo run --locked --example make-samples -- "$B/samples"
  set -- "$B/samples"
fi
if [ $# -gt 0 ]; then
  F=$(cd "$1" && pwd)
  printf '{"folders": ["%s"], "no_updates": true}\n' "$(sed 's/[\\"]/\\&/g' <<<"$F")" > "$S"
fi
cargo build --locked
export XDG_CONFIG_HOME="$B/config" XDG_DATA_HOME="$B/data" XDG_CACHE_HOME="$B/cache"
exec "${CARGO_TARGET_DIR:-target}/debug/drivedeck-photos"
