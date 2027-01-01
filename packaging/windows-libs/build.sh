#!/usr/bin/env bash
# Builds the libraries that come with Photos on Windows, from their own sources, on a Linux PC: libheif with libde265 and dav1d
# (HEIC, AVIF), mpv's library with FFmpeg (videos), and LibRaw (RAW). What's made has only what Photos uses, needs no DLL but Windows'
# own, and comes with the exact sources, as the licences ask (docs/port-plan.md, "Licence rules").
#
#   packaging/windows-libs/build.sh [folder]                    default: /var/tmp/ddp-windows-libs; about 200 MB to download, 3 GB while building
#   ARCH=aarch64 packaging/windows-libs/build.sh [folder]       the same for PCs with an ARM processor (else it's x86_64)
#
# In <folder>/out-<arch>: lib/*.dll and lib/BUNDLED-LIBRARIES.txt go beside the program, licences/ into the package, sources.tar beside the
# release. test/ffmpeg.exe is only for the tests, and is never shipped.
#
# Needs: bash, curl, git, make, perl, patch, pkg-config, xz, python3 with venv, and nasm (3 or newer).
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
W=${1:-/var/tmp/ddp-windows-libs}; mkdir -p "$W"; W=$(cd "$W" && pwd); J=${JOBS:-$(nproc)}
A=${ARCH:-x86_64}; case $A in x86_64|aarch64) ;; *) echo "ARCH is x86_64 or aarch64" >&2; exit 1 ;; esac
DL=$W/dl SRC=$W/src B=$W/build-$A P=$W/prefix-$A OUT=$W/out-$A LOG=$W/log-$A
mkdir -p "$DL" "$SRC" "$B" "$P" "$OUT" "$LOG"
T=$A-w64-mingw32

# ---- what it's made from: name, version, address, SHA-256
SOURCES="
libde265 1.1.3 https://github.com/strukturag/libde265/releases/download/v1.1.3/libde265-1.1.3.tar.gz 554228bd17788c99a7e63b37ab5634722190e6e2bf60c1dcb01cef328e133905
libheif 1.23.7 https://github.com/strukturag/libheif/releases/download/v1.23.7/libheif-1.23.7.tar.gz f7483e818503ea6224c8863e4a56ac02c7089021a98472c811c12aa19faf2475
dav1d 1.6.0 https://download.videolan.org/pub/videolan/dav1d/1.6.0/dav1d-1.6.0.tar.xz bf6e056c1260cd0de03bacc41a49c738809750c7c3544ec2629070dc512562b7
LibRaw 0.22.3 https://www.libraw.org/data/LibRaw-0.22.3.tar.gz 789f3c33466210a1a0907f747a97c715d21bbf4af712f257fcbbd90111b227e4
zlib 1.4 https://github.com/madler/zlib/releases/download/v1.4/zlib-1.4.tar.xz 4f11c512053d7bab8d9e9b89bde3575add3e4c50a383b42ef6cb837035fc5a7c
ffmpeg 9.1 https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz 1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433
freetype 2.15.0 https://download.savannah.gnu.org/releases/freetype/freetype-2.15.0.tar.xz 93cd47eb719c325107f2d3cf087d06299e944c3b48a40b55537302304dea1dd5
fribidi 1.0.18 https://github.com/fribidi/fribidi/releases/download/v1.0.18/fribidi-1.0.18.tar.xz 1de5e8073d035388b71d0b2d452b1da1f8caeea8a7702997b401fe1b6250727f
harfbuzz 15.2.0 https://github.com/harfbuzz/harfbuzz/releases/download/15.2.0/harfbuzz-15.2.0.tar.xz e2ec49090744383cdbe7df808c1cedaafba06a97be8dc4211fe546ba585f12cb
libass 0.17.5 https://github.com/libass/libass/releases/download/0.17.5/libass-0.17.5.tar.xz 2dca25c0e0c837ddf00b52011b3f82cac1e4ddd3ad018227806b0c2288864acc
mpv 0.42.0 https://github.com/mpv-player/mpv/archive/refs/tags/v0.42.0.tar.gz bcfebbfa2b65a6d88dc97ea18117831072373e38b5785a2afb874ed4df5070dd
"
# (its releases lack the parts it brings along: taken from Git, at this very commit, which names those of its parts)
PLACEBO=7.387.0 PLACEBO_AT=275f7dea27924cdd34ab2e6c20e448b6bc4fab65
# What LibRaw's makers put right after 0.22.3, which is in no release yet: writing and reading past the end of its memory with a made-up
# Canon (1 to 3: CVE-2026-150694) or Sony file (4: CVE-2026-135167). Theirs as they are, in this order; each name ends with its commit at
# https://github.com/LibRaw/LibRaw. They go once a release has them.
LIBRAW_FIXES="
LibRaw-1-86c4d21.patch 95afaf71db3d9daf8126a214001fa4e14c89fd3404d50a248c85aadb2d80e740
LibRaw-2-42f89c1.patch b595f7572fef9780c920213af533aeee465b3186262bc37e6fc9e64f30a2b976
LibRaw-3-1e5818f.patch e68b57262c163d1ace623efe48eed96b602ae9989bbcaea277784aa3d5edf71f
LibRaw-4-d270dbf.patch 11754abd91b3e5b3d95d2be68077bc59886cb7a02d5fe0ef9f78f6bbdefa924b
"
LLVM=20261215 LLVM_SUM=7f4e94c4c3a22644d55d161c15c3c0cb4aae2373a83af87e460bb8c0af7058be

