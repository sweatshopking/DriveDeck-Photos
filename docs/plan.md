# DriveDeck Photos: the plan

A photo library, viewer, and editor for the photos in your cloud folders: an optional app of its own beside
DriveDeck. This says what's there, what's being made, and what may come later.

## How it's put together
- **Two repositories, one shared core.** `drivedeck-core` (in the DriveDeck repository) has what both apps need:
  accounts, Microsoft Graph, sharing, translations. Photos' heavier parts (video, maps, database) never reach DriveDeck.
- **Storage is one layer** (`src/storage/`): what a service can do is asked of it, and the screens only offer that.
  OneDrive works through DriveDeck's sync folder, and through Graph for what's only online.
- **The library** (`src/library/`) is one SQLite file that a scan can always build again. What you choose yourself
  (favourites, albums, names, places, the private place) is in `yours.sqlite` beside it, with a copy of the day before.
- **Nothing is removed for good** by Photos itself, and nothing goes online that isn't needed or wasn't turned on.

## There already
Timeline, viewer, editor (JPEG, PNG, WebP, TIFF, HEIC, AVIF, RAW), HDR photos that shine on screens that can, video,
folders, albums (also ones that fill themselves), stars and tags, favourites, people and pets, search by what's in the
photos, memories, duplicates, stacks, photos that move, slideshow, a map of all photos, places, the private place,
the recycle bin, sharing links, copies in other sizes, photos that are only online, sync of all this between your
computers, updates by itself, 12 languages. DriveDeck offers to install Photos once there's a release.

## Being made now
1. The private place closes by itself after a while.
2. The older IPTC keywords are read as tags.
3. A "What's new" window with pictures.
4. OpenStreetMap's streets on the Map page, when zoomed in close.
5. Exact colours for wide-colour photos that aren't HDR.

## Later, not started
- **HDR videos** that shine as HDR photos do. (Now they're shown correctly toned.)
- **Editing with AI**: taking something out of a photo, another sky, improving by itself. An edit is a list of steps,
  so these can be more kinds of steps.
- **Nextcloud** as a second service: files over WebDAV, its own trash and versions. Low priority.

## Before the first release
- Every release carries `SHA256SUMS.txt`: updates are checked against it.
- The world's list of places is published as the release `places-1`.
- `drivedeck-core` comes from a released tag.
- DriveDeck's next version comes out after it: that's what tells people about Photos.
- Tried on real computers: two that share their results, GNOME, and X11.
