# The build tools for Linux when they aren't installed on the system:  . tools/linux/env.sh
# (tools/linux/setup.sh gets them into one folder, best on a disk of the PC's own: /var/tmp/ddp-linux-test, or $DDP_TOOLS.)
DDP_ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
export DDP_ROOT DDP_TOOLS="${DDP_TOOLS:-/var/tmp/ddp-linux-test}"
export RUSTUP_HOME="$DDP_TOOLS/rustup" CARGO_HOME="$DDP_TOOLS/cargo" CARGO_TARGET_DIR="$DDP_TOOLS/target" PATH="$DDP_TOOLS/cargo/bin:$PATH"
DDP_LIBS="$DDP_TOOLS/sysroot/usr/lib/$(uname -m)-linux-gnu"
if [ -d "$DDP_LIBS" ]; then
  export PKG_CONFIG_PATH="$DDP_LIBS/pkgconfig" RUSTFLAGS="-L native=$DDP_LIBS"
fi
