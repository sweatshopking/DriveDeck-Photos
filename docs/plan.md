# DriveDeck Photos — plan (agreed 2026-12-22)

A photo library, viewer and editor for your cloud photos: its own optional app beside DriveDeck, in its own repo.
The look is fixed by the approved mockups in `docs/mockups/` (five screens, drawn by Slint itself so the app can match them exactly).

## Shape
- **Two repos, one shared core.** The DriveDeck repo becomes a Cargo workspace: DriveDeck builds exactly as now, and a
  `drivedeck-core` crate holds the parts that have nothing to do with DriveDeck's screens: accounts, config,
  Microsoft Graph, D-Bus, sharing, local folders, translations. This repo depends on `drivedeck-core` from the DriveDeck
  repo at a released tag, so both apps use the same accounts. Photos' heavy dependencies (video, maps, database)
  never reach DriveDeck's binary.
- **Packages:** `drivedeck-photos` for Arch, deb and rpm, plus its own AppImage (which bundles libmpv).
  It is optional. DriveDeck offers it with a one-time "What's new" window (pictures, explainer,
  "Get DriveDeck Photos"), shown once per user and openable again from Help.
- **Linked into DriveDeck when installed:** DriveDeck spots it and swaps "Get DriveDeck Photos" for "Open Photos" in the
  panel, the window and the tray menu, and adds "Open in Photos" to picture files and folders. Accounts are shared.

## Storage: one layer, several services
A `Storage` trait: list + watch changes, thumbnails, metadata, move/rename, delete to the service's own bin, restore,
keep the original as a version, upload an edit. Every provider says which of these it supports (`caps()`); the screens
offer only what the current one can do.
- **OneDrive:** DriveDeck's sync folder for files; Graph for the recycle bin, versions and online-only items.
- **Nextcloud:** WebDAV for files; its trash bin and versions endpoints; the Nextcloud sync folder when present.
- **Google Photos:** only what Google still allows apps since 2025-03: upload/back up and manage what we uploaded, the
  Picker to choose photos and copy them in, and a one-time Google Takeout import (dates, places, albums kept).

## Library engine (from Fotema's `core/`, GPL-3.0-or-later like DriveDeck)
SQLite database (scanner, metadata, thumbnails cache), timeline queries, albums. Trimmed of its GTK pieces.
Metadata read on import: date and time taken (with time zone), GPS + place name, camera, lens, exposure, size, HDR kind.
They drive the timeline, search and the map.

## Screens (as in the mockups)
Library (justified rows by day, the time ribbon with month counts and a lens, the selection bar), Viewer (glass details,
real OpenStreetMap map, the film strip), Folders (the service's folders as photo stacks; any folder opens as its own
timeline), Albums, People (empty slot until faces), Recycle bin, Editor (crop + straighten dial, light/colour rulers,
filters, markup, numbered steps), the Delete question. Glass = a blurred copy of what's behind, made in Rust.
Animation: the selection bar growing out, view changes, the viewer opening from its tile.

## Editing, ready for AI
An edit is a list of steps (`crop`, `straighten`, `exposure +0.3`...), never baked in until Save; each can be taken
back. Save writes the result to the service and keeps the original as a version (OneDrive/Nextcloud). AI later = more
step kinds (object removal, sky, auto-enhance, smart crop) through a provider trait, and a background job queue.

## Formats
JPEG, PNG, WebP, GIF, TIFF, BMP (`image`), HEIC/AVIF through the system libheif (loaded at run time), RAW later.
**HDR:** Ultra HDR JPEG gain maps, HEIF/AVIF HDR (PQ/HLG): shown correctly toned on today's screens, and the HDR data
always kept when editing. Brighter-than-white display on HDR screens is a later step (its own GPU view).
**Video:** played in the app with mpv's library (libmpv), looked for when a video is first opened; packages recommend it.

