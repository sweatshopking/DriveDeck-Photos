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

## What it will do

- **Timeline** of every photo and video, with a **Folders** view for the times you want one folder.
- **Places:** a real map (OpenStreetMap) built from the photos' own location.
- **Details:** date and time, camera and lens, and settings, read from each file.
- **Formats:** JPEG, PNG, WebP, HEIC/HEIF (through the system's libheif), and video played in the app.
  HDR photos keep their HDR.
- **Editing** without losing the original: crop, rotate, straighten, light and colour. Each edit is saved as steps
  you can undo or change later.
- **Delete, move, rename:** every change syncs back to the cloud. Deleted photos go to the cloud's recycle bin and
  to the local trash, with Undo.
- **Storage:** OneDrive first, then Nextcloud. Google Photos gets uploads and imports, which is what Google allows
  outside its own apps.

The full plan is in [docs/plan.md](docs/plan.md).

## Credits

The map inside the app is made with [Natural Earth](https://www.naturalearthdata.com) (public domain).
Place names come from [GeoNames](https://www.geonames.org) (CC BY 4.0) and are worked out on your computer. Street maps, and
exact places when you turn them on, are © [OpenStreetMap](https://www.openstreetmap.org/copyright) contributors (ODbL).

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
