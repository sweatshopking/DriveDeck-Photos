# DriveDeck Photos on Windows: the port plan

Written 2026-12-29 against `84adf69` (0.1.1) and `drivedeck-core` at `fdc83e1`. It comes from reading the code. Nothing has
been built on Windows yet: stage 0 is there to find out what reading can't show.

**Goal:** Photos on Windows 10 and 11 for the photos in folders on the PC, **the synced OneDrive folder among them**, with Linux
exactly as it is now.

**Approach:** Slint stays. Each module that talks to the desktop keeps its public functions and gets one file per system
behind them. Windows' own OneDrive program does the syncing: Photos works on the folder and needs no sign-in, no registration
with Microsoft and no download of its own.

**Nextcloud** follows after HEIC and video (stage 5), so it's in the first release but not in the preview.

**Not in the first release:**

| What | Why | Where it went |
|---|---|---|
| Signing in to OneDrive in Photos | The synced folder has the photos already | Stage 7, optional |
| macOS | No Mac to try it on | Stage 8, waits for someone with one |

**For whoever builds it:** each stage ends in something that works and can be merged alone. Stages 0 to 3 are planned to the
function. The later ones say what to build and how to tell it's done; write a step-by-step plan for each when it starts,
because stage 0 will change some of the details. Write the named tests first.

## Where it stands

As of 2026-12-29, on the branch `windows-port`. What was found out is told in full at the end of each stage's section.

| Stage | State | Result |
|---|---|---|
| 0 Find out | **done** | Everything heavy builds and runs on Windows without Microsoft's C++ runtime: Slint, video through mpv, both versions of `tract`, SQLite. Every licence is checked by `cargo deny` |
| 1 Core library | **done** | `drivedeck-core` works on Windows, in DriveDeck's own repository: folders, renaming that never replaces, long paths, language |
| 2 It opens | **done** | The timeline and the viewer run, the synced OneDrive folder is found by itself. The tests found several things that compile and are wrong on Windows, all put right |
| 3 Safe | **done** | Deleting goes to the Recycle Bin and comes back as it was; changes from outside show by themselves; of fifty online-only files none is fetched unasked, and they have their small picture and their day all the same |
| 4 HEIC, video, RAW | **done** | Photos brings its own libraries for them, built from source by one script. HEIC, AVIF, RAW, HEVC and Live Photos show, also from folders with other letters and very long paths. Only tried with made-up files |
| 5 Nextcloud | **done** | The nine tests against a real server pass on Windows with versions 33, 34 and 35. By hand it was tried in the window from connecting to signing out. Someone with a Nextcloud of their own should try it before the first release |
| 6 Windows release | **done**, but for a real release | Installers for x64 and ARM64, clipboard and updates. GitHub's machines build both, install them where none of the tools are, open Photos and take it away again |
| 7 OneDrive sign-in, 8 macOS, 9 polish | optional or waiting | |

**Tests:** all that can run pass, on Windows 11 and on Ubuntu 26.04 (`tools/windows/test.sh`, `tools/linux/test.sh`). About 25 more need a
Nextcloud server, AI models or collections of photos. **Not tried yet:** the jobs on GitHub, a second Windows PC, Windows 10, and OneDrive
with "Files On-Demand" on.

## Decisions needed

| # | Question | Needed by | Assumed here |
|---|---|---|---|
| 1 | Contribute to `sweatshopking/DriveDeck-Photos`, or keep a fork? DriveDeck itself isn't ported: only its library `drivedeck-core` is needed. **If upstream takes the port**, change the library in its repository, as Linux goes on sharing it. **If it stays a fork**, copy the library into it (`crates/drivedeck-core`; the GPL allows that), so there's one repository to look after. | Stage 1 | Settled: the author takes it, and the library is changed in its repository |
| 2 | Pay for code signing? Unsigned, Windows shows a SmartScreen warning. | Stage 6 | Unsigned previews; decide before a public release |
| 3 | Where does the Nextcloud test server run? It needs Docker or Podman on Linux, and this PC has neither, nor a Linux in WSL. | Stage 5 | Settled: on a Linux PC with Podman, reached through `ssh` |
| 4 | Oldest system | Stage 0 | Windows 10 22H2, x64 |

Settled on 2026-12-29: the preview is for local folders only, with the synced OneDrive folder used as one of them;
Nextcloud comes after stage 4.

## Licence rules (GPL-3.0)

Photos is GPL-3.0-or-later, and Slint is used under GPL-3.0-only, so **the packages as a whole are GPL-3.0**. Everything
that is linked in, loaded or shipped has to be compatible with that. This is a working reading of the licences, not legal
advice.