## Deleting
Many at once: one question that says where they go ("the OneDrive recycle bin and this PC's trash, on every device;
back for 30 days"), then an Undo bar. Nothing is ever removed for good by Photos itself.

## Later
**Faces: many wrong matches, worst between Black people (josh 2026-12-22; "can do this later").** What's known:
- InsightFace's models (buffalo_l, by far the best published scores): "non-commercial research purposes only", so not clearly ours
  to use. AuraFace (Apache-2.0, 260 MB): published scores about the same as SFace's (LFW 99.65 / 99.60, CPLFW 90.9 / 91.05).
- Next: measure wrong matches per group on FairFace (one photo per person, so every match is wrong; CC BY 4.0,
  huggingface HuggingFaceM4/FairFace 0.25 validation) and right ones on LFW, with `numbers_of_a_list` (faces.rs); then choose
  the model and `SAME`/`ONE` (people.rs) by the worst group, not the average. Unsure = leave apart. Never josh's photos.
Faces/People (local AI models, downloaded on first use), RAW, brighter-than-white HDR.

## It has to just work (check all of this before the first release)
On a clean machine, with nothing set up by hand:
- KDE new and old, GNOME, X11, and KDE with its blur switched off: opens looking good, no setting needed (glass where the
  desktop blurs, else the photos' own light; it changes over by itself).
- No DriveDeck, no accounts: the first window says what to do, and "Add a folder" is enough to start.
- A system without libheif or a graphics driver: says so in plain words or falls back, never a blank window.
- Everything it needs is in the package or a dependency of it. The world's place list (97 MB): offered in the app.
- Copying photos on GNOME and on X11 (it speaks plain Wayland; X11 says it can't yet).
- Every line of text translated. "Report a bug" in the app. Updates by themselves.

Checked so far (2026-12-22, `packaging/smoke-test.sh`, no graphics driver, no accounts): the .deb on Ubuntu 22.04, 24.04
and Debian 13, the .rpm on Fedora 41 and 43, the AppImage on Ubuntu 22.04. Fedora's own libheif may lack the HEIC decoder
(the viewer says what to install).
Still to do before a release: every text translated (12 languages, once the words settle), updates by themselves, where
the 97 MB place list is fetched from, DriveDeck's "What's new" window (needs a released Photos to point to), real GNOME
and X11 desktops, a review of everything since the last one, and `drivedeck-core` from a released tag.

DONE 2026-12-22 (src/share.rs; never yet tried against the real OneDrive). **Asked for by josh 2026-12-22, next after the video fix:** "photos should also be able to generate a share link": right-click
and the viewer, for a photo, a video or a selection; OneDrive through DriveDeck's own code where it has it. Making a link
lets others see the photo: say so, and only when he presses it.

DONE 2026-12-22 (kept in Photos, table yours.taken_at; the file is never changed; no map to click yet). **Asked for by josh 2026-12-22, after the share link:** "and add a location if one isn't found": where a photo says "No location
saved", an "Add a location" (search a place by name or click the map; for a selection too). Offline place list first.
Decide with him: written into the file (other apps see it) or kept beside it in yours.sqlite.

## Approved by josh 2026-12-22 (this is the order; Nextcloud and Google Photos are left out for now)
1. Finish the line-by-line review (done so far: changes, share, people, need, lookup, settings, files, sources, onedrive, yours,
   library/people, clipboard, desktop, player, place_in, heif, map, report; still: app.rs, editor.rs, the rest of engine/, library/mod
   and scan, places, world, glass, blur, history, layout, search, the .slint files). 2. Smoothness on a huge made-up library.
3. HDR that glows. 4. On this day. 5. Duplicates (exact; alike ones apart). 6. Live/motion photos. 7. Stacks (bursts, RAW+JPEG).
8. Slideshow, one map of all photos. 9. Private place (password; hidden in Photos only). 10. Search by content (off until turned on).
11. Smart albums, albums in albums, album order, stars and tags, save in another size/format, RAW, pets. 12. Better face matching.
13. Updates by itself + place list download. **Every app of josh's needs automatic updates**: DriveDeck and hwsight have an updater
   (hwsight and DriveDeck ask first), Glaze has a plan; check GPU Task Manager. 14. GNOME + X11, copying on X11.
15. DriveDeck: full integration (Open Photos in panel/window/tray, "Open in Photos"), a **one-time notification for existing users**
   that Photos is out, and in DriveDeck's next version the **setup offers to install Photos, ticked by default, can be unticked**.
   Not switched on until Photos is released. 16. Every text in the 12 languages. 17. Second full review, packages, install here.
Downloading the AI models and public test photos for 10-12 is approved. Nothing is pushed or published without his word.

## Order
1. `drivedeck-core` split out in the DriveDeck repo (DriveDeck unchanged, its tests pass). 2. Storage trait + OneDrive provider + scanner/DB.
3. Library + timeline. 4. Viewer + map. 5. Folders. 6. Delete/move/rename with sync + Undo (done through the synced folder and the PC trash; the Recycle bin tab comes with Graph). 7. Editor + HDR kept.
8. Favourites and Albums. 9. Video (thumbnails, playback, locations).
10. Recycle bin page (this PC's trash; OneDrive's own opens on the web; done). 11. Animation pass (done). 12. People (faces; done). 13. DriveDeck link (tray menu: done) + "What's new" +
packages, and the "just work" list above. 14. Last: Nextcloud, Google Photos (josh 2026-12-22: everything else first).

## Tonight's log (2026-12-22/23)
- WHEN ALL WORK IS DONE: `systemctl --user stop claude-awake claude-awake-2` (josh asked for the PC to sleep normally again).
- josh asked: does video play smoothly up to 4K and 8K at 120 fps, and does the graphics card do the work? Answer with a measurement (item 2).
- Item 1 done (eb264d4). Item 2 done: 100,000 photos (tools/make-huge-library.py; DDP_LIB=.testlib-huge DDP_FAST=1 tools/shot.sh says what
  kept the window's thread, "SLOW"): scrolling, stepping, search and headings never hold it; loading 40 ms, twice at the start.
- Video, measured on the RTX 5070 Ti with the app's own settings, drawn off-screen: 4K 120 fps H.264/HEVC 118-119 of 120 pictures a second,
  10-14 % of ONE core (processor alone: 244 %); 8K 60 HEVC 60/s, 9-12 % (processor alone: 1063 %); 8K 120 HEVC 119-120/s, 11-21 %.
  In the app's window: 4K120 13 %, 8K60 12 % of a core. 8K 120 AV1 is more than the card's decoder can do (10/s; no camera makes it).
  8K needs 5.5-8 GB of the card's memory: when a game or a model holds it, 8K drops to 10-20/s (4K needs 2 GB).
- Item 3 built (src/engine/hdr.rs, src/bright.rs): Ultra HDR JPEG, Apple HEIC, PQ/HLG AVIF/HEIC shine through a layer under the window
  (Wayland colour management; KDE, new GNOME). Checked in the test desktop (`DDP_GPU=1 tools/shot.sh x DDP_DESK=1 DDP_ROOM=6 DDP_SHOT_OPEN=0`).
  JOSH TO JUDGE on the real screen: his white is 276 nits and the peak 315, so at full brightness there's hardly room to glow (1.14x); more when
  dimmed. Sample to look at: .testlib/home/OneDrive/Pictures/Camera Roll/hdr-sun.jpg (four squares, each twice as bright). Not yet: HDR *videos*
  (mpv tones them), wide colour (P3) photos without HDR.
- Item 4 done: On this day (src/memories.rs), a row above the timeline; its cross puts it away until tomorrow; Options switches it off.
- Item 5 done: Duplicates (src/copies.rs, src/app/copies_page.rs, ui/copies.slint; Filter menu and Options). Same bytes: extras ticked, never a
  favourite/in an album/the only one in an account. Alike: listed apart, nothing ticked. Checked again right before deleting, at most 800 at once,
  undo works. 100,000 photos: under 5 minutes the first time, seconds after. Made-up twins: tools/make_twins.py.
- Item 6 done: photos that move (src/engine/motion.rs: Google, Samsung old and new, HEIC box; src/together.rs: a Live Photo and its video are
  one, for deleting, moving and renaming too). "Live" in the viewer, or L. Read again on the next scan (metadata version 3: real size, digitized
  time, time from the name, burst and pair names, stars). Not checked on real phone files: josh's S24 can tell (josh only looks, not Claude).
  Test scripts: "wait" is a click at 0,0: it cancels an open question.
- Item 7 done: stacks (src/together.rs, src/app/stacked.rs): bursts by the camera's name or by three quick shots, RAW with its JPEG; one photo in
  the timeline, all of them in albums, people and searches. In the viewer: go through them, choose the one shown, keep only one, show apart (undo).
  Options switches them off.
- Item 8, first half done: the slideshow (src/app/slideshow.rs, ui/slideshow.slint; F5 or right-click): whole screen, photos fade over and grow a
  little, videos play through, 3/5/10 s. Second half: all photos on one map (a "Map" page).
- Item 8 done: the Map page (src/app/map_page.rs, ui/map.slint, `View.across` in src/world.rs): our own map, nothing asked online; pictures with
  counts, drag, wheel, double click, everything in sight; a picture opens the photos of that spot, Escape goes back. 100,000 photos: 7 ms a step.
  Not done: OpenStreetMap's streets there (closest is about 10 km across).
- Item 9 done: the private place (src/private.rs, src/app/private_place.rs, ui/private.slint; tables private and password): right-click "Hide in
  the private place", a lock beside "New album" and in Options. Hidden from every page, search, map, people, duplicates and the recycle bin; any
  other page closes it. The window says plainly that the files themselves stay as they are. Forgot it: `drivedeck-photos --forget-password`
  (goes in the README). Not done: closing by itself after a while; copies made in there were not tried by hand.
- Item 10 done: search by what's in the photos (src/engine/{content,fetch,words}.rs, src/content.rs, src/library/seen.rs, src/app/content_page.rs):
  SigLIP 2 base (Apache 2.0), off until turned on in Options, 755 MB once, at most 4 quiet threads, about 0.4 s a photo each (100,000: some 3 hours).
  On 1,000 public COCO photos, in 12 languages: 82 % of what's found is right, 62 % of what's there is found; the int8 files were far worse. Goes
  together with words that are found as text ("train 2019"). Shown by date, as every search. Download tried from files, not yet from the net in the app.
- Item 11a done: stars (keys 1-5, 0) and tags (T), in Details, both menus and the filter; those in the files (xmp:Rating, dc:subject) are read; yours
  are kept in Photos like favourites (src/library/marks.rs, src/app/marks.rs, ui/marks.slint). Not read: the older IPTC keywords.
- Item 11b done: albums that fill themselves ("Keep as an album" beside a search or filter; "Change its search"), albums in albums, and their order
  (by name, newest first, your own with "Move earlier/later"): src/app/albums.rs, ui/albums.slint, `Rule` in src/library/yours.rs.
- Item 11c done: RAW of 24 kinds (src/engine/raw.rs): the camera's own picture inside the file (quick, its colours); where that's under 2,000 px the RAW is
  developed by the system's libraw (loaded when needed, not required) and given the light and colours of the small one. Tried on 13 cameras'
  samples from raw.pixls.us. An edit of a RAW becomes a JPEG beside it. Not done: pictures inside that are in Adobe RGB are shown as sRGB.
- Item 11d done: "Save a copy" (Ctrl S; src/app/save_copies.rs, ui/save.slint, `How` in src/engine/save.rs): as it is, 3840, 2048 or 1280 long, JPEG (HDR kept,
  scaled too) or PNG, with or without the place, into Downloads or a folder of your choice; never over a file that's there; videos go as they are.
- Item 11e done, pets in People: YOLOX-tiny finds cats and dogs (src/engine/pets.rs), DINOv2-small tells them apart (both Apache 2.0; People now fetches
  148 MB). On 1,800 public photos nine in ten are found, 1 false one in 1,500 photos of people. In homes made of public dogs: one group a pet,
  91 % of its photos, 95 % right. A pet and a person can share a name and stay two.
- Item 12 done, better matching: `faces::usual` + data/strangers.ddp (57 KB, tools/strangers.py). Measured with the app's own code on LFW + FairFace
  (19,000 faces): right of what's put together **47 % -> 98.8 %**, biggest mixed group 291 -> 40 (the most photos anyone has in the set), still
  together of what's right 98.7 -> 97.6 %. Children 3-9 put with a stranger: 44-68 % -> 0-25 %; grown-ups 13-23 % -> 4-12 % (FairFace has real repeats in it,
  so never 0), and no group is far worse off now. Small children stay the hardest; how often one child ends up in two groups couldn't be measured
  (no public set). AuraFace (250 MB more) gave less than these 57 KB. Everyone with People on is looked at again once, by itself; names stay.
- Item 13 done: src/update.rs asks GitHub once a day (off in Options, and never while offline). AppImage: replaced by itself, checked against
  SHA256SUMS.txt and tried (`--version`) before it takes the old one's place, there at the next opening. deb/rpm: "Photos x is out · Update" (password).
  Arch's packages and own builds: left alone. **Every release has to carry SHA256SUMS.txt.** The world's place list is in Options (Maps and places),
  fetched from the release **places-1**, which has to be published with the first version (file: ~/.local/share/drivedeck-photos/places-world.ddp).
  Not yet tried against a real release: there is none. josh's own copy (~/.local/bin) doesn't update itself: swap it for the AppImage at the release.
- Item 14 done: copying on X11 (src/clipboard_x.rs; tools/x11-test.sh pastes into another program, 30 MB pictures too); the window on X11
  (DDP_X11=1 tools/shot.sh); a real GNOME 51 in a container (tools/gnome-shot.sh): opens, real glass, right click and copying with real clicks.
- Item 15 done, on DriveDeck's branch `photos` (~/Projects/drivedeck-photos): nothing shows until Photos' first release that fits the computer is out
  (DriveDeck asks GitHub itself, nothing to switch on). Then: "Also install DriveDeck Photos", ticked, with the first account; one notification, once
  ever, to those who already use DriveDeck; App settings has Install / Open / Remove; panel, window, tray and right click on a synced picture open it.
  Installed the way DriveDeck was (.deb/.rpm), else as an AppImage in ~/Applications that updates itself. In all 11 languages. Tested on the pretend
  computer with a pretend release: ~/Projects/lodg-test-harness/phototest.sh. **DriveDeck's next version has to come out for people to see any of it.**
- Item 16 done: Photos in DriveDeck's 11 languages + English (749 texts, by Claude: Copilot's monthly quota was used up). It follows the system's
  language. Texts: `@tr("…")` in ui/, `tr!("…")` in src/, dates and counts in src/words.rs. **After changing a text: `tools/texts.py`** (collects new
  ones into po/, `--left de` lists what's missing); tests fail when a language lacks a text or a placeholder. Search finds months, days and "photos" in
  the language too. Pictures: `tools/shot.sh name LANGUAGE=de`. Looked at: de ru fr ja tr, some of ko and zh_CN; es it nl pt_BR only by the checks.
  No native speaker has read them. Country names and the bug report stay English.
- Item 17 done: reviewed line by line; packages built and tried on clean Ubuntu 22.04/24.04, Debian 13, Fedora 41/43 and as an AppImage (all open and draw).
  Fedora leaves the HEIC decoder out: Photos says so, and the line it gives (RPM Fusion's libheif-freeworld) was tried on 41 and 43 and works.
  Installed on josh's PC. The search box says just "Search" when the window is narrow (dist/ was built before that small change).
- After josh tried it (23 Dec): People has a pen by every name (click = name them). Folders: several can be picked (circle, Ctrl, Shift, Ctrl+A) and left out
  at once, with Undo; "Not in a subfolder" can be left out by itself (`"Trips/*"` in the settings' `left_out`; `sources::is_out` is the one place that
  decides). People follows: what's left out isn't counted, isn't anyone's picture, and a scan that's running drops it at once (`people::CHANGED`; this last
  one read through, not seen happening). "Look again" on the People page forgets the faces in what's left out and sorts everyone afresh; names stay.
- 23 Dec, more: **a photo's own place can be changed** when it's wrong ("Wrong place? Change it" in the details, or right click; several at once when all of
  them have one: in a mixed pick only those without get it). What the photo said is kept (`taken_at.own_lat/own_lon`): "Put the photo's own back". Before a place
  is written into a file a copy goes to ~/.local/share/drivedeck-photos/before-places (a month), the picture has to be the same byte for byte
  (`place_in::same_picture`), and the file is read again afterwards. Deleting many was slow (19 took 15 s on a hard drive that People was reading from):
  the drive's confirmations are asked for together now (`changes::together`), and the People scan waits while files are changed (`people::HOLD`).
  The icon is called io.github.sweatshopking.DriveDeckPhotos: as "drivedeck-photos" KDE showed DriveDeck's in some themes. Packages not built since.
- **Memories** are more than today's date now (src/memories.rs, all on this PC): trips (3 days or more in a row over 80 km from home, 10 photos or more, home being
  where most days of that year or so were spent, so moving house isn't one), someone named through the years (only with People on, never those left out), a
  town away from home in 3 years or more, big days, this month in earlier years, a year's favourites. Today's date gets two cards first, then a trip (one from this
  time of the year if there is one), the others take turns by the day. Looked at with made-up photos: trip, big day, back in, month; person and favourites
  only by the tests. One switch in Options: "Memories".
- **Results shared through OneDrive** (asked for by josh 2026-12-23). **Part 1 is built** (src/results.rs, src/library/results.rs; switch in Options, off until asked
  for): faces, what's in the photos and duplicates' sums, as parts (small SQLite files, whole, up to 4000 photos, the small one goes into the next) in `Apps/DriveDeck
  Photos/Results`. Tested with two made-up computers; not yet between real ones. **Parts 2 and 3 are built too** (src/library/choices.rs): hearts, stars, tags, albums, places,
  stacks, names with their looks, left-out folders and the settings that fit any computer, as facts with a time in `Choices/<id>.ddpchoices`; the later one counts,
  taking away is one too. Names, albums and settings only go to a personal account when there is one. Checked every 10 s while Photos is open. Tried 2026-12-23 with the real app as two
  computers (`DDP_PC=2 tools/shot.sh`) on the made-up library: all of it came over. Private photos (told by a hash of their path only) and the password go along too. Reviewed three times on 2026-12-23, 43 findings fixed.
  Not tried yet: between the real PC and the Surface. The plan it follows:
  - Each computer writes **only its own file** (`Apps/DriveDeck Photos/<random id>.ddshare` in that account's synced folder, whole and renamed into place) and
    reads the others'. Never the live databases: two computers writing one SQLite file through a sync client loses data or makes conflict copies.
  - Part 1, what scans found (faces, faced, seen, compared): keyed by path in the account + size + modified + the scan's version; taken in only where this computer
    has the very same file and hasn't looked itself. Losing it costs a scan, nothing else. Groups (`grp`) aren't shared: each computer sorts the faces itself.
  - Part 2, what you chose (names and looks, favourites, albums, stars, tags, places told): needs a time on every change and a mark for what was taken away, so the
    newest wins and an un-favourite doesn't come back. Person and album ids differ between computers: they need ids of their own that are the same everywhere.
  - Off until switched on, and it says that faces and names go into your OneDrive. Off again: asks whether to delete the shared files too.
  - Private photos and their password, and folders left out: never written to the shared file. Photos shared with others or in SharePoint: nothing written there.
  - Check first: whether `modified` is the same on both computers after a sync (to the second), else compare by size + the file's sum.
  - Tests: two made-up homes with one folder between them; both change things while apart; a half-written, an old and a newer-version file are left alone.
- **High-effort review of `4772953..7b81057` (2026-12-23): 11 found, all fixed.** Message over the folder bar; Undo of leaving out takes back only its own step
  (`sources::step_back`); each memory is a place of its own for Back (`history::Opened`); a changed place takes the old one out of the file for good (height, area, XMP;
  the copy from before is kept a month); places are written 16 photos at a time, noted before written; People in order after leaving out; memories follow hearts and stars and are
  looked for off the window's thread; sorting faces no longer locks the library while it works; an edited copy isn't told a place it has; a private photo moved
  out of a left-out folder stays private.
