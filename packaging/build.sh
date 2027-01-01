#!/usr/bin/env bash
# Builds release packages. Run inside the matching build environment:
#
#   packaging/build.sh deb-appimage   on Ubuntu 22.04  -> dist/*.deb, dist/*.AppImage
#   packaging/build.sh rpm            on Fedora 41     -> dist/*.rpm
#
# Packages are built for the machine it runs on: x86_64 (amd64) or aarch64 (arm64).
#
# packaging/build-in-containers.sh runs both with podman or docker.
set -euo pipefail

# A custom tag also requires its trusted LINUXDEPLOY_SHA256 in the build environment.
LINUXDEPLOY_TAG="${LINUXDEPLOY_TAG:-1-alpha-20251107-1}"
APP=drivedeck-photos
APPSTREAM_ID=io.github.sweatshopking.DriveDeckPhotos

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORK="${CARGO_TARGET_DIR:-$ROOT/target}/package-work"
DIST="$ROOT/dist"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)"
TARGET="${CARGO_TARGET_DIR:-$ROOT/target}"
BIN="$TARGET/release/$APP"
ARCH="$(uname -m)" # x86_64 or aarch64: the names linuxdeploy, AppImage and rpm use
case "$ARCH" in
    x86_64) DEB_ARCH=amd64 ;;
    aarch64) DEB_ARCH=arm64 ;;
    *) echo "error: unsupported architecture $ARCH" >&2; exit 1 ;;
esac
mkdir -p "$WORK" "$DIST"

log() { printf '\n==> %s\n' "$*"; }

install_deps_ubuntu() {
    log "Installing build dependencies (apt)"
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq
    apt-get install -y -qq --no-install-recommends \
        ca-certificates curl git make cmake gcc g++ pkg-config file dpkg-dev \
        xz-utils libdbus-1-dev \
        libfontconfig1-dev libfreetype-dev libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev \
        libx11-dev libxcursor-dev libxrandr-dev libxi-dev libgl1-mesa-dev libegl1-mesa-dev \
        libheif-dev libmpv-dev libraw-dev \
        desktop-file-utils appstream >/dev/null
}

install_deps_fedora() {
    log "Installing build dependencies (dnf)"
    dnf install -y -q \
        ca-certificates curl git make cmake gcc gcc-c++ pkgconf-pkg-config file rpm-build \
        xz dbus-devel \
        fontconfig-devel freetype-devel libxkbcommon-devel libxkbcommon-x11-devel wayland-devel \
        libX11-devel libXcursor-devel libXrandr-devel libXi-devel mesa-libGL-devel mesa-libEGL-devel \
        desktop-file-utils >/dev/null
}

install_rust() {
    if ! command -v cargo >/dev/null; then
        log "Installing Rust"
        curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal >/dev/null
    fi
    # shellcheck disable=SC1091
    source "${CARGO_HOME:-$HOME/.cargo}/env"
}

build_app() {
    log "Building $APP $VERSION"
    cargo build --release --locked
}

