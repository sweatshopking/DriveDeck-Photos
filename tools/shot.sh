#!/bin/sh
# A picture of the window with the MADE-UP library, for checks:  tools/shot.sh name [DDP_SHOT_OPEN=3 ...]
# It runs in a sandbox with no home folder, no network and no desktop session, so real photos
# can't be in it. Make the library first: tools/make-test-library.py
set -eu
cd "$(dirname "$0")/.."
name=$1; shift
case $name in *[!a-z0-9-]*|'') echo "Name: small letters, digits and - only" >&2; exit 2;; esac
# (DDP_LIB=.testlib-huge: the big one, tools/make-huge-library.py; DDP_FAST=1: as quick as the real app)
L=${DDP_LIB:-.testlib}; case $L in .testlib|.testlib-huge) ;; *) echo "Not a test library" >&2; exit 2;; esac
B=debug; [ -z "${DDP_FAST:-}" ] || B=release
[ -f $L/MADE-UP-LIBRARY ] || { echo "No made-up library yet: run tools/make-test-library.py" >&2; exit 1; }
for v in "$@"; do case $v in DDP_SHOT_AFTER=*|DDP_SHOT_TAB=*|DDP_SHOT_FOLDER=*|DDP_SHOT_OPEN=*|DDP_SHOT_SEARCH=*|DDP_SHOT_TYPED=*|DDP_SHOT_CLICKS=*|DDP_GLASS=*|DDP_LACKS=1|DDP_WELCOME=1|DDP_NEWS=[0-9.]*|DDP_DESK=1|DDP_ROOM=*|LANGUAGE=[a-z][a-z]|LANGUAGE=[a-z][a-z]_[A-Z][A-Z]) ;; *) echo "Not allowed: $v" >&2; exit 2;; esac; done
cargo build -q $([ $B = debug ] || echo --release) --features shots --target-dir target/shots
rm -f "$L/shots/$name.png"
T=/ddp-test
# DDP_GPU=1: drawn by the graphics card, as in the real app (still no home, network or session)
DRAW=winit-software GPU="--setenv KWIN_COMPOSE Q"
if [ -n "${DDP_GPU:-}" ]; then
  DRAW=winit-femtovg GPU="--ro-bind /sys /sys"
  for d in /dev/dri /dev/nvidia*; do [ ! -e "$d" ] || GPU="$GPU --dev-bind $d $d"; done
fi
# DDP_X11=1: on a desktop where windows speak X11
APP=/app/drivedeck-photos X=
if [ -n "${DDP_X11:-}" ]; then
  X="--xwayland" APP="/usr/bin/env -u WAYLAND_DISPLAY /app/drivedeck-photos"
  GPU="$GPU --tmpfs /tmp --perms 1777 --dir /tmp/.X11-unix --setenv __EGL_VENDOR_LIBRARY_FILENAMES /usr/share/glvnd/egl_vendor.d/50_mesa.json"
fi
# DDP_DRAG=drag|over|paste: files come from another window, by mouse or with Ctrl+V (tools/drag-test.py)
if [ -n "${DDP_DRAG:-}" ]; then
  case $DDP_DRAG in drag|over|paste) ;; *) echo "Not allowed: $DDP_DRAG" >&2; exit 2;; esac
  printf '#!/bin/sh\npython3 /app/drag-test.py %s /ddp-test/camera/DCIM &\nexec %s\n' "$DDP_DRAG" "$APP" > $L/drag.sh
  chmod +x $L/drag.sh; APP=$T/drag.sh
  GPU="$GPU --ro-bind tools/drag-test.py /app/drag-test.py --setenv KWIN_WAYLAND_NO_PERMISSION_CHECKS 1"
fi
# DDP_PC=2: as another computer: its own settings and library, with the same OneDrive folder
H=$T/home; C=$H/.config D=$H/.local/share K=$H/.cache
if [ "${DDP_PC:-1}" = 2 ]; then C=$H/.pc2/config D=$H/.pc2/data K=$H/.pc2/cache; fi
# DDP_ONLINE=1: as a computer that has few of the photos; the others are on a pretend OneDrive in
# the sandbox (tools/fake-onedrive.py)
FAKE=
if [ -n "${DDP_ONLINE:-}" ]; then
  python3 tools/fake-onedrive.py make $L
  C=$H/.pc3/config D=$H/.pc3/data K=$H/.pc3/cache
  FAKE="--ro-bind tools/fake-onedrive.py /app/fake-onedrive.py --setenv LODG_TEST_MICROSOFT http://127.0.0.1:8099"
fi
# (the message bus turns away anyone it can't look up)
printf 'test:x:%s:%s::/ddp-test/home:/bin/sh\n' "$(id -u)" "$(id -g)" > $L/passwd
timeout ${DDP_LIMIT:-90} bwrap --unshare-all --die-with-parent --new-session --clearenv \
  --ro-bind /usr /usr --symlink usr/lib /lib --symlink usr/lib /lib64 --symlink usr/bin /bin --symlink usr/bin /sbin \
  --ro-bind $L/passwd /etc/passwd --ro-bind /etc/fonts /etc/fonts --ro-bind /etc/ld.so.cache /etc/ld.so.cache \
  --proc /proc --dev /dev --tmpfs /tmp --tmpfs /run --perms 0700 --dir /run/user \
  --bind $L $T --ro-bind target/shots/$B/drivedeck-photos /app/drivedeck-photos \
  --setenv PATH /usr/bin --setenv HOME $T/home --setenv LANG C.UTF-8 --setenv TZ Europe/Oslo \
  --setenv XDG_CONFIG_HOME $C --setenv XDG_DATA_HOME $D \
  --setenv XDG_CACHE_HOME $K --setenv XDG_RUNTIME_DIR /run/user \
  $GPU $FAKE --setenv SLINT_BACKEND $DRAW --setenv KWIN_SCREENSHOT_NO_PERMISSION_CHECKS 1 --setenv DDP_SHOT "$T/shots/$name.png" \
  -- /bin/sh -c '[ ! -e /app/fake-onedrive.py ] || { python3 /app/fake-onedrive.py serve /ddp-test 8099 & sleep 1; }; exec /usr/bin/env "$@"' sh \
     "$@" dbus-run-session -- kwin_wayland --virtual --no-lockscreen --width 1600 --height 1000 \
     --socket ddp-shot $X --exit-with-session "$APP" >$L/shots/log.txt 2>&1 || true
[ -f "$L/shots/$name.png" ] || { echo "No picture. The end of the log:" >&2; tail -20 $L/shots/log.txt >&2; exit 1; }
echo "$PWD/$L/shots/$name.png"
