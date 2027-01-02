# DriveDeck Photos: the plan

A photo library, viewer, and editor for the photos in your cloud folders: an optional app of its own beside
DriveDeck. This says what's there, and what may come later.

## How it's put together
- **Two repositories, one shared core.** `drivedeck-core` (in the DriveDeck repository) has what both apps need:
  accounts, Microsoft Graph, sharing, translations. Photos' heavier parts (video, maps, database) never reach DriveDeck.
- **Storage is one layer** (`src/storage/`): what a service can do is asked of it, and the screens only offer that.
  OneDrive works through DriveDeck's sync folder, and through Graph for what's only online. It can also be signed in to
  from Photos alone (`src/app/connect.rs`); the same drive in both apps is one account.
- **Nextcloud** (`src/online/nextcloud.rs`, and `nextcloud.rs` in the core) is told to the library in the same words as
  OneDrive, so lists, changes and undo are the same code. A look reads only folders whose ETag changed. Hearts are merged
  three ways with the favourites there. The same photo in two services is found by `library/twins.rs`: the window leaves
  one of them out (`State::doubles`), and what's yours is kept the same for both. `tools/nextcloud-server.sh` runs it all against a real server.
- **The library** (`src/library/`) is one SQLite file that a scan can always build again. What you choose yourself
  (favourites, albums, names, places, the private place) is in `yours.sqlite` beside it, with a copy of the day before.
- **Nothing is removed for good** by Photos itself, and nothing goes online that isn't needed or wasn't turned on.

## There already
Timeline, viewer, editor (JPEG, PNG, WebP, TIFF, HEIC, AVIF, JPEG XL, RAW), HDR photos and videos that shine on screens that can,
colours outside sRGB as they were meant, video, folders, albums (also ones that fill themselves), stars and tags (the older IPTC
keywords too; in the JPEG and PNG files as well once that's turned on, `src/engine/marks_in.rs`), favourites, people and pets, search by what's in the photos, memories, duplicates, stacks, photos that
move, slideshow, a file from anywhere just looked at (`src/app/loose.rs`: nothing about it is kept), a map of all photos (with OpenStreetMap's streets close by, once turned on), places, the private place
(it closes by itself), the recycle bin, sharing links, copies in other sizes, photos that are only online, sync of all
this between your computers, updates by itself, 16 languages. DriveDeck offers to install Photos once there's a release,
and shows once, in pictures, what it does.

## Later, not started
- **Editing with AI, what's left** (the rest is in: see below). The sky finder that was planned, EoMT-S (MIT, 96 MB),
  is only on Hugging Face and hasn't been tried yet: worth it only if it beats the small one on the photos that one gets
  wrong. Ready-made skies: a few from Poly Haven (CC0). Tapping on a thing to select it: Segment Anything 2.1.
- **Nextcloud, what's left:** keeping its folders on this computer, versions, tags, and sync between computers through it.

## Editing that thinks along (built)
All of it on this PC, each a step that can be taken away again.
- **Improve it for me** moves the sliders, with no AI: light, contrast, colour, and a tint that lies over everything. A
  photo that's fine gets a little of it too, or the button would seem broken; pressed again, it's as it was. Tried on 173
  photos from 173 cameras and phones: every one changes, and none looks overdone.
- **Erase** fills in what was behind with LaMa (big-lama, Apache 2.0, 206 MB, fetched once). It works on a window of the
  photo at its own size, 512, so what's big would come out soft. Every part of it then gets the detail of the place in the photo that
  looks most like it, step by step up to full size (PatchMatch), and the photo's grain. A whole erase takes 7 to 18 s on
  4 older cores. The model's numbers come from the file its users have shared since 2022; `tools/make-eraser.py` writes how they go together and compares
  the result with the original (the same to 5 in a million). It runs on tract 0.23, which is twice as quick with it (4.4 s
  on 4 older cores); faces, pets, and the search stay with 0.22 until they've been measured with the newer one.
- **The strong eraser**, for big things: Moebius (0.2 billion numbers, HUSTVL License 1.0), 1.24 GB fetched once if somebody
  wants it. It draws what could have been there in 13 steps, on the processor: 2.4 GB of memory and about 3 minutes on
  4 older cores, none of the graphics card. Its maths is checked against ONNX Runtime with made-up numbers (the same
  within 0.002); how good it looks was tried on a real PC, and it stays.
- **Suggested crops**, up to three, and how far the photo leans: from what draws the eye (colour, light, detail, and the
  horizon), with no download, and from the faces, animals, and things that two of People's models find (20 MB). On those
  173 photos, 166 got a suggestion; people who fill the photo are the rest. Whole heads and bodies stay in, there's room in the way someone looks, nobody is cut in half.
- **Another sky** from a photo of one's own, picked from the photos in Photos: those with a sky come first, looked for with
  the same model on a smaller picture (4 times quicker, the same answer for 168 of 173 photos). Nothing from the private
  place is offered. A 2 MB model finds the sky (a U²-Net, MIT, in the app itself): on 50 photos it
  missed one sky in a corner, and took a garden far out of focus for one. The edges are worked out at full size, and the
  old sky is taken out of them first.

## Search that reads, and photos that are only online (built, new in 0.1.0)
- **The words in photos** (`src/reading.rs`, `src/engine/reading.rs`, `src/engine/lines.rs`, `src/library/read.rs`): off
  until it's turned on, then 52 MB fetched once. PP-OCRv6 small finds the lines and reads them; a line it isn't sure of
  is tried upside down, and by two small readers for Cyrillic and Korean. On 12 real receipts (SROIE) it found 98 % of
  the words; its tiny sister 94, PP-OCRv5 mobile 95. Indra was left out for its licence. Lines are looked for at 960
  pixels and read at up to 2400. It runs on tract 0.23, three to six times as quick with it as 0.22: about 0.45 s for a
  photo without words, and 0.03 s more a line, on one older core.
- What's read **stays on this computer**: it isn't shared with the other ones, as a receipt or a letter says more than a
  row of numbers. Private photos aren't read, and what was read of one goes the moment it becomes private (a trigger in
  the database sees to it, whichever way that happened).
- **Receipts** (`src/receipt.rs`) are told by what was read and where it is: a total with an amount, tax, how it was
  paid, a column of prices, a date, in the words of about 30 languages. No model. 625 of 626 real ones (SROIE, from
  their texts). They're an album that fills itself; one that's taken out stays out.
- **`src/glance.rs`** gives every search its picture, wherever the photo is: the file, or for one that's only online the
  service's small picture (800 pixels; 1600 to read, only where there are words). That's a switch of its own, off until
  it's turned on. Never for private photos, while something on screen is waited for, or over a metered connection.
  Another service only needs what `online::glimpse` and `online::sums` do.
- **Duplicates** among photos that are only online: the same by OneDrive's own sum of the file (asked for only where
  sizes match), alike by the small picture. The one on this computer is the one that stays.