# Lays out the installed file tree shared by the .deb and .rpm.
stage_tree() {
    local dest="$1"
    rm -rf "$dest"
    install -Dm755 "$BIN" "$dest/usr/bin/$APP"
    install -Dm644 "$ROOT/packaging/$APP.desktop" "$dest/usr/share/applications/$APP.desktop"
    install -Dm644 "$ROOT/packaging/$APPSTREAM_ID.metainfo.xml" "$dest/usr/share/metainfo/$APPSTREAM_ID.metainfo.xml"
    install -Dm644 "$ROOT/assets/$APP.svg" "$dest/usr/share/icons/hicolor/scalable/apps/$APPSTREAM_ID.svg"
    install -Dm644 "$ROOT/assets/$APP.png" "$dest/usr/share/icons/hicolor/256x256/apps/$APPSTREAM_ID.png"
    # "Open in Photos" in Dolphin's menu (it only starts what's marked as runnable)
    install -Dm755 "$ROOT/packaging/$APP-servicemenu.desktop" "$dest/usr/share/kio/servicemenus/$APP.desktop"
    install -Dm644 "$ROOT/LICENSE" "$dest/usr/share/licenses/$APP/LICENSE"
    install -Dm644 -t "$dest/usr/share/licenses/$APP" "$ROOT"/packaging/licences/*
    install -Dm644 "$ROOT/packaging/THIRD-PARTY.md" "$dest/usr/share/doc/$APP/THIRD-PARTY.md"
}

build_deb() {
    log "Packaging .deb"
    local stage="$WORK/deb"
    stage_tree "$stage"
    mkdir -p "$stage/DEBIAN" "$WORK/debian"
    # dpkg-shlibdeps needs a debian/control to exist; it only reads the package name from it
    printf 'Source: %s\n\nPackage: %s\nArchitecture: %s\n' "$APP" "$APP" "$DEB_ARCH" >"$WORK/debian/control"
    local linked
    linked="$(cd "$WORK" && dpkg-shlibdeps -O "$stage/usr/bin/$APP" 2>/dev/null | sed 's/^shlibs:Depends=//')"
    # libraries the window opens at runtime (dlopen), which shlibdeps can't see
    local runtime="libxkbcommon0, libxkbcommon-x11-0, libegl1, libwayland-client0, libwayland-egl1, libx11-6, libxcursor1, libxrandr2, libxi6, libheif1, xdg-utils"
    cat >"$stage/DEBIAN/control" <<EOF
Package: $APP
Version: $VERSION
Section: graphics
Priority: optional
Architecture: $DEB_ARCH
Maintainer: sweatshopking <336541686+sweatshopking@users.noreply.github.com>
Depends: $linked, $runtime, libmpv2 | libmpv1, libheif-plugin-libde265 | libheif1 (<< 1.17), libraw23t64 | libraw24 | libraw23 | libraw20
Recommends: xdg-desktop-portal
Homepage: https://github.com/sweatshopking/DriveDeck-Photos
Description: DriveDeck Photos: see, find and edit the photos you keep in the cloud
 A photo library, viewer and editor for the photos and videos you keep in the
 cloud and on your computer. Works with OneDrive, your own Nextcloud, and any
 folder you add.
EOF
    dpkg-deb --root-owner-group --build "$stage" "$DIST/${APP}_${VERSION}_${DEB_ARCH}.deb" >/dev/null
    dpkg-deb --info "$DIST/${APP}_${VERSION}_${DEB_ARCH}.deb" | sed -n '/Depends/p'
}

# Lists the distribution packages (and exact versions) that the libraries copied into an AppImage
# came from, so anyone can get the matching source, as their (L)GPL licenses ask.
bundled_sources() {
    local appdir="$1" lib pkg distro
    # read only the name: sourcing os-release would overwrite our own VERSION
    distro="$(. /etc/os-release && echo "$PRETTY_NAME")"
    echo "Libraries copied unmodified from $distro into this AppImage."
    echo "Their copyright and license files are in usr/share/doc/<package>/ inside the AppImage."
    echo "Source for each is available from https://launchpad.net/ubuntu/+source/<source>/<version>"
    echo "or with: apt-get source <source>=<version>"
    echo
    echo "source version"
    for lib in "$appdir"/usr/lib/*.so*; do
        pkg="$(dpkg -S "*/$(basename "$lib")" 2>/dev/null | head -1 | cut -d: -f1)" || true
        [ -n "$pkg" ] && dpkg-query -W -f='${source:Package} ${source:Version}\n' "$pkg"  || true
    done | sort -u
}