say() { printf '\n==> %s\n' "$*"; }
get() { [ -f "$DL/$2" ] || { curl -fsSL -o "$DL/$2.part" "$1"; mv "$DL/$2.part" "$DL/$2"; }; echo "$3  $DL/$2" | sha256sum -c --quiet; }
# an empty folder of that name in the build folder, and never anywhere else
fresh() { rm -rf "${B:?}/${1:?}"; mkdir "$B/$1"; }
# runs a step once, with what it says in a file: only shown when it goes wrong
step() {
  local n=$1; shift
  if [ -f "$B/$n.done" ]; then return; fi
  say "$n"
  # (not "|| …" behind it: then the shell would go on after an error inside)
  local ok=0; set +e; (set -e; "$@") > "$LOG/$n.txt" 2>&1; ok=$?; set -e
  if [ $ok != 0 ]; then tail -40 "$LOG/$n.txt"; echo "went wrong: $LOG/$n.txt" >&2; exit 1; fi
  touch "$B/$n.done"
}

say "Sources"
while read -r name version address sum; do
  [ -n "$name" ] || continue
  f=$name-$version.tar.${address##*.tar.}; get "$address" "$f" "$sum"
  [ -d "$SRC/$name" ] || { mkdir -p "$SRC/$name.part"; tar -xf "$DL/$f" -C "$SRC/$name.part" --strip-components=1; mv "$SRC/$name.part" "$SRC/$name"; }
done <<<"$SOURCES"
if [ ! -d "$SRC/libplacebo" ]; then
  git clone -q --depth 1 -b "v$PLACEBO" https://github.com/haasn/libplacebo "$SRC/libplacebo.part" 2>/dev/null
  git -C "$SRC/libplacebo.part" submodule -q update --init --depth 1 3rdparty/fast_float 3rdparty/jinja 3rdparty/markupsafe 3rdparty/Vulkan-Headers
  mv "$SRC/libplacebo.part" "$SRC/libplacebo"
fi
[ "$(git -C "$SRC/libplacebo" rev-parse HEAD)" = $PLACEBO_AT ] || { echo "libplacebo isn't what it should be" >&2; exit 1; }

say "Tools"
get "https://github.com/mstorsjo/llvm-mingw/releases/download/$LLVM/llvm-mingw-$LLVM-ucrt-ubuntu-22.04-x86_64.tar.xz" llvm-mingw.tar.xz $LLVM_SUM
[ -d "$W/llvm" ] || { mkdir -p "$W/llvm.part"; tar -xf "$DL/llvm-mingw.tar.xz" -C "$W/llvm.part" --strip-components=1; mv "$W/llvm.part" "$W/llvm"; }
[ -x "$W/py/bin/meson" ] || { python3 -m venv "$W/py"; "$W/py/bin/pip" install -q meson==1.13.1 ninja==1.13.2 cmake==4.5.2 jinja2==3.1.6 markupsafe==3.0.4; }
export PATH="$W/llvm/bin:$W/py/bin:$W/nasm/usr/bin:$PATH"
[ $A != x86_64 ] || nasm -v | grep -qE 'version (3|[4-9])' || { echo "nasm 3 or newer is needed" >&2; exit 1; }
# (only what's built here is found, never a library of this PC)
SYSTEM_PKG_CONFIG=$(command -v pkg-config)
cat > "$W/pkg-config-$A" <<X
#!/bin/sh
export PKG_CONFIG_LIBDIR=$P/lib/pkgconfig PKG_CONFIG_PATH=
exec $SYSTEM_PKG_CONFIG --static "\$@"
X
chmod +x "$W/pkg-config-$A"; export PKG_CONFIG="$W/pkg-config-$A"
C="-O2 -fstack-protector-strong -ffile-prefix-map=$W=."
L="-static -Wl,--dynamicbase,--nxcompat,--high-entropy-va"
quoted() { printf "'%s', " "$@"; }
# shellcheck disable=SC2086
cat > "$W/cross-$A.txt" <<X
[binaries]
c = '$T-clang'
cpp = '$T-clang++'
ar = 'llvm-ar'
strip = 'llvm-strip'
windres = '$T-windres'
nasm = 'nasm'
pkg-config = '$W/pkg-config-$A'
[host_machine]
system = 'windows'
cpu_family = '$A'
cpu = '$A'
endian = 'little'
[built-in options]
c_args = [$(quoted $C -I$P/include)]
cpp_args = [$(quoted $C -I$P/include)]
c_link_args = [$(quoted $L -L$P/lib)]
cpp_link_args = [$(quoted $L -L$P/lib)]
X
cat > "$W/cross-$A.cmake" <<X
set(CMAKE_SYSTEM_NAME Windows)
set(CMAKE_SYSTEM_PROCESSOR $A)
set(CMAKE_C_COMPILER $T-clang)
set(CMAKE_CXX_COMPILER $T-clang++)
set(CMAKE_RC_COMPILER $T-windres)
set(CMAKE_FIND_ROOT_PATH $P)
set(CMAKE_FIND_ROOT_PATH_MODE_PROGRAM NEVER)
set(CMAKE_FIND_ROOT_PATH_MODE_LIBRARY ONLY)
set(CMAKE_FIND_ROOT_PATH_MODE_INCLUDE ONLY)
set(CMAKE_FIND_ROOT_PATH_MODE_PACKAGE ONLY)
X
with_meson() {
  local n=$1; shift; fresh "$n"
  meson setup "$B/$n" "$SRC/$n" --cross-file "$W/cross-$A.txt" --prefix "$P" --libdir lib --buildtype release --wrap-mode nodownload "$@"
  meson compile -C "$B/$n" -j "$J"; meson install -C "$B/$n" --no-rebuild
}
with_cmake() {
  local n=$1; shift; fresh "$n"
  cmake -S "$SRC/$n" -B "$B/$n" -G Ninja -DCMAKE_TOOLCHAIN_FILE="$W/cross-$A.cmake" -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX="$P" -DCMAKE_INSTALL_LIBDIR=lib \
    -DCMAKE_C_FLAGS="$C" -DCMAKE_CXX_FLAGS="$C" -DCMAKE_SHARED_LINKER_FLAGS="$L" -DCMAKE_POLICY_VERSION_MINIMUM=3.5 "$@"
  cmake --build "$B/$n" -j "$J"; cmake --install "$B/$n"
}

# ---- HEIC and AVIF. libde265 stays a file of its own that can be exchanged; no encoder is in any of it
heic() {
  with_meson dav1d --default-library static -Denable_tools=false -Denable_tests=false
  with_cmake libde265 -DBUILD_SHARED_LIBS=ON -DENABLE_SDL=OFF -DENABLE_DECODER=OFF -DENABLE_ENCODER=OFF
  local off=() x
  for x in WITH_{X265,X264,KVAZAAR,AOM_DECODER,AOM_ENCODER,SvtEnc,RAV1E,OpenH264_DECODER,OpenJPEG_ENCODER,OpenJPEG_DECODER,OPENJPH_ENCODER,LIBSHARPYUV,EXAMPLES,GDK_PIXBUF} \
    BUILD_TESTING BUILD_DOCUMENTATION ENABLE_PLUGIN_LOADING; do off+=("-D$x=OFF"); done
  with_cmake libheif -DBUILD_SHARED_LIBS=ON -DWITH_LIBDE265=ON -DWITH_DAV1D=ON "${off[@]}"
}
# ---- RAW: LibRaw, taken under the LGPL-2.1, without the parts that have other licences (zlib: for compressed DNG)
raw() {
  local name sum
  fresh LibRaw-src; cp -a "$SRC/LibRaw/." "$B/LibRaw-src"; cd "$B/LibRaw-src"
  # (Canon's file has the line ends of Windows, which a patch in Git can't keep)
  sed -i 's/\r$//' src/decoders/crx.cpp internal/losslessjpeg.h src/decompressors/losslessjpeg.cpp
  while read -r name sum; do
    [ -n "$name" ] || continue
    echo "$sum  $HERE/patches/$name" | sha256sum -c --quiet
    patch -p1 --forward --fuzz=0 < "$HERE/patches/$name"
  done <<<"$LIBRAW_FIXES"
  fresh LibRaw; cd "$B/LibRaw"
  "$B/LibRaw-src/configure" --host=$T --prefix="$P" --disable-shared --enable-static --disable-examples --disable-openmp --disable-jasper --disable-jpeg --enable-zlib --disable-lcms \
    CC=$T-clang CXX=$T-clang++ CPPFLAGS="-DLIBRAW_BUILDLIB" CFLAGS="$C" CXXFLAGS="$C" LDFLAGS="$L" AR=llvm-ar RANLIB=llvm-ranlib
  make -j "$J"; make install
  # (its own build makes no DLL with this compiler)
  mkdir -p "$P/bin"; $T-clang++ $L -shared -o "$P/bin/libraw_r.dll" -Wl,--whole-archive "$P/lib/libraw_r.a" -Wl,--no-whole-archive -L"$P/lib" -lz -lws2_32
}
# ---- videos: everything in one file, as mpv's library is made for that
base() {
  cp -r "$SRC/zlib" "$B/zlib"; cd "$B/zlib"
  make -f win32/Makefile.gcc CC="$T-clang" AR=llvm-ar RC=$T-windres STRIP=llvm-strip CFLAGS="$C" libz.a -j "$J"
  install -Dm644 libz.a "$P/lib/libz.a"; install -Dm644 zlib.h "$P/include/zlib.h"; install -Dm644 zconf.h "$P/include/zconf.h"
  mkdir -p "$P/lib/pkgconfig"
  printf 'prefix=%s\nlibdir=${prefix}/lib\nincludedir=${prefix}/include\nName: zlib\nDescription: zlib\nVersion: 1.4\nLibs: -L${libdir} -lz\nCflags: -I${includedir}\n' "$P" > "$P/lib/pkgconfig/zlib.pc"
}
text() {
  with_meson freetype --default-library static -Dbrotli=disabled -Dbzip2=disabled -Dharfbuzz=disabled -Dpng=disabled -Dzlib=system
  with_meson fribidi --default-library static -Dbin=false -Ddocs=false -Dtests=false
  with_meson harfbuzz --default-library static -Dfreetype=enabled -Dglib=disabled -Dgobject=disabled -Dcairo=disabled -Dicu=disabled -Dtests=disabled -Ddocs=disabled -Dutilities=disabled
  with_meson libass --default-library static -Dfontconfig=disabled -Ddirectwrite=enabled -Dtest=disabled -Drequire-system-font-provider=true
}
ffmpeg_() {
  fresh ffmpeg; cd "$B/ffmpeg"
  # (no --enable-gpl and never --enable-nonfree: what's made is under the LGPL-2.1 or later)
  "$SRC/ffmpeg/configure" --prefix="$P" --arch=$A --target-os=mingw32 --enable-cross-compile --cross-prefix=$T- --cc=$T-clang --cxx=$T-clang++ --ar=llvm-ar --ranlib=llvm-ranlib \
    --nm=llvm-nm --strip=llvm-strip --pkg-config="$W/pkg-config-$A" --extra-cflags="$C -I$P/include" --extra-ldflags="$L -L$P/lib" --enable-static --disable-shared --disable-doc --disable-debug \
    --disable-autodetect --enable-zlib --enable-libdav1d --enable-schannel --enable-d3d11va --enable-dxva2 --enable-w32threads --disable-ffplay --disable-ffprobe
  make -j "$J"; make install
}
video() {
  with_meson libplacebo --default-library static -Dvulkan=disabled -Dopengl=disabled -Dd3d11=disabled -Dglslang=disabled -Dshaderc=disabled -Dlcms=disabled -Ddovi=disabled -Dlibdovi=disabled \
    -Dunwind=disabled -Dxxhash=disabled -Ddemos=false -Dtests=false
  local off=() x
  for x in cdda cplugins dvbin dvda dvdnav iconv javascript jpeg lcms2 libarchive libavdevice libbluray libcurl lua rubberband subrandr uchardet vapoursynth zimg amf caca d3d11 direct3d egl-angle \
    shaderc spirv-cross sixel vaapi vulkan cuda-hwaccel cuda-interop; do off+=("-D$x=disabled"); done
  # (decoding on the graphics card needs a file that mpv's build only takes along with its own Direct3D output: one word changed)
  sed -i "s/^if features\\['d3d11'\\] or features\\['egl-angle-win32'\\] or .*/if win32/" "$SRC/mpv/meson.build"; grep -qx 'if win32' "$SRC/mpv/meson.build"
  with_meson mpv --default-library shared -Dcplayer=false -Dlibmpv=true -Dbuild-date=false -Dgl=enabled -Dplain-gl=enabled -Dgl-win32=enabled -Dwasapi=enabled -Dzlib=enabled -Dd3d-hwaccel=enabled "${off[@]}"
}

step base base
step heic heic
# (a name of its own: a folder from before the fixes still has the old one)
step raw-fixed raw
step text text
step ffmpeg ffmpeg_
step video video

say "What was made"
rm -rf "${OUT:?}/lib" "${OUT:?}/licences" "${OUT:?}/test"; mkdir -p "$OUT"/{lib,licences,test}
cp "$P"/bin/{libheif.dll,libde265*.dll,libmpv-2.dll} "$OUT/lib/"; cp "$P/bin/libraw_r.dll" "$OUT/lib/"; cp "$P/bin/ffmpeg.exe" "$OUT/test/"
llvm-strip --strip-unneeded "$OUT"/lib/*.dll "$OUT/test/ffmpeg.exe"
configured=$(grep -oE 'FFMPEG_CONFIGURATION "[^"]*"' "$B/ffmpeg/config.h")
if grep -qE 'enable-(nonfree|gpl)' <<<"$configured"; then echo "FFmpeg was built with something that isn't wanted: $configured" >&2; exit 1; fi
# every DLL that's asked for is Windows' own, or here
OWN='api-ms-win-.*|kernel32|user32|gdi32|advapi32|shell32|ole32|oleaut32|shlwapi|ws2_32|bcrypt|crypt32|secur32|ncrypt|winmm|imm32|avrt|dwmapi|uxtheme|version|ntdll|dwrite|d3d11|d3d9|dxgi|dxva2|opengl32|setupapi|mf|mfplat|psapi|iphlpapi|propsys|powrprof|usp10|shcore|pathcch|avicap32|avifil32|vfw32|msvfw32'
for f in "$OUT"/lib/*.dll "$OUT/test/ffmpeg.exe"; do
  for d in $(llvm-objdump -p "$f" | awk '/DLL Name/{print $3}'); do
    [ -f "$OUT/lib/$d" ] || [[ ${d,,} =~ ^($OWN)\.(dll|drv)$ ]] || { echo "$(basename "$f") asks for $d, which isn't known to be Windows' own" >&2; exit 1; }
  done
done
{
  echo "The libraries that come with DriveDeck Photos on Windows ($A), in the folder lib. Each can be exchanged for another build of it."
  echo "They were built from these sources by packaging/windows-libs/build.sh in Photos' own sources. The exact sources are"
  echo "in the file windows-libs-sources.tar beside each release. Their licences are in the folder licences."; echo
  echo "libheif.dll: libheif (LGPL-3.0-or-later), with dav1d (BSD-2-Clause) in it"
  echo "libde265: libde265 (LGPL-3.0-or-later)"
  echo "libraw_r.dll: LibRaw (LGPL-2.1, of the two licences it offers), with zlib (Zlib) in it"
  echo "libmpv-2.dll: mpv (GPL-2.0-or-later), with FFmpeg (LGPL-2.1-or-later), libplacebo (LGPL-2.1-or-later), libass (ISC), FriBidi"
  echo "  (LGPL-2.1-or-later), HarfBuzz (MIT), FreeType (FreeType License), dav1d (BSD-2-Clause) and zlib (Zlib) in it"; echo
  echo "Changed: one line of mpv's meson.build, so that decoding on the graphics card works without mpv's own Direct3D output (see build.sh)."
  echo "Changed: LibRaw has four later fixes of its makers', in the folder patches of the sources:"
  while read -r name sum; do [ -z "$name" ] || echo "  $name  sha256:$sum"; done <<<"$LIBRAW_FIXES"; echo
  while read -r name version address sum; do [ -z "$name" ] || echo "$name $version  $address  sha256:$sum"; done <<<"$SOURCES"
  echo "libplacebo $PLACEBO  https://github.com/haasn/libplacebo  commit $PLACEBO_AT, with its submodules fast_float, jinja, markupsafe and Vulkan-Headers (only what they declare is used)"
  echo "Compiler: llvm-mingw $LLVM (its licences: llvm-mingw-LICENSE.TXT, and COPYING.MinGW-w64-runtime.txt and COPYING.winpthreads.txt for the parts of mingw-w64 that are in each file)"; echo
  echo "FFmpeg: $configured"
} > "$OUT/lib/BUNDLED-LIBRARIES.txt"
lic() { local n=$1 f; shift; for f in "$@"; do cp "$SRC/$n/$f" "$OUT/licences/$n-$(basename "$f")"; done; }
lic libheif COPYING; lic libde265 COPYING; lic dav1d COPYING; lic LibRaw COPYRIGHT LICENSE.LGPL; lic zlib LICENSE; lic ffmpeg LICENSE.md COPYING.LGPLv2.1; lic freetype LICENSE.TXT docs/FTL.TXT
lic fribidi COPYING; lic harfbuzz COPYING; lic libass COPYING; lic libplacebo LICENSE; lic mpv LICENSE.GPL Copyright; cp "$W/llvm/LICENSE.TXT" "$OUT/licences/llvm-mingw-LICENSE.TXT"
# (parts of the compiler's own runtime are in each DLL: mingw-w64's, and its threads)
cp "$W/llvm/$T/share/mingw32"/COPYING.{MinGW-w64-runtime,winpthreads}.txt "$OUT/licences/"
archives=(); while read -r n v a s; do [ -z "$n" ] || archives+=("$n-$v.tar.${a##*.tar.}"); done <<<"$SOURCES"
tar -cf "$OUT/sources.tar" --exclude=.git -C "$SRC" libplacebo -C "$DL" "${archives[@]}" -C "$HERE" build.sh patches
(cd "$OUT" && sha256sum lib/*.dll test/*.exe); ls -l "$OUT"/lib "$OUT"/sources.tar | awk '{print $5,$9}'
