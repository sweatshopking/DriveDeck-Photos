#!/bin/sh
# Changes of photos that are only online, against a pretend OneDrive, in a sandbox: no home folder
# and no network, so nothing real can be reached. Then signing in to it, in the window.
set -eu
cd "$(dirname "$0")/.."
T=.testlib-online
[ ! -e $T ] || { [ -f $T/MADE-UP-LIBRARY ] || { echo "$T isn't a test library" >&2; exit 1; }; rm -r $T; }
mkdir -p $T; echo "Drawn by tools/fake-onedrive.py. No real photos." > $T/MADE-UP-LIBRARY
python3 tools/fake-onedrive.py make $T
bins=$(cargo test -q --features shots --target-dir target/shots --lib --test online --no-run --message-format=json | python3 -c '
import json, sys
made = {j["target"]["name"]: j["executable"] for j in map(json.loads, sys.stdin) if j.get("executable")}
print(made["online"], made["drivedeck_photos"])')
in_sandbox() { # the program, what to run of it, and which computer it's on
  H=/ddp-test/home/$3
  timeout 120 bwrap --unshare-all --die-with-parent --new-session --clearenv \
    --ro-bind /usr /usr --symlink usr/lib /lib --symlink usr/lib /lib64 --symlink usr/bin /bin --ro-bind /etc/ld.so.cache /etc/ld.so.cache \
    --proc /proc --dev /dev --tmpfs /tmp --bind $T /ddp-test --ro-bind "$1" /app/online --ro-bind tools/fake-onedrive.py /app/fake-onedrive.py \
    --setenv PATH /usr/bin --setenv HOME /ddp-test/home --setenv LANG C.UTF-8 --setenv DDP_PRETEND /ddp-test \
    --setenv XDG_CONFIG_HOME $H/config --setenv XDG_DATA_HOME $H/data --setenv XDG_CACHE_HOME $H/cache \
    --setenv LODG_TEST_MICROSOFT http://127.0.0.1:8099 \
    -- /bin/sh -c 'python3 /app/fake-onedrive.py serve /ddp-test 8099 >/ddp-test/log.txt 2>&1 & sleep 1; exec /app/online '"$2"' --ignored --nocapture'
}
in_sandbox "${bins% *}" "" .pc3
in_sandbox "${bins#* }" app::connect::tests .pc4