build_appimage() {
    log "Packaging AppImage"
    local appdir="$WORK/AppDir"
    rm -rf "$appdir"
    install -Dm644 "$ROOT/packaging/$APPSTREAM_ID.metainfo.xml" "$appdir/usr/share/metainfo/$APPSTREAM_ID.metainfo.xml"
    install -Dm644 "$ROOT/LICENSE" "$appdir/usr/share/licenses/$APP/LICENSE"
    install -Dm644 -t "$appdir/usr/share/licenses/$APP" "$ROOT"/packaging/licences/*
    install -Dm644 "$ROOT/packaging/THIRD-PARTY.md" "$appdir/usr/share/doc/$APP/THIRD-PARTY.md"
    local expected_sha256
    if [ "$LINUXDEPLOY_TAG" = "1-alpha-20251107-1" ]; then
        case "$ARCH" in
            x86_64) expected_sha256="c20cd71e3a4e3b80c3483cef793cda3f4e990aca14014d23c544ca3ce1270b4d" ;;
            aarch64) expected_sha256="620095110d693282b8ebeb244a95b5e911cf8f65f76c88b4b47d16ae6346fcff" ;;
            *) echo "error: no pinned linuxdeploy checksum for $ARCH" >&2; return 1 ;;
        esac
    else
        expected_sha256="${LINUXDEPLOY_SHA256:-}"
    fi
    if [[ ! "$expected_sha256" =~ ^[[:xdigit:]]{64}$ ]]; then
        echo "error: set LINUXDEPLOY_SHA256 to the trusted SHA-256 for linuxdeploy $LINUXDEPLOY_TAG" >&2
        return 1
    fi
    expected_sha256="${expected_sha256,,}"
    local ld="$WORK/linuxdeploy-$ARCH-$expected_sha256.AppImage"
    if [ ! -f "$ld" ]; then
        local download
        download="$(mktemp "$WORK/linuxdeploy-$ARCH.XXXXXX")"
        if ! curl -fsSL -o "$download" "https://github.com/linuxdeploy/linuxdeploy/releases/download/$LINUXDEPLOY_TAG/linuxdeploy-$ARCH.AppImage"; then
            rm -f "$download"
            echo "error: failed to download linuxdeploy for $ARCH" >&2
            return 1
        fi
        local downloaded_sha256
        downloaded_sha256="$(sha256sum "$download" | cut -d ' ' -f1)"
        if [ "$downloaded_sha256" != "$expected_sha256" ]; then
            rm -f "$download"
            echo "error: linuxdeploy checksum mismatch for $ARCH (expected $expected_sha256, got $downloaded_sha256)" >&2
            return 1
        fi
        chmod +x "$download"
        mv "$download" "$ld"
    fi
    local actual_sha256
    actual_sha256="$(sha256sum "$ld" | cut -d ' ' -f1)"
    if [ "$actual_sha256" != "$expected_sha256" ]; then
        echo "error: cached linuxdeploy checksum mismatch for $ARCH (expected $expected_sha256, got $actual_sha256)" >&2
        return 1
    fi
    chmod +x "$ld"
    # containers have no FUSE, so let the tool unpack itself
    export APPIMAGE_EXTRACT_AND_RUN=1
    # The window opens these with dlopen, so linuxdeploy can't find them by itself; bundle them
    # (with libxcb-xkb, which linuxdeploy pulls in), as not every system has libxkbcommon-x11.
    local multiarch
    multiarch="$(dpkg-architecture -qDEB_HOST_MULTIARCH)"
    local dlopened=(--library "/usr/lib/$multiarch/libxkbcommon.so.0" --library "/usr/lib/$multiarch/libxkbcommon-x11.so.0")
    # (HEIC photos and videos: Photos looks for these when one is opened)
    dlopened+=(--library "/usr/lib/$multiarch/libheif.so.1")
    # (develops RAW photos that hold only a small picture)
    dlopened+=(--library "/usr/lib/$multiarch/libraw_r.so.20")
    # (mpv's library needs these, and not every desktop has them)
    dlopened+=(--library "/usr/lib/$multiarch/libjack.so.0" --library "/usr/lib/$multiarch/libusb-1.0.so.0")
    dlopened+=(--library "/usr/lib/$multiarch/libcom_err.so.2" --library "/usr/lib/$multiarch/libgpg-error.so.0")
    dlopened+=(--library "$(ls /usr/lib/"$multiarch"/libmpv.so.[12] | head -1)")
    (
        cd "$WORK"
        LDAI_OUTPUT="$DIST/DriveDeck-Photos-${VERSION}-${ARCH}.AppImage" \
            "$ld" --appdir "$appdir" \
            --executable "$BIN" "${dlopened[@]}" \
            --desktop-file "$ROOT/packaging/$APP.desktop" \
            --icon-file "$ROOT/assets/$APP.svg" --icon-filename "$APPSTREAM_ID" >"$WORK/linuxdeploy.log" 2>&1 || { tail -40 "$WORK/linuxdeploy.log"; exit 1; }
        bundled_sources "$appdir" >"$appdir/usr/share/licenses/$APP/BUNDLED-LIBRARIES.txt"
        LDAI_OUTPUT="$DIST/DriveDeck-Photos-${VERSION}-${ARCH}.AppImage" \
            "$ld" --appdir "$appdir" --output appimage >>"$WORK/linuxdeploy.log" 2>&1 || { tail -40 "$WORK/linuxdeploy.log"; exit 1; }
    )
    ls -la "$DIST"/*-"$ARCH".AppImage
}

build_rpm() {
    log "Packaging .rpm"
    local stage="$WORK/rpm-root"
    stage_tree "$stage"
    local top="$WORK/rpmbuild"
    rm -rf "$top"
    mkdir -p "$top"/{BUILD,RPMS,SOURCES,SPECS,SRPMS}
    sed -e "s/@VERSION@/$VERSION/" "$ROOT/packaging/$APP.spec.in" >"$top/SPECS/$APP.spec"
    rpmbuild -bb --quiet \
        --define "_topdir $top" \
        --define "stage $stage" \
        "$top/SPECS/$APP.spec"
    cp "$top"/RPMS/"$ARCH"/*.rpm "$DIST/"
    rpm -qp --requires "$DIST"/*."$ARCH".rpm | grep -v '^rpmlib' | tr '\n' ' '
    echo
}

case "${1:-}" in
    deb-appimage)
        [ "${SKIP_DEPS:-}" = 1 ] || install_deps_ubuntu
        install_rust
        build_app
        build_deb
        build_appimage
        ;;
    rpm)
        [ "${SKIP_DEPS:-}" = 1 ] || install_deps_fedora
        install_rust
        build_app
        build_rpm
        ;;
    *)
        echo "usage: $0 deb-appimage|rpm" >&2
        exit 2
        ;;
esac
log "Done: $(ls "$DIST")"
