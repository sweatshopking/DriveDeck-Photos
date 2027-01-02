# DriveDeck Photos

[**⬇ Download the latest version**](https://github.com/sweatshopking/DriveDeck-Photos/releases/latest)
· Linux: `.deb` · `.rpm` · AppImage · Windows 10 and 11: `-setup.exe` · each for x86-64 and ARM. If you have DriveDeck, it can install Photos for you, in its App settings.

Free, always. If you'd like to say thanks, you can [buy me a coffee](https://buymeacoffee.com/sweatshopking).

![All your photos by month](docs/screenshots/months.jpg)

A photo library, viewer, and editor for the Linux desktop, for the photos you keep in the cloud: in OneDrive, in Nextcloud,
and in any folder on your computer, all in one timeline. Photos that are only online show up with the others, without
downloading them all first. Onedrive and Nextcloud functionality aside, i think it's just a damn good photos app. It does a ton of stuff, looks good, runs well, edits well, performs well. it's just a nice app. I hope you enjoy using it as much as I have. 

It works by itself, or beside [DriveDeck](https://github.com/sweatshopking/DriveDeck), the app that syncs OneDrive on Linux, with the same OneDrive accounts.
Search, faces, and editing run on your own computer.

**It speaks 16 languages,** and picks yours from your system by itself:

| | | | |
|---|---|---|---|
| 🇩🇪 Deutsch | 🇪🇸 Español | 🇫🇷 Français | 🇮🇹 Italiano |
| 🇧🇷 Português (Brasil) | 🇳🇱 Nederlands | 🇯🇵 日本語 | 🇨🇳 简体中文 |
| 🇷🇺 Русский | 🇹🇷 Türkçe | 🇰🇷 한국어 | 🇵🇱 Polski |
| 🇨🇿 Čeština | 🇺🇦 Українська | 🇸🇪 Svenska | 🇬🇧 English |

It's still new, and while I've done testing, the files in your cloud are your real photos: please keep a backup of what matters. Not made by
or affiliated with Microsoft or Nextcloud.

<table>
  <tr>
    <td><img src="docs/screenshots/timeline.jpg" alt="The timeline, with On this day above it"></td>
    <td><img src="docs/screenshots/map.jpg" alt="The map of all your photos"></td>
  </tr>
  <tr>
    <td><img src="docs/screenshots/photo-details.jpg" alt="A photo with its details"></td>
    <td><img src="docs/screenshots/new-sky.jpg" alt="Another sky from a photo of your own"></td>
  </tr>
  <tr>
    <td><img src="docs/screenshots/suggested-crops.jpg" alt="Suggested crops"></td>
    <td><img src="docs/screenshots/albums.jpg" alt="Albums"></td>
  </tr>
</table>

(The photos in these pictures are free ones, CC0, from Ubuntu Budgie's wallpaper packages. Their dates and places are
made up.)

## What it does

**See them**
- **Timeline** of every photo and video, by day, month, or year, with memories like **On this day** above it. **Folders**
  for the times you want one folder.
- **Map** of all your photos, drawn on your computer. Street maps (OpenStreetMap) only when you turn them on.
- **HDR photos and videos** shine on screens that can show it (KDE or GNOME, on Wayland). Wide colours look as they were
  meant.
- **Moving photos** (Live Photos and the ones of Google's and Samsung's phones) move, and videos play in the app.
- **Slideshow** (F5).
- **Open** any photo or video just once, without adding it to your library.

**Find them**
- **Search** by place, date, camera, name, album, or tag.
- Turned on in Options, also by what's in the picture ("dog on a beach"), and by the words in it, like on a sign or a
  receipt. **Receipts** get an album of their own.
- **People and pets**, when you turn it on: pictures of the same person, cat, or dog together, to name and find.
- These look at the photos on your computer. A switch of its own lets them look at photos that are only online too, from
  the small pictures the cloud has of them.
- **Duplicates**, exact copies and photos that only look alike, side by side. Nothing is deleted until you say so.

**Keep them in order**
- **Albums** and favourites, albums that fill themselves from a search, **stars** and **tags**.
- **Private place** behind a password, for photos that shouldn't show anywhere else in the app. It closes by itself after a
  while. The files themselves stay as they are, so other apps can still see them.

- **Tidy up:** clear out screenshots in one go, sort a month with two keys, fill in missing places from the photos around
  them, brighten many dark photos at once, and make an album of a trip. You see what will happen first, and it can be undone.
- **Stars and tags** can be saved in the photos themselves, for other apps.
- **Print** one photo or many.

**Edit them, without losing the original**
- Light, colour, filters, crop, straighten, turn, and drawing. **Improve it for me** does the light in one press.
- **Erase** something and have the gap filled in, get **crops suggested**, or put in **another sky** from a photo of your
  own. All of it on your computer.
- **Develop RAW photos:** bright parts come back, and white, noise, light, and what the lens bent can be set. The RAW file stays
  as it is.
- **Blur the background**, and edit **several photos at once**.
- **Save a copy** as JPEG or PNG, smaller if you like, and without the location if you like.

**Work with the cloud**
- **Add photos and videos** with the button, by dropping them on the window, or with Ctrl+V, also into folders that aren't on
  your computer. Big videos go on where they were when the internet drops out.
- **Delete, move, rename, and share:** every change happens in the cloud too. Deleted photos go to the recycle bin, with Undo.

**What it works with**
- **Folders** on your computer. Nothing else is needed.
- **OneDrive:** the accounts you have in DriveDeck are there already. Without DriveDeck, use **Add an account** in Options.
  That needs the free [OneDrive Client for Linux](https://github.com/abraunegg/onedrive) 2.5 or newer, which only signs in:
  nothing is synced or copied for Photos.
- **Nextcloud** 33 or newer, also on a server at home. Your favourites are the same in both, and deleted photos go to its
  recycle bin. Photos in end-to-end encrypted folders can't be shown.
- **iCloud:** its photos are copied into a folder you choose, and new ones come every hour. It uses the free
  [icloudpd](https://github.com/icloud-photos-downloader/icloud_photos_downloader). What you delete or edit in Photos stays as it is in
  iCloud. Shared libraries aren't copied yet.
  It's new, and hasn't been tried with many accounts.
- A photo that's in both your OneDrive and your Nextcloud shows once. Deleting it deletes both. **Filter** shows one account
  at a time.

**Formats:** JPEG, PNG, WebP, TIFF, GIF, HEIC/HEIF, AVIF, JPEG XL, the RAW files of the usual cameras, and nearly every video.

### On Windows

New, and only tried on a few machines so far. Two things are different from Linux:

- **OneDrive:** Windows' own OneDrive program syncs your photos already. Photos finds its folder by itself and shows what's in it, so there's
  nothing to sign in to. Photos that are only online show with a small picture and their day, and are only downloaded when you open them.
  The map, People, and the searches in photos leave them out until then.
- **Deleted photos** go to Windows' Recycle Bin.

HDR on screens that can show it isn't there yet. The installer needs no administrator. Windows may warn that it doesn't know who made it, as it isn't
signed: **More info**, then **Run anyway**. It goes into your own folders, and taking it away in Windows' settings leaves your photos, library, and
settings alone. The file ending in `aarch64-setup.exe` is for PCs with an ARM processor, such as those with a Snapdragon.

**Updates itself:** it asks GitHub once a day for a newer version. Options switches that off, or keeps Photos offline.

## Private by design

Everything is worked out on your own computer. What People, the searches, and Erase need is downloaded once, when you turn
them on or first use them.

**Sync with your other computers** is off until you turn it on (with an account that DriveDeck syncs). Then all your
computers know what one of them found and what you chose, and it's your backup too. It writes small files to
`Apps/DriveDeck Photos` in your own OneDrive, and nowhere else:
- **What you chose:** names, albums, favourites, stars, tags, places you set, folders you left out, and a few settings.
- **What Photos found:** where faces are and the numbers that match them, what the search needs, and what tells duplicates
  apart, with each photo's name and folder.
- **Your private place:** which photos are in it, as codes and not by name, and a check for its password, not the password.
- **Never:** your photos, small pictures of them, and the words read in them.

Turning it off takes that computer's files out of there. Your photos stay as they are.

### Forgot the password of the private place?

Run `drivedeck-photos --forget-password`. The next time you open it, you choose a new one. (It keeps photos out of sight
in the app; it doesn't encrypt them.)

## New, and not tried widely yet

DriveDeck Photos is still new, and tried on a few computers so far. Newest of all, and most likely to have a rough edge: Nextcloud,
signing in to OneDrive without DriveDeck, the words in photos, the searches of photos that are only online, and HDR videos.
The searches of online-only photos haven't been tried on a real account yet.
If something goes wrong, please [tell me](https://github.com/sweatshopking/DriveDeck-Photos/issues): Options has *Report a
bug*, and you read the report before you send it.

## Credits

The map inside the app is made with [Natural Earth](https://www.naturalearthdata.com) (public domain).
Place names come from [GeoNames](https://www.geonames.org) (CC BY 4.0) and are worked out on your computer. Street maps, and
exact places when you turn them on, are © [OpenStreetMap](https://www.openstreetmap.org/copyright) contributors (ODbL).
Everything else it's built with is in [packaging/THIRD-PARTY.md](packaging/THIRD-PARTY.md).

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