**Allowed:** MIT, MIT-0, BSD-2/3-Clause, BSL-1.0, ISC, Zlib, Apache-2.0, CC0-1.0, Unicode-3.0, MPL-2.0 (without the "incompatible
with secondary licenses" notice), LGPL-2.1, LGPL-3.0, GPL-2.0-**or-later**, GPL-3.0.

**Not allowed:** GPL-2.0-only, CDDL, CPL, EPL-1.0, MS-PL, MS-RL, "non-commercial" or "source available" licences, any
closed SDK, and anything with no licence stated.

### Checked for this plan

| Used for | What | Licence | Verdict |
|---|---|---|---|
| Windows calls | `windows-sys` | MIT or Apache-2.0 | Yes |
| Recycle bin on Windows | `trash` 5.4 | MIT | Yes |
| Folder and file pickers | `rfd` 0.18 | MIT | Yes |
| Clipboard | `arboard` 3.7 (in `Cargo.lock` already) | MIT or Apache-2.0 | Yes |
| Folder watching | `notify` 9 | CC0-1.0 | Yes |
| Plain Windows paths | `dunce` 1.0 | CC0-1.0, MIT-0 or Apache-2.0 | Yes |
| Which folders OneDrive syncs | `windows-registry` 0.101 | MIT or Apache-2.0 | Yes |
| Random numbers | `getrandom` | MIT or Apache-2.0 | Yes |
| Windows' trusted certificates (stage 5) | `rustls-native-certs` 0.8 | Apache-2.0, ISC or MIT | Yes |
| macOS calls (stage 8) | `objc2`, `objc2-foundation`, `objc2-app-kit` | MIT; app-kit Zlib, Apache-2.0 or MIT | Yes |
| Licence check in CI | `cargo-deny`, `cargo-about` | MIT or Apache-2.0 | Yes (tools only) |
| Video | mpv's library | GPL-2.0-or-later, or LGPL-2.1-or-later | Yes, with the FFmpeg rule below |
| HEIC and AVIF | libheif, dav1d | LGPL, BSD | Yes. (libde265 came along at first; since January 2027 Windows decodes HEVC itself, see [windows.md](windows.md)) |
| RAW | LibRaw | LGPL-2.1 **or** CDDL-1.0 | Yes: **take it as LGPL-2.1**, since CDDL isn't compatible |
| Windows installer | NSIS | zlib; its LZMA module is CPL-1.0 with an exception | Yes: use `SetCompressor zlib`, so the CPL part isn't involved |

These are the crates' own licences. What they bring along, and the 699 packages in `Cargo.lock`, are checked by task 0.2.

**One judged by hand:** `webpki-roots` 1.0, in the app already, is under CDLA-Permissive-2.0, which the FSF doesn't list. It's a
licence for data (here, a list of certificates) whose one condition is that its text goes along, and it puts nothing on what's
made with the data. So it's allowed for this one package, and `packaging/THIRD-PARTY.md` names it. That's a reading, not an
official answer; if it's ever a no, `rustls-native-certs` can take its place on Windows.

### Traps

1. **Never ship Microsoft's C++ runtime DLLs** (`vcruntime140.dll`, `msvcp140.dll`). The FSF says a GPL program may link to
   them, but [may not be distributed together with them](https://www.gnu.org/licenses/gpl-faq.html#WindowsRuntimeAndGPL).
   See "The C++ runtime" below for what's done in their place.
2. **FFmpeg must not be built with `--enable-nonfree`:** that result can't be passed on at all. Apache-2.0 parts need
   `--enable-version3`. Keep the configure line of each shipped build with the release.
3. **Don't take a ready-made mpv, libheif or FFmpeg build on trust.** Use one only if its exact source and configure line
   can be had and published; otherwise build it.
4. **Source for every bundled library.** Each release carries `BUNDLED-LIBRARIES.txt` and an archive with the exact sources
   and build scripts. The Linux AppImage can point at Ubuntu's; here there is no distribution to point at.
5. **LGPL libraries stay separate files** (DLLs) that people can replace.
6. **App stores.** Read the Microsoft Store's terms before ever using it. The FSF holds that
   [the terms of Apple's conflict with the GPL](https://www.fsf.org/blogs/licensing/more-about-the-app-store-gpl-enforcement).
7. **HEVC patents are a separate question** from copyright licences. Decided in January 2027: no decoder for HEVC is shipped at all,
   and Windows' own is used ([windows.md](windows.md)).

## The C++ runtime

There are two parts, and only one of them is always there:

| Part | On every Windows 10 and 11? |
|---|---|
| Universal C runtime (`ucrtbase.dll`) | **Yes**, it's [part of Windows](https://learn.microsoft.com/en-us/cpp/windows/universal-crt-deployment) |
| Visual C++ runtime (`vcruntime140.dll`, `msvcp140.dll`) | **No.** Most PCs have it because some other program installed it, but a fresh one may not |

**First choice: not to need it.** Build with Rust's `x86_64-pc-windows-gnullvm` target, which
[uses only the universal one](https://doc.rust-lang.org/rustc/platform-support/windows-gnullvm.html) and is supported with
ready-made tools (tier 2). The bundled mpv, libheif and LibRaw are built with the same free compiler (llvm-mingw), whose own
runtime is Apache-2.0 with the LLVM exception. Then there's nothing to download, no administrator is needed, the preview runs
from a plain zip, and nobody needs Visual Studio to build it. Task 0.3 shows whether everything compiles this way.

**Fallback, if it doesn't: the installer fetches it.** Built with MSVC, the installer
1. looks at `Installed` and `Version` in `HKLM\SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64`, as Microsoft
   [describes](https://learn.microsoft.com/en-us/cpp/windows/redistributing-visual-cpp-files). A version at least as new as the
   build tools is fine, and nothing more happens;
2. otherwise asks, and downloads `https://aka.ms/vc14/vc_redist.x64.exe` from Microsoft with the `curl.exe` that Windows has;
3. runs it only if its signature is valid and Microsoft's (the file behind the link changes, so a fixed checksum can't work);
4. starts it with `/install /passive /norestart`. Windows then asks for an administrator, which Photos itself never needs.

Microsoft hands out the file and not Photos, so by the reading above the GPL's condition is kept. The costs are an internet
connection, an administrator, and a zip that may not start on a fresh PC.

## What's in the way

| Where | What it uses now | On Windows |
|---|---|---|
| `drivedeck-core` `core.rs` | `HOME`/`XDG_*`, `renameat2`, file modes | Replace |
| `drivedeck-core` `i18n.rs` | `LANG`, `LC_*` | Ask the system |
| `drivedeck-core` `signin.rs` | the `onedrive` Linux client | Not offered |
| `storage/files.rs` | freedesktop trash, device numbers, `xattr` | Replace |
| `drivedeck-core` `trust.rs` | the authorities in `/etc/ssl` and the like | Ask Windows (stage 5) |
| `drivedeck-core` `nextcloud.rs` | file modes keep the password private | Encrypt it (stage 5) |
| `storage/onedrive.rs`, `sources.rs` | synced folders as DriveDeck lists them | Ask Windows' OneDrive |
| `storage/sources.rs`, `watch.rs`, `changes.rs`, `online.rs`, `share.rs` | paths turned into library keys as they are | `\` has to become `/` |
| `watch.rs` | inotify | `notify` |
| `desktop.rs`, `glance.rs`, `player.rs` | D-Bus, `xdg-open` | Replace |
| `clipboard.rs`, `clipboard_x.rs` | Wayland, X11 | `arboard` |
| `blur.rs`, `bright.rs`, `shine.rs` | Wayland, EGL | Off, then stage 9 |
| `engine/heif.rs`, `mpv.rs`, `raw.rs` | names of `.so` files | DLLs |
| `engine/content.rs`, `places.rs` | `read_exact_at` | `seek_read` |
| `engine/motion.rs`, `app.rs` | `memfd_create`, `/proc/self/fd` | Temporary file |
| `update.rs`, `need.rs`, `report.rs` | AppImage, deb, rpm, `/etc/os-release` | Replace |
| `app/keep_here.rs` | the DriveDeck program | Not offered |

### What compiles and is still wrong

The compiler won't point these out:

- **OneDrive's online-only files.** The synced folder lists *every* file, but only some are really on the PC (a green tick in
  Explorer); the others (a cloud) are downloaded when something reads them. The first kind can be used as it is. For the
  second, a scan, thumbnails, People, and the searches would **download them all**. Task 3.1.
- **Photos wouldn't know that the folder is OneDrive's.** It would say of a deleted photo "This PC keeps deleted files in its
  trash", while OneDrive deletes it from every device. Task 2.6.
- **`std::fs::rename` replaces files on Windows** just as on Linux, so it can never stand in for `rename_noreplace`.
- **`canonicalize` gives `\\?\C:\…` on Windows.** Folders then fail to match and the odd path shows up in the app.
- **`HOME` is normally unset on Windows:** `library/choices.rs`, `app.rs`, `save_copies.rs`, `keep_here.rs` and `report.rs` read it
  directly. In `report.rs` it's what takes the user's name out of a bug report.
- **`/dev/urandom`** isn't there on Windows: `private.rs` (the salt of the private place's password) and `results.rs` open it as a
  file, so setting a password would fail.

## Rules for all stages

- Linux behaves as before: its tests, packages and smoke tests stay green in every merge.
- Nothing is ever removed for good or written over, on any system. If a drive has no recycle bin, deleting is refused.
- A file that's only online is never downloaded by background work.
- Library keys use `/` on every system.
- `src/x.rs` becomes `src/x/mod.rs` (shared types and functions) with `linux.rs` and `windows.rs`, so a `macos.rs` can come later
  without another rebuild. Move code in one commit and change it in the next, so upstream's changes can still be merged.
- Linux-only crates go under `[target.'cfg(target_os = "linux")'.dependencies]`.
- New texts use `tr!` and go into `po/drivedeck-photos.pot`.
- What isn't offered on Windows is hidden, not greyed out or left to fail.
- A new library needs a line in the licence table above and in `packaging/THIRD-PARTY.md`.

---

## Stage 0: find out, and set the gates (small)

- [x] **0.1 Tools.** Rust (stable, 1.92 or newer, for `rfd`) with the `x86_64-pc-windows-gnullvm` target, and llvm-mingw. Visual
  Studio's build tools only if the fallback is needed.
- [x] **0.2 Licence gate.** Create `deny.toml` with the allowed list above and a job `licenses` in
  `.github/workflows/build.yml` that runs `cargo deny --all-features check licenses sources`, with
  `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-pc-windows-gnullvm` and `x86_64-pc-windows-msvc` as
  targets. Look into every finding by hand; an exception needs its reason beside it.
  *Prove the gate works:* add a GPL-2.0-only crate on a throwaway branch and see it fail.
- [x] **0.3 Do the heavy parts build?** A throwaway crate, never merged, with `slint` (the features in `Cargo.toml`),
  `tract-onnx` 0.22, `tract-linalg` 0.23 with `multithread-mm`, `rusqlite` (bundled) and `ring`. Build it for
  `gnullvm` on `windows-latest` and on the PC, and open an empty window. List the DLLs it asks for (`llvm-objdump -p`): no
  `vcruntime140` and no `msvcp140`. If something doesn't build, the same with MSVC, and the fallback is used.
- [x] **0.4 Does video draw?** In the same crate: `set_rendering_notifier` gives `GraphicsAPI::NativeOpenGL`, and mpv's
  render interface draws one frame into a texture, as `src/player.rs` does.

**Done when** the licence job passes, and a short note below answers 0.3 and 0.4 and says which target it is.
**Stop and think again if** `tract` doesn't build (no faces or searches) or OpenGL isn't offered (video would have to be
drawn in memory, which `player.rs` can already do, only slower).

**Done on 2026-12-29** on one PC: Windows 11 (10.0.22631), Core i7-10710U, Intel UHD graphics. **Nothing stands in the way, and the
fallback with Microsoft's runtime isn't needed.**

| Question | Answer |
|---|---|
| Target | `x86_64-pc-windows-gnullvm`, Rust 1.101.0, llvm-mingw 20261215 (LLVM 23.1.8) |
| Do the heavy parts build (0.3)? | Yes, all: Slint 1.19.1, both `tract` versions with their fast code for Intel and AMD, SQLite, `ring`, `ureq` |
| Microsoft's C++ runtime? | Not asked for: only DLLs that belong to Windows |
| Does the window open? | Yes, drawn with OpenGL (`OpenGL ES 2.0` as Slint asks for it) |
| Does video draw (0.4)? | Yes: mpv drew 129 pictures of a test video into the window in 6 seconds, and ended cleanly |
| Does the AI run? | Yes. The app's own `sky.onnx` at 384 x 384, on one core, in a build for developing: 1.9 s with 0.23, 5.0 s with 0.22, and the same answer |
| Licences (0.2) | The app passes; a package under GPL-2.0-only is stopped. `BSL-1.0` was added (the FSF lists it as compatible), and an exception for `webpki-roots` |

**Still open:**
- Only tried on this PC. The job on GitHub and the build on `windows-latest` run once there's a repository to push to.
- A first build of the optimised AI packages takes about 13 minutes on this PC; after that they're kept.
- The mpv used here was a ready-made one (`shinchiro/mpv-winbuild-cmake`, 20261210), for this test only. Trap 3 still holds for
  what's shipped.

How to get the tools, and to use them: `AGENTS.md`. The throwaway programs aren't kept.

## Stage 1: the core library (small; where it lives is decision 1)

- [x] **1.1 Folders.** `config_home()`, `data_home()`, `cache_home()` and `home()` keep their signatures. `XDG_*` still wins
  where it's set, so tests can use a sandbox.

  | | Windows |
  |---|---|
  | `home` | `%USERPROFILE%` |
  | `config_home` | `%APPDATA%` |
  | `data_home` | `%LOCALAPPDATA%` |
  | `cache_home` | `%LOCALAPPDATA%\DriveDeck\cache` |

- [x] **1.2 `rename_noreplace(from, to) -> io::Result<()>`.** `MoveFileExW` with no flags. Two errors have to look the same everywhere, because `carry` in `storage/files.rs` acts on them:
  `AlreadyExists`, and `CrossesDevices` for another drive.
  Tests: `a_taken_name_is_never_replaced` (both files keep their content), `a_free_name_is_taken`.
- [x] **1.3 Private files.** `create_private_dir`, `atomic_write` and `Account::keep`: modes on Unix. On Windows the folder
  takes over the rights of the user's profile; `atomic_write` keeps no mode there.
- [x] **1.4 Language.** `i18n::language()` asks `GetUserPreferredUILanguages` (the languages Windows itself is
  shown in, not the one for dates and numbers) when none of the variables is set. Test the pure part: `"de-CH"` gives `de`, `"pt-BR"` gives `pt_BR`, `"zh-Hans-CN"` gives `zh_CN`.
- [x] **1.5 Sign-in client.** `signin::client()` returns `Client::Missing` on Windows.

**Done when** the core's tests pass on both systems.

**Done on 2026-12-29**: the library is changed in DriveDeck's own repository, and Photos takes it from there as before. On Windows all its tests pass (six more need a Nextcloud server: stage 5). For Linux they
were run on Ubuntu 26.04, and pass. DriveDeck builds and passes with the changes, too.

## Stage 2: it opens (medium)

- [x] **2.1 CI.** A job `check-windows` runs `cargo clippy --locked --all-targets -- -D warnings` and `cargo test --locked`. It may
  fail until the end of this stage, and is required from then on.
- [x] **2.2 Split the desktop modules.** `clipboard` (with `clipboard_x` as part of its Linux side), `blur`, `bright`, `shine`,
  `watch`, `desktop`, `update` and `need`. Until its stage comes, the Windows side answers "not here":

  | Function | Answer |
  |---|---|
  | `Blur::new`, `Clipboard::new`, `bright::room`, `shine::start`, `update::way` | `None` |
  | `shine::can`, `shine::place`, `bright::wide`, `bright::changed`, `bright::put`, `desktop::blur_possible`, `desktop::blur_on` | `false` |
  | `watch::start`, `bright::place`, `bright::end`, `shine::end`, `shine::peak` | nothing |

  `bright::layer` and `bright::meaning` have Wayland types in their signatures and are only used by `shine`: they become
  Linux-only. Pure code (`bright::cut`, `Place`, `Sheet`) stays shared.
- [x] **2.3 Library keys.** In `src/storage/mod.rs`: `pub fn key(rel: &Path) -> String`, the parts joined by `/`. Use it
  wherever a relative path becomes text: `as_prefix` and `list` in `sources.rs`, `Watch::add`, `changes.rs:1299`,
  `online.rs:617`, `share.rs:49`, `app.rs:4120` and `files.rs:666` and `685` (where those become text).
  Tests: `keys_have_slashes_everywhere` (`Trips/North/a.jpg` built with `Path::join`), and
  `a_left_out_folder_stays_out` run on Windows.
- [x] **2.4 Real paths.** `pub fn real(p: &Path) -> PathBuf` in `src/storage/mod.rs`, made with `dunce::canonicalize`, replaces
  every `canonicalize` outside `shot.rs` and the AppImage code.
  Test (Windows): `a_real_path_has_no_prefix`.
- [x] **2.5 Pickers and links.** `pick_folder`, `pick_photos` and `pick_photo` return `std::io::Result<…>` in place of
  `zbus::Result<…>`. Windows uses `rfd`. `open_link` uses `ShellExecuteW`; new `open_bin()` takes the place of
  `open_link("trash:/")`; `show_in_file_manager` uses `SHOpenFolderAndSelectItems`. `pictures()` and `downloads()` ask
  `SHGetKnownFolderPath`, because OneDrive's backup often moves Pictures into its own folder.
- [x] **2.6 The OneDrive folder.** `pub fn synced_folders() -> Vec<Synced>` in `src/storage/onedrive/`, with
  `pub struct Synced { pub name: String, pub root: PathBuf }`. On Windows it reads `UserFolder` and `DisplayName` of each key in
  `HKCU\Software\Microsoft\OneDrive\Accounts`, and passes by those with no `UserFolder` (there are such keys on a PC with only
  a personal account) or whose folder isn't there. On Linux it's empty.
  - The empty first page and Options offer **"Show my OneDrive folder"** beside "Show my Pictures folder". It's added with
    `sources::add_folder`, like any other. Pictures inside it doesn't show twice: `sources::chosen` sees to that already.
  - `synced_by` finds these folders too, so that `app.rs:4468` and the question before deleting (`app.rs:5297`) know that
    OneDrive deletes it everywhere. They have no account's settings: `ClientConfig` isn't asked about them.
  - `share::spots` still finds no account, so links to share aren't offered.

  Tests: `a_key_without_a_folder_is_passed_by`, `pictures_inside_onedrive_shows_once`,
  `deleting_in_the_onedrive_folder_says_every_device`.
- [x] **2.7 What isn't offered yet.** Two switches in `src/storage/mod.rs`, both false on Windows and true on Linux:
  `pub const NEXTCLOUD: bool` (true from stage 5) and `pub const ONEDRIVE_SIGN_IN: bool` (stage 7). With both off, "Add an
  account…" is hidden in both places in `ui/app.slint`. "Sync with your other computers" goes with the second. The unit tests of
  both services run on Windows from the start, so their code can't go stale meanwhile.
- [x] **2.8 The rest that doesn't compile.** `read_exact_at` becomes a small shared function (`seek_read` in a loop on
  Windows). `motion::video` returns a `tempfile::NamedTempFile` on Windows, and `play_motion` plays its path. `stand_back` uses
  `SetThreadPriority`, `on_battery` uses `GetSystemPowerStatus`. `HOME` is read through `core::home()`, and random bytes come
  from `getrandom`. `copies.rs` tells two names of one file apart by device and inode: on Windows by `real`. `posix_fadvise`
  in `metadata.rs` is a hint for Linux only. `online.rs` and `online/nextcloud.rs` make their folders with
  `core::create_private_dir`.
  Tests: `a_password_can_be_set_and_opens` on both systems, `a_report_never_has_the_home_folder` with a Windows path.
- [x] **2.9 No console window** on Windows: `windows_subsystem = "windows"`. `--scan`, `--check`, `--version` and
  `--forget-password` attach to the console they were started from, or they would print nothing.
- [x] **2.10 Tests with Linux paths.** 36 lines in the tests name paths like `/tmp` or `/c/one`. Use `tempfile` where files are
  really touched, and mark the tests of Linux-only code `#[cfg(target_os = "linux")]`. No other test may be switched off.

**Done on 2026-12-29** on one PC, with 72 made-up photos. What turned out different from what's planned above:
- The tests found five things that compile and are wrong on Windows, all put right: a file's date can only be changed when it's
  opened for writing (so what was looked at last didn't count as that, and map pictures never as new), the same for `sync_all`,
  "trips" finds "Trips" (so the wrong spelling was kept), and two names of one file counted as two copies.
- `share::spots`, `metered`, copying and watching aren't there yet, as planned. Dropping files on the window comes through Slint.
- Keeping the screen on needs one call of Windows' own, so `keepawake` isn't used.
- Linux: all tests pass there (run on Ubuntu 26.04). `check-windows` hasn't run on GitHub yet.

**Done when** all jobs pass, and on a real Windows PC the app opens, a folder can be added, and its JPEG, PNG, WebP, TIFF and
GIF photos show in the timeline and can be opened. **Use a folder with copies only,
not the OneDrive folder:** the safety work is stage 3.

## Stage 3: safe with real photos (medium). The preview

- [x] **3.1 Files that are only online.** `pub fn is_placeholder(m: &std::fs::Metadata) -> bool` in `src/storage/files/`. On
  Windows `file_attributes()` has
  [`RECALL_ON_DATA_ACCESS`](https://learn.microsoft.com/en-us/windows/win32/fileio/file-attribute-constants)
  (`0x0040_0000`), `RECALL_ON_OPEN` (`0x0004_0000`) or `OFFLINE` (`0x1000`). On Linux it's always `false`.

  A photo that's really on the PC is used straight from the OneDrive folder, with no copy and no download. One that's only
  online stays in the timeline with its name, size and date, and background work passes it by:
  - `scan::read` returns an error, so the scan keeps what it knew and tries again next time, as it does today
  - `glance::small`, `whole` and `bigger` say `Glance::Later`
  - `thumbs::large` returns `None` without noting a failure
  - the sums in `copies.rs` skip it

  Opening the photo lets OneDrive download that one, because someone asked for it. For a whole folder there's Explorer's
  "Always keep on this device"; Photos notices once the files are there.
  Tests: `a_placeholder_is_never_read` with a stand-in for `is_placeholder`, for each of the four places. **By hand, with a
  folder of 50 online-only photos: after a full scan with People and both searches on, all 50 are still online-only.**
- [x] **3.2 Small pictures of those.** Windows can show a thumbnail of an online-only photo. Ask for it with
  `IShellItemImageFactory` and `SIIGBF_THUMBNAILONLY`, and use it in the timeline only. *Try it first:* the file's attributes
  have to be the same before and after, for 50 photos. If they aren't, or it's unreliable, show the photo's name on an empty
  tile and leave this out.
- [x] **3.3 Recycle bin.** `trash`, `restore`, `trashed` and `home_trash` keep their meaning; `Trashed`'s private part differs.
  `trash::delete`, then the item is found again with `os_limited::list` by its original path and newest date; `restore` moves
  it with `place`, so a taken name still gets a number.
  - Check first that the drive has a bin: network and many USB drives don't, and Windows would then delete for good. Refuse
    in that case, and say so.
  - **An online-only photo isn't deleted from Photos.** It has nothing to put in this PC's bin, so Undo couldn't bring it back.
    Say so, and offer to open its folder in Explorer.
  - Up to 16 photos are deleted at once (`changes::delete`): do it one after the other on Windows if the bin mixes them up.

  Tests: `a_deleted_photo_comes_back`, `it_comes_back_beside_one_that_took_its_name`,
  `without_a_bin_nothing_is_deleted`, `one_thats_only_online_is_refused`.
- [x] **3.4 Moving and writing over.** `carry` and `write_over`; `same_notes` has nothing to carry on Windows at first. A file
  that's open elsewhere (`ERROR_SHARING_VIOLATION`), often because OneDrive is just uploading it, is tried again for two
  seconds. Then it gives a plain sentence, and leaves no `.~photos-…tmp` behind. OneDrive must not upload that temporary file
  either: see by hand whether it does, and if so write it in `cache_home` when that's on the same drive.
  Renaming and moving an online-only photo inside the OneDrive folder must not download it; `carry` never copies one.
  Tests: `a_file_in_use_stays_as_it_is`, `a_placeholder_is_never_copied`.
- [x] **3.5 Folders to stay out of.** `list` and `watch` pass by anything hidden or marked as system, as they do for names with a
  dot. Test: `hidden_folders_are_left_out`.
- [x] **3.6 Watching.** `notify` behind the same `watch::start(sources, changed)`. The waiting (3 s of quiet, 60 s at most, 10 s
  for a drive that's away) moves into shared code that takes plain events, so both systems have the same tests. When `notify`
  says that events were lost, everything is looked at again. A photo that became online-only, or came to the PC, counts as a
  change.

**Done on 2026-12-29** (3.2 later that day, together with stage 5): built, and tried in the window with made-up photos: deleted, listed after a restart, put back
as it was (content, date, folder), and a photo that came from outside showed by itself. All tests pass on Windows. What turned
out different:
- `trash` 5.4.2 only ever recycles: where there's no bin, or the file is too big, it leaves the file and says so. Where a deleted
  file lies is read from the note Windows keeps beside it (`$I…`), not through `os_limited`: that's quick with many at once.
- **Files that are really only online:** `tests/online_only.rs` is a small sync program itself, with Windows' own interface (cfapi). It
  makes fifty of them and counts what's fetched: nothing by the scan, small pictures, People's and the searches' looks, another
  name or another folder; and exactly one when one is opened. With the check taken out of the scan, it fails, as it should.
- The waiting in `watch` isn't shared with Linux: its loop is built around `poll`, and stays as it was. Both have the same tests.
- A folder being watched can keep a USB stick from being ejected while Photos is open. To be looked at in stage 6.
- **A real, synced OneDrive folder** with fifty made-up photos: Photos says "On OneDrive and this PC" and that deleting goes for every
  device; deleted and undone, all were as before. (With "Files On-Demand" off every file is really there, and Explorer has no "Free up space".)
- **3.2, with OneDrive's own online-only files:** fifty made-up photos, freed up. Windows gives a small picture of each (`src/engine/only_online.rs`): the
  first time it says "on its way" (`0x8004B205`), a few seconds later it's there. All fifty were still only online after it, with nothing of them on the
  drive. The timeline shows them; opening one fetched that one and no other.
- **When they were taken** is inside the file, so such a photo stood under the day the file last changed. Windows knows it all the same
  (`System.Photo.DateTaken`), tried with twelve photos from July 2019: they're under their day now, and still only online. OneDrive's program
  makes the camera's time into the world's with the offset of today: in winter, summer photos are an hour off, so Photos takes it back with the
  same offset. One of twelve had no date at the first try. So Photos asks up to three times, one time per scan, after everything is shown.
- **Where they were taken, and the camera, Windows doesn't say.** So photos that are only online aren't on the Map, and People and the searches in
  photos leave them out. OneDrive's servers know the place: that would take the sign-in of stage 7, which stays where it is in this plan.
- Linux: all its tests were run on Ubuntu 26.04, for this stage and the ones before. The window hasn't been looked at there.

**Done when** all of that holds on a PC with a real, synced OneDrive folder. **The preview (unsigned zip):** folders on the PC
and the OneDrive folder; no Nextcloud, no HEIC and no video. The app already says when a kind can't be shown; `need::help` gets
a text of its own for Windows. If many of the photos are HEIC from an iPhone, do 4.1, 4.2 and libheif's part of 4.4 before it.

## Stage 4: HEIC, video and RAW (medium)

- [x] **4.1 Finding them.** `src/engine/lib_file.rs`: `pub fn open(system: &[String], ours: &str) -> Option<libloading::Library>`. On Windows
  it looks **only** in the app's own folder (`lib`), by whole path, so a planted DLL elsewhere is never loaded. Linux as now.
- [x] **4.2 HEIC.** Read the file ourselves and hand it over with `heif_context_read_from_memory_without_copy`, so Windows'
  path rules (letters beyond ASCII, more than 260 characters) don't matter. The bytes have to outlive the context.
- [x] **4.3 mpv.** Paths as UTF-8 on Windows. `setlocale(LC_NUMERIC, "C")` with Windows' own number for it. The
  `ffmpeg` program is only used by tests, so it's needed on the CI machines and never shipped.
- [x] **4.4 Building the libraries.** `packaging/windows-libs/build.sh`: a script with pinned versions and checksums for libheif with libde265 and
  dav1d, libmpv with FFmpeg, and LibRaw. It writes `BUNDLED-LIBRARIES.txt` and the source archive (traps 2 to 5), and builds with
  llvm-mingw, so the libraries don't need Microsoft's runtime either. CI looks
  at FFmpeg's configure line and fails on `--enable-nonfree`.

**Done when** `drivedeck-photos --check` says yes to all four kinds on a fresh system, and an iPhone's HEIC, an AVIF, a RAW file
without a big preview, an HEVC video and a Live Photo all show. The path tests use `C:\Fotos\Zoë 日本\…` and one path of more
than 260 characters.

### Done on 2026-12-29

`drivedeck-photos --check` says yes to all four kinds with the folder `lib` beside the program, and no to all four without it, on a `PATH`
with nothing but Windows in it.

**The libraries**, built on Linux from their own sources by one script, in five minutes, and once more from an empty folder:

| File | Size | What's in it |
|---|---|---|
| `libheif.dll`, `libde265.dll` | 5.3 and 1.6 MB | HEIC and AVIF, decoding only: no x265 |
| `libraw_r.dll` | 1.6 MB | RAW |
| `libmpv-2.dll` | 37 MB | mpv, FFmpeg (LGPL, nothing non-free), and what they need |

(Since January 2027 `libde265.dll` is gone, and FFmpeg has no HEVC decoder: see [windows.md](windows.md).)

They ask for no DLL but Windows' own; the script checks that, and FFmpeg's configure line. FFmpeg's program is built along for the tests and not
shipped. The sources, 97 MB, belong beside each release.

**Tried, on Windows 11:**

- `tests/formats.rs`: HEIC, AVIF, a video and a RAW photo (made up, without any preview in it) from an ordinary folder, from
  `Zoë 日本 – Ünï`, and from a path of more than 300 characters. Damaged HEIC files do no harm.
- In the window: HEIC of 12 megapixels with its moving part (Live Photo), HEVC with 10 bits, H.264, AV1, VP9, and a video that was filmed
  upright. HEVC and H.264 play.

**What was found out:**

- One word of mpv's build description had to be changed: decoding on the graphics card needs a file that it otherwise only takes along with its own
  Direct3D output. `BUNDLED-LIBRARIES.txt` says so.
- LibRaw's own build makes no DLL with this compiler, so the script links it.
- A shell function that's called as `f || …` goes on after an error inside it: the first build looked finished and wasn't.

**Not tried:** photos and videos from a real iPhone, and a RAW file of a real camera (the site with free ones, raw.pixls.us, didn't answer).
All of these were made up here. Nor the CI job that builds the libraries, nor a PC without a graphics card.

## Stage 5: Nextcloud (medium)

Its code is shared and speaks to the server the same way on every system. What's Linux-only is around it: certificates, the
password, names of files, and the tests' surroundings. Nobody here has a Nextcloud, so it's tried on a throwaway server with
made-up people and photos. It needs server version 33 or newer, as on Linux.

- [x] **5.1 The test server.** Split `tools/nextcloud-server.sh`: `up` starts the server, makes its people and writes what the
  tests need (`account.json`, `dated.jpg`, `clip.mp4`) into `.testlib-nextcloud`; `test` runs the nine tests. New
  `tools/windows/nextcloud-tests.ps1` does the second part on Windows, with the same variables. `up` runs in WSL with Podman; Windows
  reaches it at `127.0.0.1:8095`, the only kind of address the tests take. Without WSL: any Linux machine, through
  `ssh -L 8095:127.0.0.1:8095`. `occ` in `tests/nextcloud.rs` runs the command in `DDP_OCC` with `sh -c`: on Windows it
  has to use `cmd /C`, and the command is `wsl podman exec …`, or the same through `ssh`.
- [x] **5.2 Certificates.** `authorities()` in the core's `trust.rs` adds Windows' trusted authorities through
  `rustls-native-certs`. Without it, a server at home whose authority was added to Windows would be turned down. A certificate
  that isn't trusted is still shown with its fingerprint and asked about.
  Tests: `windows_authorities_are_there` (more than the built-in ones), and by hand a server with a certificate of its own.
- [x] **5.3 The password.** In the core, `secret::seal(&[u8]) -> io::Result<Vec<u8>>` and `secret::open(&[u8]) ->
  io::Result<Vec<u8>>`: on Windows `CryptProtectData`, tied to the Windows user; on Linux as it is now, in a file only its
  owner can read. `Account::keep` and `read` use them; `read` also takes a
  plain one, as the test server's script writes it, and `keep` then seals it. It needs no new library, and unlike Windows' Credential Manager it has no
  limit of 2,560 bytes. A password that can't be opened (the folder was copied to another PC) means signing in again, with a
  plain sentence.
  Tests: `a_kept_account_comes_back`, `the_password_isnt_in_the_file`, `a_file_from_elsewhere_asks_to_sign_in`.
- [x] **5.4 Connecting.** `NEXTCLOUD` becomes true. With Nextcloud as the only choice, `connect::choose` goes straight to the
  server's address. Signing in happens in the browser (`open_link`), as on Linux; the app never sees the person's own password.
- [x] **5.5 A folder that Nextcloud's own app syncs.** `synced_folder` finds it in `%APPDATA%\Nextcloud\nextcloud.cfg` through
  `config_home`; test it with a Windows path (`C:/Users/Zoë/Nextcloud`). That app can keep files online-only too, as OneDrive
  does, so 3.1 counts here as well. For those, the small picture comes from the server (`glance::from_online`) and not from
  the file.
  Test: `an_online_only_file_uses_the_servers_picture`.
- [x] **5.6 Names Windows can't have.** A server may hold `10:30.jpg`, `CON.jpg`, `Trip.` or both `A.jpg` and `a.jpg`. They show, open
  and can be edited; the server's names stay as they are. Only a copy on the PC (cache, "Save a copy", the copy kept before
  deleting) gets a name Windows takes, through one function: `files::local_name(name: &str) -> String`.
  Tests: `names_windows_cant_have_get_another`, `two_names_that_differ_in_capitals_stay_two`.
- [x] **5.7 All of it.** The nine tests pass on Windows against server versions 33, 34 and 35. Then by hand: connect, list,
  search, open, upload a photo and a big video with the network cut halfway, rename, move, heart, share, delete, undo, sign out.
  A CI job runs them on Linux; on Windows they're run by hand before each release, unless WSL works on GitHub's runners.

**Done when** 5.7 holds, the Linux tests against the same server still pass, and an account that was connected survives a
restart of the app. The release notes say that it was tried with a test server only: **find one or two people who use Nextcloud
on Windows before the first release**.

### Done on 2026-12-29

All nine tests pass on Windows against throwaway servers of versions 33, 34 and 35, in Podman on a Linux PC; on Linux against 35, and against 34 before these changes. Windows reaches the server
through `ssh`, which `tools/windows/nextcloud-tests.ps1` sets up for as long as the tests run.

- **The password** is sealed by Windows for its user (`secret.rs` in the core). If it can't be opened, because the folder came from another PC, the
  account stays, and the server's first answer leads to "Connect it again".
- **Certificates:** Windows' own authorities count too. The files where Linux keeps them aren't looked for on Windows: there, anybody
  could make a `C:\etc`.
- **Names Windows can't have** matter most where a copy is kept before a photo is changed: `10:30.jpg` would have become a hidden part of
  a file called `10`. All such places use `files::local_name`.
- **Online-only files in a folder that Nextcloud's app syncs** show the server's picture, found by going down the account's list folder by folder.
  Nextcloud's app itself wasn't tried, only files made the same way.
- What a server can't draw (HEIC, AVIF, videos) Photos draws itself, with the libraries of stage 4.

**By hand, on 2026-12-30,** in the window of the installed Photos, with Nextcloud 34 and a made-up person: connected through the browser, listed, searched, opened, renamed, moved
into a new folder, hearted, shared (the link gives the photo), deleted, and undone, each checked on the server. A video of 299 MB went on by itself where it had stopped, after the
line was cut at 63 MB for half a minute, and is the same there, byte for byte. The account is there after a restart, with its password sealed; after "Disconnect" the
sign-in is gone on the server too, and all files are still there.

**Not tried:** a server with a certificate of its own. **Known:** a photo right in the top folder whose name begins with
one letter and a colon ("a:b.jpg") isn't shown on Windows.

## Stage 6: a Windows release (medium)

- [x] **6.1 Clipboard and dropping.** `arboard`: pictures (the PNG is decoded first, on a thread), files and text, both ways.
  Dropped files already come through `on_winit_window_event`, which Windows sends as X11 does.
- [x] **6.2 Small things.** `glance::metered` with `INetworkCostManager`; the `.ico` and version details in the program file; `report.rs` names the system.
- [x] **6.3 Installer.** `packaging/windows/installer.nsi`, for one user, so no administrator is needed. Start menu, uninstaller
  that leaves the library and settings alone, "Open with" without taking over any file type. The runtime steps only if the
  fallback is used.
  `LICENSE`, `THIRD-PARTY.md`, `BUNDLED-LIBRARIES.txt` and a `cargo-about` list are installed too.
- [x] **6.4 Updates.** `Way::Installer`: download, check against `SHA256SUMS.txt` as now, start it, and close Photos.
  In a fork, `update::PAGE` and the address in `read_release` have to change, or it would offer upstream's releases.
- [x] **6.5 Release job.** Build, sign if decided, install on a fresh runner, run `--check`, open the window and take a picture, as
  `smoke-test.sh` does. A script fails the build when a Microsoft runtime DLL is in the package, or
  when a program or DLL in it asks for one (unless the fallback is used).

**Done when** someone without Rust can install it, use it, update it and remove it on a clean Windows 10 and Windows 11
**that never had the Visual C++ runtime**.

### Where it stands on 2026-12-30

**The installer** (`packaging/windows/build.sh`): 61 MB, 147 MB once it's installed, for one user and without an administrator. Tried on Windows 11, into a folder of its own: installs,
Photos opens, an update waits until Photos is closed and opens it again, and taking it away leaves the library and what else is in the folder. It's in 16
languages, and refuses a PC it isn't made for.

- **One for x64 and one for ARM64.** Both are built on x64, and so are their libraries (`ARCH=aarch64` for the script on Linux). The x64 one is meant to run on Windows 11
  with an ARM processor as well; Windows 10 there can't do that. Both were installed and opened on GitHub's Windows 11 machine with an ARM
  processor: all four kinds are there, and the timeline shows.
- **The clipboard** goes both ways with text, files and pictures. A picture that's ready only after something newer was copied doesn't take its place.
- **Updates:** an installed Photos looks for `DriveDeck-Photos-<version>-<arch>-setup.exe`, compares its sum, starts it and closes. Until a release has such a file, it says nothing.
- **Licences:** a list of all Rust libraries with their texts is made from the packages themselves (`licences.pl`), without `cargo-about`. NSIS is used with zlib.

**What GitHub's machines found**, the first time the jobs ran there:

- **Undo didn't find photos in the Recycle Bin when their folder can be reached in two ways**, through a short name such as `RUNNER~1` or a link. The photo was in the
  bin, but Photos said it wasn't there any more. Put right in stage 3, with a test that uses a link.
- Git for Windows changes line ends, and a test and the shell scripts don't take that: `.gitattributes` keeps them the same everywhere.

**Open:** a real release hasn't been made: the job for it only runs for a tag, and an update from GitHub can only be tried after that. The installer isn't signed, so
Windows warns. Windows 10 wasn't tried, nor a PC that never had the Visual C++ runtime: GitHub's machines have it, and only the check of what each file asks for says that
it isn't needed. HEIC and HEVC through Windows' own decoder on a real PC (windows.md says how to try it).

## Stage 7, optional: OneDrive sign-in (medium)

**Only worth it for** links to share, previews of online-only photos from OneDrive itself, its online recycle bin, or an account
that isn't synced to the PC. Everything else works through the synced folder.

**What registering costs:** nothing for the registration itself or for the free level of Microsoft's directory (Entra ID). It
does need [an Azure account with an active subscription](https://learn.microsoft.com/en-us/entra/identity-platform/quickstart-register-app),
which is free to open; check before relying on it that the registration can still be managed when the trial has ended. Use an
account of the project, not an employer's: the registration belongs to the directory it's made in.
For *work and school* accounts elsewhere, Microsoft stops people from agreeing to new apps whose publisher isn't verified.
[Verification is free too](https://learn.microsoft.com/en-us/entra/identity-platform/publisher-verification-overview), but has
conditions of its own. So start with personal accounts only.

- [ ] **7.1 Registration** as a public desktop client with `http://localhost` as its redirect, as Microsoft
  [describes](https://learn.microsoft.com/en-us/entra/identity-platform/scenario-desktop-app-configuration). Don't borrow the
  Linux client's id for a sign-in of our own. A public client has no secret, so nothing in the source has to be hidden.
- [ ] **7.2 Sign-in in the core.** Authorization code with PKCE in the system's browser, answered on `127.0.0.1` at a free port,
  with `state` checked and a time limit. It offers what `SignIn` offers now (`page`, `ended`, dropping it calls it off), so
  `app/connect.rs` barely changes. `graph::token` and `onedrive::renew` take the client id from the account's folder,
  because a refresh token only works with the id it was made for.
  Tests with a pretend Microsoft, as `tests/sign_in.rs` has: done, called off, wrong `state`, refused, too late.
- [ ] **7.3 Secrets.** The refresh token is kept with `secret::seal` from 5.3. Linux stays with its files, which DriveDeck and the
  `onedrive` client share.
- [ ] **7.4 One account, not two.** Signing in to the account whose folder is shown already joins the two: the folder becomes
  that account's `root`, as with DriveDeck's accounts on Linux, and no photo shows twice.

## Stage 8, waiting for someone with a Mac: macOS (large)

GitHub's runners can compile and test, but nobody should be given an app that no one here has seen run. What's known so far:

- `renamex_np` with `RENAME_EXCL`; `~/Library/Application Support` and `~/Library/Caches/DriveDeck`; `rfd`'s dialogs have to be
  opened on the window's thread; online-only files have `SF_DATALESS` (`0x4000_0000`) in `st_flags`.
- `setpriority(PRIO_PROCESS, 0, …)` in `people.rs` compiles, but slows down the *whole app* there.
- `Photos Library.photoslibrary` looks like an ordinary folder. Changing anything in it can damage Apple Photos' library: never
  list, watch or add it.
- Deleting: `NSFileManager.trashItemAtURL`, because it says where the file went; the `trash` crate doesn't pass that on.
- Opening a photo from Finder arrives as an event, not as an argument. Cmd takes the place of Ctrl.
- `é` can be one character or two in names: compare them in one form (NFC).
- Without a paid Apple developer account, macOS blocks the app until it's allowed by hand. Replaceable LGPL libraries need the
  `com.apple.security.cs.disable-library-validation` entitlement. A DMG, not Apple's store (trap 6).

## Stage 9: polish, each by itself (large)

- **Blur:** Mica or acrylic on Windows 11 (`DwmSetWindowAttribute`). Small, and worth it.
- **HDR photos and video:** needs a layer of its own (DirectComposition and scRGB) and a new way for mpv to draw. Large. Until
  then HDR is toned into the window, as on Linux desktops without it.
- **ARM Windows**, tags and stars as Explorer shows them.

---

## Order and size

```
0 find out ─ 1 core ─ 2 it opens ─ 3 safe = PREVIEW ─ 4 HEIC, video ─ 5 Nextcloud ─ 6 Windows release ─ 9 polish
                                                                      └─ 7 OneDrive sign-in (optional), 8 macOS (needs a Mac)
```

The smallest thing worth having is **stages 0 to 3**: Photos on Windows for the folders on the PC and the synced OneDrive folder.
Stage 2 has the most changes, stage 3 the most risk, and HDR in stage 9 the most work for the fewest people.

## What's most likely to go wrong for someone using it

| Case | What should happen | Task |
|---|---|---|
| A OneDrive folder with online-only photos is added | Nothing is downloaded until a photo is opened | 3.1 |
| A photo in the OneDrive folder is deleted | Photos says first that it goes from every device | 2.6 |
| A photo is deleted that's only online, or on a drive without a recycle bin | Refused, with the reason | 3.3 |
| A photo is edited while OneDrive or another program has it open | The original stays, and the app says why | 3.4 |
| A Nextcloud server at home has a certificate of its own | It's shown and asked about, or trusted if Windows does | 5.2 |
| Paths with accents, Japanese, or more than 260 characters | Every kind of file opens | 4.2, 4.3 |
