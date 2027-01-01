# DriveDeck Photos on Windows

For whoever looks after the code. How to build and test on Windows is in [AGENTS.md](../AGENTS.md); how the port came about, step
by step, with what was found out and what's still open, is in [port-plan.md](port-plan.md).

## What's different

- **Windows 10 (22H2) and 11, x64 and ARM64.** One installer for each (`packaging/windows/`), for one user and without an administrator. The
  program has the libraries for HEIC, videos and RAW in the folder `lib` beside it.
- **OneDrive's own program does the syncing.** Photos works on its folder, which it finds by itself, and there's no signing in to
  OneDrive in Photos. A file that OneDrive only lists is never fetched unasked.
- **Deleting goes to the Recycle Bin.** Where there's none, or the file is too big for it, Photos leaves the file and says so.
- **The desktop** is behind the same functions on both systems: `src/{blur,bright,shine,clipboard,watch,desktop}/` have a `linux.rs`
  and a `windows.rs` each, and `src/storage/files/` has a `bin_linux.rs` and a `bin_windows.rs`. What Windows can't do yet is
  an empty function there, with a comment.
- **Paths** in the library have `/` on every system (`storage::key`). Real ones come from `storage::real`: `canonicalize` gives
  `\\?\C:\…` on Windows.

## Why it's built this way

- **The compiler is `x86_64-pc-windows-gnullvm` with llvm-mingw, not Microsoft's.** Programs made with Microsoft's need
  `vcruntime140.dll`, which a fresh Windows lacks and a GPL program may not bring along. This one asks only for DLLs that belong to
  Windows.
- **Everything linked in, loaded or shipped is compatible with the GPL-3.0.** `deny.toml` lists what's fine, and `cargo deny`
  stops the rest. FFmpeg is never built with `--enable-nonfree`, LibRaw is taken under the LGPL-2.1, and x265 is left out, as Photos
  only decodes.
- **HEVC is Windows' business.** HEIC photos and HEVC videos need a decoder that Photos doesn't bring: both go through one small
  piece in FFmpeg (`packaging/windows-libs/hevc/mfdec_hevc.c`), which hands them to the decoder that Windows has, or that's sold in
  Microsoft's Store as HEVC Video Extensions. libheif still reads the file, puts an iPhone's 48 parts together, turns the photo and
  knows its colours; mpv still plays the video. `build.sh` looks at the finished DLLs and stops when any other decoder for HEVC got in.
- **What went wrong is told apart** (`src/engine/hevc.rs`). Missing: help with the Store's page and the price (`need::help`; look at
  the price again now and then). Refused: Windows gave up, and the file isn't of a kind that Microsoft says its decoder takes (4:2:0 with
  8 or 10 bits, up to 4096 by 2304). Only then does a text say it's Windows. Failed: anything else, and that may be our fault, so the text
  asks for a report. Nothing is refused beforehand.
- **The libraries for HEIC, videos and RAW are built from source** by `packaging/windows-libs/build.sh`, on Linux, with fixed versions and
  checksums. Their exact sources have to be beside each release: the LGPL and GPL ask for that. Photos loads them only from its own
  folder, so that a planted DLL elsewhere does nothing.

## Trying HEVC on a real PC

GitHub's machines have no HEVC Video Extensions, and Wine has no decoder either: there it can only be seen that Photos says what's missing. On a
PC that has them, `tools/windows/test.sh hevc` has to open made-up photos and videos, and
`DDP_PHOTOS='C:\…' tools/windows/test.sh a_folder_of_photos -- --ignored --nocapture` says for each HEIC photo in a folder what came of it, how
long it took, and whether an iPhone's HDR came along.

## When something changes

- A new dependency: `cargo deny check licenses` says whether its licence is fine.
- New work in the background that reads files: it asks `storage::files::only_if_here` first, and goes into `tests/online_only.rs`, which
  counts what's fetched.
- A new version of one of the libraries: change version and checksum at the top of `build.sh`, and look at its licence again.
- New texts go into all 15 languages, as on Linux.
