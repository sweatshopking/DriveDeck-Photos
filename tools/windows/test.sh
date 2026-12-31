#!/usr/bin/env bash
# Format, licences, lint and all tests on Windows, as CI does it. Settings, library and cache are in a sandbox: nothing of yours is
# used. (But for the Recycle Bin: the tests put files of their own in it, and take them out again. After a run that failed, see
# tools/windows/tests-in-bin.ps1.)
#   tools/windows/test.sh            all of it
#   tools/windows/test.sh <name>     only the tests with that in their name
set -euo pipefail
. "$(dirname "$0")/env.sh"; cd "$DDP_ROOT"
B="$DDP_TOOLS/box-test"; mkdir -p "$B"/{config,data,cache}
XDG_CONFIG_HOME=$(cygpath -w "$B/config") XDG_DATA_HOME=$(cygpath -w "$B/data") XDG_CACHE_HOME=$(cygpath -w "$B/cache")
export XDG_CONFIG_HOME XDG_DATA_HOME XDG_CACHE_HOME
# (the libraries for HEIC, videos and RAW, when they're there: packaging/windows-libs)
if [ -d "$DDP_TOOLS/windows-libs-x86_64/lib" ]; then
  DDP_LIBS=$(cygpath -w "$DDP_TOOLS/windows-libs-x86_64/lib"); export DDP_LIBS PATH="$DDP_TOOLS/windows-libs-x86_64/test:$PATH"
fi
if [ $# -gt 0 ]; then exec cargo test --locked "$@"; fi
cargo fmt --all --check
cargo deny --locked --all-features check licenses sources
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
