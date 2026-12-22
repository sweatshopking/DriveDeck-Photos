# DriveDeck Photos

> 🚧 **Under construction.** Nothing here is ready to use yet. There are no downloads or releases so far.
> Watch the repo if you'd like to know when the first test version is out.

A photo library, viewer and editor for the Linux desktop, for the photos you keep in the cloud. It is an optional
companion to [DriveDeck](https://github.com/sweatshopking/DriveDeck), and it works with the same accounts.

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

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
