#!/usr/bin/env bash
# Builds the packages locally using podman (or docker).
#   packaging/build-in-containers.sh            # everything
#   packaging/build-in-containers.sh rpm        # just one target
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# (the part shared with DriveDeck, from its own checkout beside this one until it is released)
CORE="$(cd "$ROOT/../drivedeck-photos" && pwd)"
ENGINE="$(command -v podman || command -v docker)"
targets=("${@:-deb-appimage rpm}")
for t in ${targets[*]}; do
    case "$t" in
        deb-appimage) image=docker.io/library/ubuntu:22.04 ;;
        rpm) image=registry.fedoraproject.org/fedora:41 ;;
        *) echo "unknown target $t" >&2; exit 2 ;;
    esac
    echo "==> $t in $image"
    "$ENGINE" run --rm -v "$ROOT:/src/photos" -v "$CORE:/src/drivedeck-photos:ro" -w /src/photos \
        -e CARGO_TARGET_DIR="/src/photos/target/container-$t" \
        -e CARGO_HOME=/src/photos/target/container-cargo-home \
        ${CARGO_BUILD_JOBS:+-e CARGO_BUILD_JOBS="$CARGO_BUILD_JOBS"} \
        "$image" bash -c "packaging/build.sh $t"
done
ls -la "$ROOT/dist"
