#!/bin/sh
# Photos on a real GNOME, in a container without network: the whole desktop with the made-up library.
#   tools/gnome-shot.sh name [DDP_SHOT_...=...]     (after tools/shot.sh has built it, with DDP_FAST=1)
# The container is made once:  podman build -t ddp-gnome2 -f tools/gnome.Containerfile tools
set -eu
cd "$(dirname "$0")/.."
name=$1; shift
case $name in *[!a-z0-9-]*|'') echo "Name: small letters, digits and - only" >&2; exit 2;; esac
[ -f .testlib/MADE-UP-LIBRARY ] || { echo "No made-up library yet" >&2; exit 1; }
cat > target/gnome/run.sh <<'R'
export HOME=/ddp-test/home XDG_CONFIG_HOME=/ddp-test/home/.config XDG_DATA_HOME=/ddp-test/home/.local/share XDG_CACHE_HOME=/ddp-test/home/.cache
export XDG_RUNTIME_DIR=/run/ddp LANG=C.UTF-8 TZ=Pacific/Auckland LIBGL_ALWAYS_SOFTWARE=1 XDG_CURRENT_DESKTOP=GNOME XDG_SESSION_TYPE=wayland
mkdir -p -m 700 /run/ddp /run/dbus; export DBUS_SYSTEM_BUS_ADDRESS=unix:path=/run/dbus/system_bus_socket; dbus-daemon --session --fork --address=$DBUS_SYSTEM_BUS_ADDRESS; (python -m dbusmock --system --template logind >/dev/null 2>&1 &); sleep 1
exec dbus-run-session -- sh -c '
  gsettings set org.gnome.desktop.interface color-scheme prefer-dark
  for k in picture-uri picture-uri-dark; do gsettings set org.gnome.desktop.background $k file:///ddp-test/home/OneDrive/Pictures/Public/$(ls /ddp-test/home/OneDrive/Pictures/Public | head -1); done
  gnome-shell --headless --unsafe-mode --wayland --wayland-display gnome-0 --virtual-monitor 1600x1000 --no-x11 >/ddp-test/shots/gnome.txt 2>&1 &
  sleep 8
  export WAYLAND_DISPLAY=gnome-0 SLINT_BACKEND='"$DDP_DRAW"' DDP_SHOT=/ddp-test/shots/$DDP_NAME-in.png
  /app/drivedeck-photos >/ddp-test/shots/log.txt 2>&1 &
  sleep ${DDP_AT:-8}
  gdbus call --session --dest org.gnome.Shell --object-path /org/gnome/Shell --method org.gnome.Shell.Eval "Main.overview.hide(); global.get_window_actors().map(a => [a.meta_window.title, a.meta_window.get_frame_rect().width, a.meta_window.is_maximized?.()]).toString()"
  # (DDP_PASTE="x y": a real right click on the first photo and a click there; then what GNOME has to paste)
  [ -z "${DDP_PASTE:-}" ] || { sleep 3; python /click.py $DDP_PASTE; }
  sleep 1
  gdbus call --session --dest org.gnome.Shell.Screenshot --object-path /org/gnome/Shell/Screenshot --method org.gnome.Shell.Screenshot.Screenshot false false /ddp-test/shots/$DDP_NAME.png
  wait %2'
R
set -- $(for v in "$@"; do printf -- '--env=%s\n' "$(printf %s "$v" | sed 's/ /\a/g')"; done)
IFS='
'
podman run --rm --network none --security-opt label=disable --hostname ddp --env DDP_NAME="$name" --env DDP_DRAW="${DDP_DRAW:-winit-software}" --env DDP_AT="${DDP_AT:-8}" --env DDP_PASTE="${DDP_PASTE:-}" \
  $(for v in "$@"; do printf '%s\n' "$v" | tr '\a' ' '; done) \
  -v "$PWD/.testlib:/ddp-test" -v "$PWD/target/shots/release/drivedeck-photos:/app/drivedeck-photos:ro" -v "$PWD/target/gnome/run.sh:/run.sh:ro" -v "$PWD/tools/gnome-click.py:/click.py:ro" \
  ddp-gnome2 timeout 90 sh /run.sh
