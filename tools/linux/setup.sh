#!/usr/bin/env bash
# Gets what Photos is built and tested with on Debian or Ubuntu, without sudo: Rust, and the header packages the system lacks, which
# are only unpacked. All of it is in one folder (tools/linux/env.sh); taking that away takes it all away.
# With sudo it's simpler: install the packages .github/workflows/build.yml names, and Rust from rustup.rs.
set -euo pipefail
. "$(dirname "$0")/env.sh"
RUST=1.101.0 A="$(uname -m)-unknown-linux-gnu"
mkdir -p "$DDP_TOOLS"/{downloads,sysroot}; cd "$DDP_TOOLS/downloads"
if [ ! -x "$DDP_TOOLS/cargo/bin/cargo" ]; then
  at=https://static.rust-lang.org/rustup/dist/$A/rustup-init
  curl -fsSLo rustup-init "$at"; echo "$(curl -fsSL "$at.sha256" | cut -c1-64)  rustup-init" | sha256sum -c; chmod +x rustup-init
  ./rustup-init -y --no-modify-path --profile minimal --default-toolchain $RUST -c rustfmt -c clippy
fi
lacks=(); for p in libfontconfig1-dev libfreetype-dev libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libdbus-1-dev libheif-dev; do
  dpkg-query -W -f='${Status}' $p 2>/dev/null | grep -q 'ok installed' || lacks+=("$p"); done
if [ ${#lacks[@]} -gt 0 ]; then
  apt-get download "${lacks[@]}"; for d in *.deb; do dpkg -x "$d" "$DDP_TOOLS/sysroot"; done
  libs="$DDP_TOOLS/sysroot/usr/lib/$(uname -m)-linux-gnu"
  # (the libraries themselves are the system's; and what's only asked for to link them in for good isn't needed)
  for s in "$libs"/*.so; do [ -e "$s" ] || ln -sfn "/usr/lib/$(uname -m)-linux-gnu/$(readlink "$s")" "$s"; done
  sed -i 's/^Requires.private:.*/Requires.private:/' "$libs"/pkgconfig/*.pc
fi
there=$(ldconfig -p)
for l in libheif.so.1 libmpv.so libraw_r.so; do grep -q "$l" <<<"$there" || echo "not here, so what needs it is skipped or fails: $l"; done
command -v ffmpeg >/dev/null || echo "not here: ffmpeg (the tests make videos with it)"
cargo --version; echo "All there, in $DDP_TOOLS. Next: tools/linux/test.sh"
