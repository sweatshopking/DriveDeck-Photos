All your photos and videos in one beautiful timeline: OneDrive, Nextcloud, and the folders on your computer. Photos that are only online show up too, without downloading everything first.

**If Photos closed by itself, please update.** On systems with a very new video library, such as openSUSE Tumbleweed, one video could close Photos at every start.

**Still on 0.1.0 with Nextcloud? Please update too:** there, deleting several online photos with the same file name at the same time could lose some of them for good.

![All your photos by month](https://raw.githubusercontent.com/sweatshopking/DriveDeck-Photos/main/docs/screenshots/months.jpg)

**Better in this version**
- A video that can't be handled no longer stops Photos from opening: it's left alone, and everything else shows
- WhatsApp's photos and videos are under the day in their name, no longer under the day they were copied
- Scrollbars on every page, and the time ribbon in Months and Years too
- The Up and Down keys scroll
- A folder's own photos are on its page, under its subfolders. "Not in a subfolder" no longer takes you to the timeline
- The first time you open it, five short cards show what Photos can do, and let you choose the background. You can skip them
- "What's saved?" beside the sync switch says exactly what goes into your own OneDrive
- **Say what you think of Photos** in Options: I'd love to hear it
- An update that broke off is tried again within the hour, not the next day
- A log on your own computer, for when something goes wrong. "Report a bug" shows you its last lines, without your names, files, and places, before you send anything

Thanks to [mkeller97](https://github.com/mkeller97) for the first four, and to [st1pps](https://github.com/st1pps) for reporting the crash.

**What else it does**
- A map, memories, slideshows, and albums that fill themselves
- Search by place, date, person, or camera, or just type "dog on a beach"
- Better light in one press, suggested crops, and an eraser, with your original always kept
- Everything is worked out on your own computer

There are more pictures and details in the [README](https://github.com/sweatshopking/DriveDeck-Photos#readme). It's free, open source, and in 16 languages.

**Which file do I need?** Most PCs are x86_64 (amd64). Raspberry Pi and other ARM computers use aarch64 (arm64).

- Ubuntu, Linux Mint, Debian, Pop!_OS, Zorin: the `.deb`
- Fedora, openSUSE: the `.rpm`
- Anything else with Linux: the `.AppImage`
- Windows 10 and 11: the `-setup.exe` (`aarch64` only for PCs with an ARM processor)

**Signing in**
- **OneDrive, if you use [DriveDeck](https://github.com/sweatshopking/DriveDeck)** (the app that syncs OneDrive on Linux): your account is there already.
- **OneDrive, without DriveDeck:** you need the free [OneDrive Client for Linux](https://github.com/abraunegg/onedrive), version 2.5 or newer. Photos only uses it to sign in.
- **Nextcloud:** version 33 or newer.
- **Folders on your computer:** no account needed.

What you delete, move, or rename in Photos also happens in your cloud, so keep a backup of what matters. If something goes wrong, please [open an issue](https://github.com/sweatshopking/DriveDeck-Photos/issues).

*Not made by or affiliated with Microsoft or Nextcloud.*
