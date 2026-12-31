#!/usr/bin/env bash
# Format, all tests and lint on Linux, with settings, library and cache in a sandbox: nothing of yours is used.
#   tools/linux/test.sh            all of it
#   tools/linux/test.sh <name>     only the tests with that in their name
# (With what tools/linux/setup.sh got, or else with what's installed.)
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
if [ -x "${DDP_TOOLS:-/var/tmp/ddp-linux-test}/cargo/bin/cargo" ]; then . "$HERE/env.sh"; fi
cd "$HERE/../.."
B=$(mktemp -d); trap 'rm -rf "$B"' EXIT; mkdir "$B"/{config,data,cache}
export XDG_CONFIG_HOME="$B/config" XDG_DATA_HOME="$B/data" XDG_CACHE_HOME="$B/cache"
if [ $# -gt 0 ]; then cargo test --locked "$@"; exit; fi
cargo fmt --all --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
