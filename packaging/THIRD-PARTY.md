# Third-party software

## Rust libraries

DriveDeck Photos is built from the Rust crates listed in `Cargo.lock`, under their own licenses, all compatible with
the GPL-3.0. Slint is used under its GPL-3.0 option. The thumbnail code comes from Fotema (GPL-3.0-or-later).

## In the app

- Maps: Natural Earth (public domain).
- Places: GeoNames (CC BY 4.0, https://www.geonames.org).
- `data/strangers.ddp`, which tells faces and pets apart better: averages over groups of photos from FairFace (CC BY 4.0,
  Kimmo Kärkkäinen and Jungseock Joo, https://github.com/joojs/fairface) and COCO (https://cocodataset.org). No single
  photo or face is in it.
- Fonts: Familjen Grotesk and IBM Plex Mono (SIL Open Font License 1.1).

## Fetched when you ask for it

- Street maps and exact places: OpenStreetMap (© OpenStreetMap contributors, ODbL).
- People and pets: YuNet (MIT, Shiqi Yu) and SFace (Apache 2.0), from the OpenCV model zoo; YOLOX-tiny (Apache 2.0,
  Megvii); DINOv2-small (Apache 2.0, Meta).
- Search by what's in photos: SigLIP 2 base (Apache 2.0, Google).

## System libraries

HEIC photos are read with libheif (LGPL-3.0) and videos are played with mpv's library (LGPL-2.1 or GPL-2.0, as your
system builds it). RAW photos that hold only a small picture are developed with LibRaw (LGPL-2.1 or CDDL-1.0).
The .deb and .rpm use the ones of your system.

The AppImage carries unmodified copies of these and of what they need, from Ubuntu. Inside it,
`usr/share/doc/<package>/copyright` holds each one's license, and
`usr/share/licenses/drivedeck-photos/BUNDLED-LIBRARIES.txt` lists the exact source package and version of each. Their
source is available from `https://launchpad.net/ubuntu/+source/<source>/<version>`, or with
`apt-get source <source>=<version>` on that Ubuntu. If you can't get it there, open an issue and it will be provided.