- `src/looker.rs` is the round through the photos that searches by content and by words share.
## HDR videos (built)
On a layer right under the window, as HDR photos, drawn by mpv on the graphics card with 10 bits a colour, on a thread of
its own (`src/shine/`). It's for Wayland desktops with room above white (KDE, GNOME); everywhere else, or if anything
about it fails, a video is toned into the window as before. Tried on GNOME 50 and KWin 6.6 without a real HDR screen:
known colours come out within a few percent, turned, zoomed, paused, and in full screen.

## The first release, in this order
1. **DriveDeck 1.8.0.** Its main has everything. On the day: the date in its metainfo file, merge
   `claude/release-1.8.0`, and tag `v1.8.0`. It says nothing about Photos until Photos is out.
2. **The world's list of places**, published as the release `places-1` (`places-world.ddp`), and as a *pre-release*: an
   ordinary one could be taken for the newest version of Photos, by GitHub and so by both apps. Its sum has to be the one in
   `src/app/updates.rs`. A newly made one (`tools/make-places.py --world FILE`) has another sum: that goes in there.
3. **Tried on real computers:** two that share their results, GNOME, and X11.
4. **Photos 0.1.0.** On the day: the date in the metainfo file, merge `claude/release-0.1.0`, and tag `v0.1.0`. GitHub
   builds the packages, opens each on a fresh system, and publishes them with `SHA256SUMS.txt`, which updates are
   checked against. (A run without a tag builds and tests the same, and publishes nothing.)
5. DriveDeck then tells people about Photos by itself, within a day.
