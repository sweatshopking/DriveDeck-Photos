# Working on DriveDeck Photos

For developers and coding agents. Photos is a Rust program with a Slint window. It comes from Linux and is being brought to
Windows on this branch. Read these first:

- `docs/plan.md`: how Photos is put together.
- `docs/port-plan.md`: the port to Windows, stage by stage: what's done, what was found out, what comes next.
- `README.md`: what it does, for the people who use it.

**Where the port is:** stages 0 to 6 are done, but for a real release; stage 7 (signing in to OneDrive) is optional. The ticks in `docs/port-plan.md` are what counts:
keep them right.

## Rules

1. **Photos are irreplaceable.** Nothing is ever removed for good or written over. Deleting means the Recycle Bin or the trash, and
   where there is none it's refused. Try things out with made-up photos, never with somebody's own.
2. **A file that's only online is never read unasked.** OneDrive on Windows lists every file, and reading one downloads it. What
   works in the background asks `storage::files::only_if_here` (or `is_online_only`) first. `tests/online_only.rs` counts what's
   fetched: put new background work in there.
3. **GPL-3.0.** Everything linked in, loaded or shipped has to be compatible. `deny.toml` says what is, and `cargo deny` stops the
   rest. An exception needs its reason beside it. Never ship Microsoft's C++ runtime DLLs. More in `docs/port-plan.md`.
4. **Linux stays as it is.** Every change is checked on both systems (below).
5. **Library keys have `/` on every system:** `storage::key(relative path)`. Real paths come from `storage::real`, not from
   `canonicalize`, which gives `\\?\C:\…` on Windows.
6. **New texts** go through `tr!` or `@tr`, into `po/drivedeck-photos.pot`, and into all 15 languages in the same change. A test
   checks that.
7. Comments say why, in plain words, as those that are there do.

## Windows

