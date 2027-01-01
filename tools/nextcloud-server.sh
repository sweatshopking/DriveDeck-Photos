#!/bin/sh
# Photos with a real Nextcloud server: a throwaway one on this computer, with made-up people and photos.
#   tools/nextcloud-server.sh [33|34|35]       starts it (docker or podman) and runs tests/nextcloud.rs
#   tools/nextcloud-server.sh up [33|34|35]    only starts it, and puts what the tests need into .testlib-nextcloud
#   tools/nextcloud-server.sh test             only runs the tests, once it's up
#   tools/nextcloud-server.sh stop             takes it away again, with all that's on it
# For Windows it runs on a Linux PC, and tools/windows/nextcloud-tests.ps1 does the tests.
# Nothing of yours is used: the tests have settings and a library of their own, and only take a server at 127.0.0.1.
set -eu
cd "$(dirname "$0")/.."
NAME=ddp-nextcloud PORT=8095 T=$PWD/.testlib-nextcloud
do=${1:-both}; case $do in up) shift ;; [0-9]*) do=both ;; esac
D=$(command -v podman || command -v docker) || { echo "This needs podman or docker" >&2; exit 1; }
if [ "${1:-}" = stop ]; then "$D" rm -f -v $NAME; exit; fi
occ() { "$D" exec -u www-data $NAME php occ "$@"; }
if [ "$do" != test ]; then
if ! "$D" inspect $NAME >/dev/null 2>&1; then
  "$D" run -d --name $NAME -p 127.0.0.1:$PORT:80 -e SQLITE_DATABASE=nextcloud -e NEXTCLOUD_ADMIN_USER=admin \
    -e NEXTCLOUD_ADMIN_PASSWORD=made-up-admin-1 -e NEXTCLOUD_TRUSTED_DOMAINS=127.0.0.1 "docker.io/library/nextcloud:${1:-34}-apache" >/dev/null
  echo "Waiting for the server…"
  n=0
  until curl -s --noproxy '*' http://127.0.0.1:$PORT/status.php | grep -q '"installed":true'; do
    n=$((n + 1)); [ $n -lt 180 ] || { echo "It didn't start" >&2; exit 1; }; sleep 1
  done
  occ config:system:set skeletondirectory --value= >/dev/null
  for who in josephine kate; do
    "$D" exec -u www-data -e OC_PASS=made-up-$who-1 $NAME php occ user:add --password-from-env $who
    # (somebody's very first two deletions at once can trip SQLite, and the server then keeps its lock on that photo:
    # so each has deleted something already)
    at=http://127.0.0.1:$PORT/remote.php/dav/files/$who/first.txt
    curl -sf --noproxy '*' -u $who:made-up-$who-1 -T Cargo.toml "$at"
    curl -sf --noproxy '*' -u $who:made-up-$who-1 -X DELETE "$at"
  done
fi
rm -rf "$T"; mkdir -p "$T/config/drivedeck/nextcloud/test"; chmod 700 "$T/config/drivedeck/nextcloud"
word=$("$D" exec -u www-data -e NC_PASS=made-up-josephine-1 $NAME php occ user:auth-tokens:add --password-from-env josephine | tail -1)
printf '{"server":"http://127.0.0.1:%s","login":"josephine","user":"josephine","name":"josephine","certificate":null,"password":"%s"}\n' \
  $PORT "$word" > "$T/config/drivedeck/nextcloud/test/account.json"
python3 - "$T" <<'P'
# a photo with a date in it, that nobody took
import sys
from PIL import Image
e = Image.Exif()
e.get_ifd(0x8769)[0x9003] = "2021:06:05 14:03:02"
Image.effect_noise((900, 600), 60).convert("RGB").save(sys.argv[1] + "/dated.jpg", exif=e)
P
ffmpeg -v error -y -f lavfi -i testsrc=s=1280x720:d=4 -pix_fmt yuv420p -movflags +faststart "$T/clip.mp4"
fi
[ "$do" != up ] || exit 0
export NO_PROXY='*' no_proxy='*' XDG_CONFIG_HOME="$T/config" DDP_DATED="$T/dated.jpg" DDP_CLIP="$T/clip.mp4" \
  DDP_OTHER=kate:made-up-kate-1 DDP_OCC="env -u XDG_DATA_HOME -u XDG_CONFIG_HOME $D exec -u www-data $NAME php occ"
# (podman keeps its containers under XDG_DATA_HOME: with a test's own it would find none)
# (each looks at a library of its own: one after the other, in processes of their own)
for t in all_of_it in_two_places on_a_drive_that_isnt_there others_and_trouble shared_twice changed_and_shared of_one_name what_it_cant_draw how_long; do
  XDG_DATA_HOME="$T/$t/data" XDG_CACHE_HOME="$T/$t/cache" cargo test -q --test nextcloud -- --ignored --nocapture $t
done
