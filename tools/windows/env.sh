# The build tools for Windows, for the Git Bash that reads this:  . tools/windows/env.sh
# (tools/windows/setup.sh gets them. They're all in one folder beside the project, or in $DDP_TOOLS.)
DDP_ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
export DDP_ROOT DDP_TOOLS="${DDP_TOOLS:-$(dirname "$DDP_ROOT")/DriveDeck-tools}"
RUSTUP_HOME=$(cygpath -w "$DDP_TOOLS/rustup") CARGO_HOME=$(cygpath -w "$DDP_TOOLS/cargo")
export RUSTUP_HOME CARGO_HOME PATH="$DDP_TOOLS/cargo/bin:$DDP_TOOLS/llvm-mingw/bin:$DDP_TOOLS/cmake/bin:$DDP_TOOLS/cargo-deny:$PATH"
export CC_x86_64_pc_windows_gnullvm=x86_64-w64-mingw32-clang CXX_x86_64_pc_windows_gnullvm=x86_64-w64-mingw32-clang++
export AR_x86_64_pc_windows_gnullvm=llvm-ar CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER=x86_64-w64-mingw32-clang
# (the same for PCs with an ARM processor)
export CC_aarch64_pc_windows_gnullvm=aarch64-w64-mingw32-clang CXX_aarch64_pc_windows_gnullvm=aarch64-w64-mingw32-clang++
export AR_aarch64_pc_windows_gnullvm=llvm-ar CARGO_TARGET_AARCH64_PC_WINDOWS_GNULLVM_LINKER=aarch64-w64-mingw32-clang
