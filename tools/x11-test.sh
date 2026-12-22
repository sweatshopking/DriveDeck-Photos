#!/bin/sh
# Copying on X11, tried with another program (xclip): in a sandbox with a desktop of its own, no
# home folder and no network, so nobody's real clipboard is touched.
set -eu
cd "$(dirname "$0")/.."
T=$(cargo test --lib --no-run --message-format=json 2>/dev/null | sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' | tail -1)
printf 'test:x:%s:%s::/tmp:/bin/sh\n' "$(id -u)" "$(id -g)" > target/x11-passwd
bwrap --unshare-all --die-with-parent --new-session --clearenv \
  --ro-bind /usr /usr --symlink usr/lib /lib --symlink usr/lib /lib64 --symlink usr/bin /bin \
  --ro-bind target/x11-passwd /etc/passwd --ro-bind /etc/fonts /etc/fonts --ro-bind /etc/ld.so.cache /etc/ld.so.cache \
  --proc /proc --dev /dev --tmpfs /tmp --perms 1777 --dir /tmp/.X11-unix --tmpfs /run --perms 0700 --dir /run/user --ro-bind "$T" /test \
  --setenv PATH /usr/bin --setenv HOME /tmp --setenv XDG_RUNTIME_DIR /run/user --setenv DDP_OWN_X 1 --setenv RUST_BACKTRACE 1 \
  --setenv KWIN_COMPOSE Q --setenv __EGL_VENDOR_LIBRARY_FILENAMES /usr/share/glvnd/egl_vendor.d/50_mesa.json --setenv LANG C.UTF-8 \
  -- dbus-run-session -- kwin_wayland --virtual --xwayland --no-lockscreen --socket x11-test \
     --exit-with-session "/usr/bin/sh -c 'env -u WAYLAND_DISPLAY timeout 120 /test --ignored --nocapture another_program_pastes_it >/tmp/out 2>&1; cat /tmp/out'" 2>&1 | grep -v "^kwin\|^kf\|portal" | tail -${LINES_OUT:-25}
