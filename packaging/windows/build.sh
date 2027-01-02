#!/usr/bin/env bash
# Makes what people install on Windows, in a Git Bash on Windows (AGENTS.md says how to set that up):
#   packaging/windows/build.sh            -> dist/DriveDeck-Photos-<version>-x86_64-setup.exe, dist/windows-libs-sources.tar
#   packaging/windows/build.sh aarch64    -> the same for PCs with an ARM processor; this PC can be any
# The libraries for HEIC, videos and RAW come from packaging/windows-libs, which is built on Linux: put its `out-<arch>` into
# ../DriveDeck-tools/windows-libs-<arch>. It takes NSIS from ../DriveDeck-tools/nsis (tools/windows/setup.sh gets it).
set -euo pipefail
cd "$(dirname "$0")/../.."; . tools/windows/env.sh
ARCH=${1:-x86_64}; case $ARCH in x86_64|aarch64) ;; *) echo "x86_64 or aarch64" >&2; exit 2 ;; esac
LIBS=${DDP_WINDOWS_LIBS:-$DDP_TOOLS/windows-libs-$ARCH} NSIS=${DDP_NSIS:-$DDP_TOOLS/nsis}
VERSION=$(sed -n 's/^version = "\([^"]*\)".*/\1/p' Cargo.toml | head -1) T=$ARCH-pc-windows-gnullvm
STAGE=target/package-windows-$ARCH OUT=dist/DriveDeck-Photos-$VERSION-$ARCH-setup.exe
[ -f "$LIBS/lib/BUNDLED-LIBRARIES.txt" ] && [ -f "$LIBS/sources.tar" ] || { echo "The libraries aren't in $LIBS" >&2; exit 1; }
if grep -qE 'enable-(nonfree|gpl)' "$LIBS/lib/BUNDLED-LIBRARIES.txt"; then echo "FFmpeg was built with something that isn't wanted" >&2; exit 1; fi

echo "==> Photos"
cargo build --release --locked --target $T
echo "==> What goes along"
rm -rf "${STAGE:?}"; mkdir -p "$STAGE/lib" "$STAGE/licences" dist
cp "target/$T/release/drivedeck-photos.exe" "$STAGE/"; cp "$LIBS"/lib/* "$STAGE/lib/"; cp "$LIBS"/licences/* "$STAGE/licences/"
cp packaging/licences/* "$STAGE/licences/"; cp LICENSE "$STAGE/LICENSE.txt"; cp packaging/THIRD-PARTY.md "$STAGE/"
cargo tree --locked --target $T -e normal --prefix none | sed 's/ (.*//' | sort -u > target/package-windows-used-$ARCH.txt
cargo metadata --format-version 1 --locked --filter-platform $T | perl packaging/windows/licences.pl target/package-windows-used-$ARCH.txt > "$STAGE/licences/RUST-LIBRARIES.txt"
[ "$(grep -c '^=====' "$STAGE/licences/RUST-LIBRARIES.txt")" -gt 100 ] || { echo "The list of licences isn't right" >&2; exit 1; }

echo "==> Nothing of Microsoft's is in it, or missing"
for f in "$STAGE"/*.exe "$STAGE"/lib/*.dll; do
  for d in $(llvm-objdump -p "$f" | awk '/DLL Name/{print tolower($3)}'); do
    case $d in vcruntime*|msvcp*|msvcr[0-9]*|concrt*|libc++*|libunwind*|libgcc*|libstdc*|libwinpthread*) echo "$f asks for $d" >&2; exit 1 ;; esac
    # (what belongs to Windows is there on this one)
    [ -f "$STAGE/lib/$d" ] || [[ $d == api-ms-win-* ]] || [ -f "$(cygpath -u "$SYSTEMROOT")/System32/$d" ] || { echo "$f asks for $d, which isn't there" >&2; exit 1; }
  done
done
if find "$STAGE" -iname 'vcruntime*' -o -iname 'msvcp*' -o -iname 'ucrtbase*' | grep .; then echo "That may not be shipped" >&2; exit 1; fi
# (one for ARM only runs there: smoke-test.ps1 asks it)
if [ "$ARCH" = x86_64 ]; then
  env -u DDP_LIBS "$STAGE/drivedeck-photos.exe" --check | tee target/package-windows-check.txt
  # (HEIC needs a part of Windows' own besides, which a PC may not have and which doesn't come along)
  [ "$(grep -cE ': (yes|not yet, Windows lacks its HEVC Video Extensions)' target/package-windows-check.txt)" = 4 ] || { echo "Something it needs isn't there" >&2; exit 1; }
fi

echo "==> The installer"
# (the names of all that it installs: installer.nsi deletes only those. The folders in there are the two that it knows)
LIST=$(cd "$STAGE" && { find . -type f | sed 's|^\./||'; echo uninstall.exe; } | LC_ALL=C sort | tr / '\\')
if grep -vE '^((lib|licences)\\)?[A-Za-z0-9._+-]+$' <<< "$LIST"; then echo "installer.nsi can't take that away again" >&2; exit 1; fi
echo "$LIST" > "$STAGE/drivedeck-photos-files.txt"
# (every kind that Photos shows, from its own list; not those that are mostly program code)
sed -n '/_SUFFIXES: .*= \[\|_SUFFIXES: .*= &\[/,/\];/p' src/engine/file_types.rs | grep -oE '"[a-z0-9]+"' | tr -d '"' | grep -vxE 'ts|mod|tod' | sort -u | sed 's/.*/!insertmacro KIND "&"/' > target/kinds.nsh
[ "$(wc -l < target/kinds.nsh)" -gt 50 ] || { echo "The list of kinds isn't right" >&2; exit 1; }
rm -f "$OUT"
"$NSIS/makensis.exe" -V2 -INPUTCHARSET UTF8 -NOCD "-XSetDatablockOptimize on" "-DVERSION=$VERSION" "-DARCH=$ARCH" "-DSTAGE=$(cygpath -w "$PWD/$STAGE")" "-DOUT=$(cygpath -w "$PWD/$OUT")" "-DKINDS=$(cygpath -w "$PWD/target/kinds.nsh")" \
  "-DICON=$(cygpath -w "$PWD/packaging/windows/drivedeck-photos.ico")" packaging/windows/installer.nsi
cp "$LIBS/sources.tar" dist/windows-libs-sources.tar
(cd dist && sha256sum "$(basename "$OUT")" windows-libs-sources.tar); ls -l "$OUT" | awk '{printf "%.0f MB\n", $5/1048576}'
