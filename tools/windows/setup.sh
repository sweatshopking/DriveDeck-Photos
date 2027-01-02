#!/usr/bin/env bash
# Gets everything Photos is built with on Windows into one folder: nothing is installed on the system, PATH stays as it is, and
# no administrator is needed. Taking the folder away takes it all away. Run it in Git Bash; again whenever something is missing.
#   tools/windows/setup.sh        into ../DriveDeck-tools, or into $DDP_TOOLS   (about 400 MB to download)
set -euo pipefail
. "$(dirname "$0")/env.sh"
RUST=1.101.0
LLVM=llvm-mingw-20261215-ucrt-x86_64 LLVM_SUM=3a8a99a53ba23f48e8f9c41214e3170a97aeb1b0b7d9dd2eb4e2c514669a2797
DENY=cargo-deny-0.22.3-x86_64-pc-windows-msvc DENY_SUM=244ce1116e926a0c16dec32fffcaac92f6580c14768c8609c3be6861291d724c
mkdir -p "$DDP_TOOLS/downloads"; cd "$DDP_TOOLS/downloads"
get() { # address, sum: fetched only when it isn't here yet, and never used when it isn't what it should be
  local f; f=$(basename "$1")
  [ -f "$f" ] || curl -fL --progress-bar -o "$f.part" "$1"
  [ ! -f "$f.part" ] || mv "$f.part" "$f"
  echo "$2  $f" | sha256sum -c || { echo "take $DDP_TOOLS/downloads/$f away and try again" >&2; exit 1; }
}
unpack() { mkdir -p "$DDP_TOOLS/$2"; /c/Windows/System32/tar.exe -xf "$1" -C "$(cygpath -w "$DDP_TOOLS/$2")" --strip-components=1; }

# the compiler for C, and the linker: free, and what it makes needs no runtime of Microsoft's
if [ ! -x "$DDP_TOOLS/llvm-mingw/bin/clang.exe" ]; then
  get "https://github.com/mstorsjo/llvm-mingw/releases/download/20261215/$LLVM.zip" $LLVM_SUM; unpack $LLVM.zip llvm-mingw
fi
# builds libjpeg-turbo, which turns JPEGs
if [ ! -x "$DDP_TOOLS/cmake/bin/cmake.exe" ]; then
  CMAKE=cmake-4.4.2-windows-x86_64.zip
  get "https://github.com/Kitware/CMake/releases/download/v4.4.2/$CMAKE" e8139d85b3813bc38833142ae1940472e9a587e9b5d2718ac1804c60f4e57a64; unpack $CMAKE cmake
fi
# looks at the licences
if [ ! -x "$DDP_TOOLS/cargo-deny/cargo-deny.exe" ]; then
  get "https://github.com/EmbarkStudios/cargo-deny/releases/download/0.22.3/$DENY.tar.gz" $DENY_SUM; unpack $DENY.tar.gz cargo-deny
fi
# makes the installer (its own page has no fixed address without a detour: the sum says whether it's the right one)
if [ ! -x "$DDP_TOOLS/nsis/makensis.exe" ]; then
  [ -f nsis-3.13.zip ] || curl -fL --progress-bar -o nsis-3.13.zip https://sourceforge.net/projects/nsis/files/NSIS%203/3.13/nsis-3.13.zip/download
  get nsis-3.13.zip ba63dffc4410ee89193e1cb5a41989991bd77c61068da17e3156d136b7b0b3d8; unpack nsis-3.13.zip nsis
fi
# Rust, for this kind of Windows program; and what `linux-check.sh` needs
if [ ! -x "$DDP_TOOLS/cargo/bin/cargo.exe" ]; then
  at=https://static.rust-lang.org/rustup/dist/x86_64-pc-windows-msvc/rustup-init.exe
  get $at "$(curl -fsSL $at.sha256 | cut -c1-64)"
  ./rustup-init.exe -y --no-modify-path --profile minimal --default-host x86_64-pc-windows-gnullvm --default-toolchain $RUST -c rustfmt -c clippy
fi
rustup target add x86_64-unknown-linux-gnu
if [ ! -x "$DDP_TOOLS/stub/stub.exe" ]; then
  mkdir -p "$DDP_TOOLS/stub"; rustc -O -o "$(cygpath -w "$DDP_TOOLS/stub/stub.exe")" "$(cygpath -w "$DDP_ROOT/tools/windows/linux-stub.rs")"
fi
cd "$DDP_ROOT"; cargo fetch --locked
echo; rustc --version; clang --version | head -1; cargo deny --version; echo "All there, in $DDP_TOOLS. Next: tools/windows/test.sh"
