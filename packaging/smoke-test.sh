#!/usr/bin/env bash
# Installs a built package on a fresh system the way a user would, then checks that what it needs
# came along and that the window opens and draws, without a graphics driver, an account or any
# setup. Run as root in a clean container, with this folder at /src:
#
#   packaging/smoke-test.sh deb|rpm|appimage
#
# Saves a picture of the first window as dist/smoke-<kind>-<system>.png.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DIST="$ROOT/dist"
ARCH="$(uname -m)"
SYSTEM="$(. /etc/os-release && echo "$ID-${VERSION_ID:-new}")"
kind="${1:-}"
log() { printf '\n==> %s\n' "$*"; }

# Only test tools are installed here; everything the app needs must come from the package.
case "$kind" in
    deb)
        export DEBIAN_FRONTEND=noninteractive
        apt-get update -qq
        apt-get install -y -qq "$DIST"/drivedeck-photos_*_"$(dpkg --print-architecture)".deb >/dev/null
        apt-get install -y -qq --no-install-recommends xvfb imagemagick >/dev/null
        app=(drivedeck-photos)
        ;;
    rpm)
        dnf install -y -q "$DIST"/drivedeck-photos-*."$ARCH".rpm >/dev/null
        dnf install -y -q xorg-x11-server-Xvfb ImageMagick >/dev/null
        app=(drivedeck-photos)
        ;;
    appimage)
        export DEBIAN_FRONTEND=noninteractive
        apt-get update -qq
        # what every Linux desktop has, and AppImages take from the system
        apt-get install -y -qq --no-install-recommends fontconfig fonts-dejavu-core \
            libx11-6 libx11-xcb1 libxcursor1 libxrandr2 libxi6 \
            libwayland-client0 libwayland-cursor0 libwayland-egl1 libegl1 libgl1 \
            libasound2* libdrm2 libgbm1 libharfbuzz0b libfribidi0 libfreetype6 \
            xvfb imagemagick >/dev/null
        image=("$DIST"/DriveDeck-Photos-*-"$ARCH".AppImage)
        chmod +x "${image[0]}" # (lost on the way from the build)
        export APPIMAGE_EXTRACT_AND_RUN=1
        app=("${image[0]}")
        ;;
    *) echo "usage: $0 deb|rpm|appimage" >&2; exit 2 ;;
esac

log "On $SYSTEM"
"${app[@]}" --check | tee /tmp/check
# Fedora leaves the HEIC decoder out of its own packages: Photos says so and gives the line that adds it (src/need.rs)
grep -v "$([[ $SYSTEM = fedora-* ]] && echo '^HEIC photos: no$' || echo '^$')" /tmp/check | grep -q 'no$' && { echo "error: something it needs didn't come along" >&2; bad=1; }

export XDG_RUNTIME_DIR=/tmp/smoke-runtime HOME=/tmp/smoke-home
rm -rf "$XDG_RUNTIME_DIR" "$HOME"; mkdir -p -m 700 "$XDG_RUNTIME_DIR" "$HOME"
Xvfb :99 -screen 0 1280x800x24 >/dev/null 2>&1 &
xvfb=$!
sleep 2
DISPLAY=:99 "${app[@]}" >/tmp/smoke-app.log 2>&1 &
pid=$!
shot="$DIST/smoke-$kind-$SYSTEM.png"
# the empty screen is black, the window dark with light words: wait until it has drawn them
for _ in $(seq 30); do
    sleep 1
    kill -0 "$pid" 2>/dev/null || { cat /tmp/smoke-app.log; echo "error: the app exited" >&2; exit 1; }
    DISPLAY=:99 import -window root "$shot"
    if awk -v b="$(convert "$shot" -colorspace Gray -format '%[fx:maxima]' info:)" 'BEGIN { exit !(b > 0.8) }'; then
        sleep 2; DISPLAY=:99 import -window root "$shot"
        log "Window drawn: $shot"
        kill "$pid" "$xvfb"
        exit "${bad:-0}"
    fi
done
cat /tmp/smoke-app.log
echo "error: no window appeared within 30 seconds" >&2
exit 1
