# DriveDeck Photos

> 🚧 **Under construction.** Nothing here is ready to use yet. There are no downloads or releases so far.
> Watch the repo if you'd like to know when the first test version is out.

A photo library, viewer and editor for the Linux desktop, for the photos you keep in the cloud. It is an optional
companion to [DriveDeck](https://github.com/sweatshopking/DriveDeck), and it works with the same accounts.

## How it will look

These are mockups, drawn by the same toolkit (Slint) the app is built with, so the app can match them exactly.

![Timeline](docs/mockups/1-library.png)
![Viewer with details and map](docs/mockups/2-viewer.png)

<details><summary>More: the editor, deleting, folders</summary>

![Editor](docs/mockups/3-editor.png)
![Delete](docs/mockups/4-delete.png)
![Folders](docs/mockups/5-folders.png)

</details>

## What it does

- **Timeline** of every photo and video, by day, month or year, with **On this day** above it. **Folders** for the times
  you want one folder.
- **Map** of all your photos, drawn on your computer. Street maps (OpenStreetMap) only when you turn them on.
- **Albums** and favourites, albums that fill themselves from a search, **stars** and **tags**.
- **Search** by place, date, camera, name or tag. Turned on in Options, also by what's in the picture ("dog on a beach").
- **People and pets**, when you turn it on: pictures of the same person, cat or dog together, to name and find.
- **Private place** behind a password for photos that shouldn't show anywhere else in the app. The files themselves stay
  as they are, so other apps can still see them.
- **Formats:** JPEG, PNG, WebP, TIFF, GIF, HEIC/HEIF, AVIF, the RAW files of the usual cameras, and video played in the app.
  HDR photos keep their HDR. Moving photos (Live Photos and the ones of Google's and Samsung's phones) move.
- **Editing** without losing the original: crop, rotate, straighten, light, colour and drawing.
- **Save a copy** as JPEG or PNG, smaller if you like, and without the location if you like.
- **Slideshow** (F5), and **duplicates** found and shown side by side. Nothing is deleted until you say so.
- **Add photos and videos** with the button, by dropping them on the window or with Ctrl+V: into any OneDrive folder, also
  one that isn't on your computer. Big videos go on where they were when the internet drops out.
- **Delete, move, rename:** every change syncs back to the cloud. Deleted photos go to the cloud's recycle bin and
  to the local trash, with Undo.
- **Eleven languages** besides English.
- **Updates itself:** it asks GitHub once a day for a newer version. Options switches that off, or keeps Photos offline.

Everything is worked out on your own computer. What People and the search need is downloaded once, when you turn them on.
Faces, names and albums only ever go to your own OneDrive, and only if you turn on **Sync with your other computers**: then
they all know what one of them found and what you chose, and it's your backup too.

It works with OneDrive through DriveDeck's accounts, and with any folder you add.

### Forgot the password of the private place?

Run `drivedeck-photos --forget-password`. The next time you open it, you choose a new one. (It keeps photos out of sight
in the app; it doesn't encrypt them.)

The full plan is in [docs/plan.md](docs/plan.md).

## Credits

The map inside the app is made with [Natural Earth](https://www.naturalearthdata.com) (public domain).
Place names come from [GeoNames](https://www.geonames.org) (CC BY 4.0) and are worked out on your computer. Street maps, and
exact places when you turn them on, are © [OpenStreetMap](https://www.openstreetmap.org/copyright) contributors (ODbL).
Everything else it's built with is in [packaging/THIRD-PARTY.md](packaging/THIRD-PARTY.md).

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
