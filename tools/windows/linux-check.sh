#!/usr/bin/env bash
# Whether the Linux side still compiles, from Windows: all of its Rust code is checked and linted, tests too, but nothing can be run.
# (It finds what a change here broke there. The tests themselves have to be run on Linux: tools/linux/test.sh.)
set -euo pipefail
. "$(dirname "$0")/env.sh"; cd "$DDP_ROOT"
S=$(cygpath -w "$DDP_TOOLS/stub/stub.exe")
export CC_x86_64_unknown_linux_gnu="$S" CXX_x86_64_unknown_linux_gnu="$S" AR_x86_64_unknown_linux_gnu="$S" PKG_CONFIG="$S" PKG_CONFIG_ALLOW_CROSS=1
exec cargo clippy --locked --tests --target x86_64-unknown-linux-gnu "$@" -- -D warnings