Needs Windows 10 or 11 (x64), [Git for Windows](https://git-scm.com) with its Git Bash, about 340 MB to download, and some 20 GB
of room for building. No Visual Studio, no administrator.

```bash
tools/windows/setup.sh          # once: gets the tools into ../DriveDeck-tools (or $DDP_TOOLS)
. tools/windows/env.sh          # in each new Git Bash, before using cargo by hand
cargo build
```

| What it gets | Version | What for |
|---|---|---|
| Rust | 1.101.0, `x86_64-pc-windows-gnullvm` | the language |
| [llvm-mingw](https://github.com/mstorsjo/llvm-mingw) | 20261215 (LLVM 23, UCRT) | C compiler and linker |
| [cargo-deny](https://github.com/EmbarkStudios/cargo-deny) | 0.22.3 | licences |
| [NSIS](https://nsis.sourceforge.io) | 3.13 | makes the installer |

**Why not MSVC:** programs made with it need `vcruntime140.dll`, which a fresh Windows lacks and a GPL program may not bring along.
With `gnullvm` only DLLs that belong to Windows are asked for. To check:
`llvm-objdump -p target/debug/drivedeck-photos.exe | grep 'DLL Name'`.

### Every day

```bash
tools/windows/test.sh                    # format, licences, lint, all tests: before every commit
tools/windows/test.sh a_deleted_photo    # only the tests with that in their name
tools/windows/linux-check.sh             # does the Linux side still compile?
cargo run --example make-samples -- ../DriveDeck-tools/samples      # 72 made-up photos in a new folder
```

To try Photos, in PowerShell. It gets settings, a library and a cache of its own:

```powershell
powershell -ExecutionPolicy Bypass -File tools\windows\photos.ps1 -Folder ..\DriveDeck-tools\samples
powershell -ExecutionPolicy Bypass -File tools\windows\photos.ps1 -Folder ..\DriveDeck-tools\samples -Out look.png -Do "click,640,280;wait,3000;shot,photo"
```

The second one takes pictures of Photos' own window, so that an agent can see it too: `look.png`, and `look-photo.png` after the
click. The window is 1280 x 800 the first time.

**HEIC, videos and RAW** need the libraries that come with Photos on Windows. They're built on Linux (`packaging/windows-libs/build.sh`, about
five minutes; what it needs is at its top). Put what it makes in `out-x86_64` into `../DriveDeck-tools/windows-libs-x86_64`: `test.sh` and `photos.ps1` take
it from there. Without it, these tests are skipped and such files don't show. A program that's started otherwise looks in the folder `lib` beside
it, and one built for developing also in `DDP_LIBS`; nowhere else.

**The installer:** `packaging/windows/build.sh` makes `dist/DriveDeck-Photos-<version>-x86_64-setup.exe`, and with `aarch64` behind it the one for PCs with an ARM
processor (once: `rustup target add aarch64-pc-windows-gnullvm`, and the libraries with `ARCH=aarch64`). It checks that nothing asks for a DLL
that isn't Windows' own or in the package. CI installs both on machines without any of the tools, opens Photos there and takes a picture
(`packaging/windows/smoke-test.ps1`, and `installer-test.sh` beside it, which checks that nobody's own files are touched): that's also where ARM is tried, as nobody here has such a PC.

**By hand, without the sandbox,** Photos keeps its things in `%APPDATA%\drivedeck-photos` (settings), `%LOCALAPPDATA%\drivedeck-photos`
(library) and `%LOCALAPPDATA%\DriveDeck\cache`. `XDG_CONFIG_HOME`, `XDG_DATA_HOME` and `XDG_CACHE_HOME` win over these.

### Good to know

- **The first build takes long:** 20 minutes and more on a laptop, most of it for the two versions of `tract` (the AI), which are
  optimised even in a build for developing. It's quick after that. Don't put a short time limit on it: what was cut off begins
  again. `cargo check`, `cargo build` and the Linux check each keep packages of their own.
- **`target/`** is Cargo's build folder: compiled packages, tests and the program. Git ignores it, it grows to many GB, and it can be
  taken away any time (the next build is a first one again). `target/x86_64-unknown-linux-gnu` is from `linux-check.sh`.
- **`linux-check.sh` makes no Linux program.** It uses a stand-in for the C compiler and only checks the Rust code.
- **A program that runs can't be built again:** close Photos first. `photos.ps1` starts a copy for that reason.
- **The tests use your real Recycle Bin** and tidy up after themselves. After a run that failed, `tools/windows/tests-in-bin.ps1`
  shows what's left of theirs, and `-Remove` takes it away. It leaves everything else alone.
- **Line ends** are LF everywhere: `.gitattributes` sees to that. (A checkout from before it can still have CRLF.)
- **`std::fs` on Windows:** a file has to be opened for writing to change its date or for `sync_all`; `rename` replaces what's there
  (use `core::rename_noreplace`); names that differ in capitals are the same file.

## Linux

The packages CI installs are the simple way, with `sudo`: see `.github/workflows/build.yml`, and Rust from <https://rustup.rs>.
Without `sudo`, on Debian or Ubuntu:

```bash
tools/linux/setup.sh            # once: Rust, and the header packages the system lacks, only unpacked
. tools/linux/env.sh            # in each new shell, before using cargo by hand
tools/linux/test.sh             # format, all tests, lint
```

All of it lands in `/var/tmp/ddp-linux-test` (or `$DDP_TOOLS`), the build folder too.

- **Build on a disk of the PC's own.** The project may be on a network share, the build folder better not: it's many thousand small
  files. The setup without `sudo` sees to that.
- `libheif`, `libmpv`, `libraw` and `ffmpeg` themselves have to be on the system. `libmpv-dev` isn't needed: Photos opens these
  libraries when it needs them.
- With `packaging/build.sh` come the packages, with `tools/shot.sh` pictures of the window.

**Nextcloud** is tried on a throwaway server, with Podman or Docker: `tools/nextcloud-server.sh 34` starts it and runs the nine tests, `stop` takes it away.
For Windows, start it on a Linux PC with `tools/nextcloud-server.sh up 34`. Then on Windows, in Git Bash:

```bash
. tools/windows/env.sh
MSYS2_ARG_CONV_EXCL='*' powershell -ExecutionPolicy Bypass -File tools/windows/nextcloud-tests.ps1 -Server me@linux-pc -Project /where/the/project/is
```

It gets what the tests need through `scp`, and the server through `ssh`: a key has to be set up for both. (Without the first word, Git Bash makes a Windows
path of the last one.)

## A checkout on each system

Each is a full checkout of the same branch and builds for its own system. Bring changes across **with Git only**. A folder that's
copied from Windows to Linux takes CRLF line ends along, and Git settings that are wrong there (`core.ignorecase`,
`core.filemode`, `core.symlinks`): then every file seems changed. To put such a copy right, once nothing in it is needed any more:

```bash
git config core.ignorecase false; git config core.filemode true; git config core.symlinks true; git config core.autocrlf input
git rm -rq --cached . && git reset --hard      # (all files are written anew: a reset alone leaves those with CRLF as they are)
```

## Where what is

| | |
|---|---|
| `src/app.rs`, `src/app/`, `ui/` | the window: its state, its pages, and how they look |
| `src/library/` | the SQLite library and the scan |
| `src/storage/` | folders and services; `files/` deletes, moves and writes files |
| `src/engine/` | pictures, videos, what's read from them, the AI |
| `src/{blur,bright,shine,clipboard,watch,desktop}/` | what talks to the desktop: `linux.rs` and `windows.rs` behind the same functions in `mod.rs` |
| `drivedeck-core` | shared with DriveDeck, and in [its repository](https://github.com/sweatshopking/DriveDeck): folders, Microsoft Graph, Nextcloud, translations. `Cargo.toml` says which commit, and how to try a change there |
| `packaging/windows-libs/` | builds what opens HEIC, videos and RAW on Windows |
| `packaging/windows/` | the installer for Windows, the program's icon, the list of licences |
| `deny.toml` | the licences that are fine |

What isn't there on Windows yet is stubbed in its `windows.rs`, which names the stage it comes with.
