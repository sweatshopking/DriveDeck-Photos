#!/bin/sh
# Puts the built app on this PC for this person only, with its menu entry and icon (the packages do it for everyone else):
#   cargo build --release && tools/install-here.sh
set -eu
cd "$(dirname "$0")/.."
data=${XDG_DATA_HOME:-$HOME/.local/share}; bin=$HOME/.local/bin
mkdir -p "$bin"
# (a new file in its place: the running one is left alone)
install -m755 target/release/drivedeck-photos "$bin/.drivedeck-photos.new"
mv -f "$bin/.drivedeck-photos.new" "$bin/drivedeck-photos"
install -Dm644 assets/drivedeck-photos.svg "$data/icons/hicolor/scalable/apps/io.github.sweatshopking.DriveDeckPhotos.svg"
install -Dm644 assets/drivedeck-photos.png "$data/icons/hicolor/256x256/apps/io.github.sweatshopking.DriveDeckPhotos.png"
# (its first name: KDE cut it short to "drivedeck" with themes that have an icon for that, and showed DriveDeck's)
rm -f "$data/icons/hicolor/scalable/apps/drivedeck-photos.svg" "$data/icons/hicolor/256x256/apps/drivedeck-photos.png"
mkdir -p "$data/applications" "$data/kio/servicemenus"
for f in applications/drivedeck-photos.desktop kio/servicemenus/drivedeck-photos.desktop; do
    case $f in kio/*) from=packaging/drivedeck-photos-servicemenu.desktop mode=755 ;; *) from=packaging/drivedeck-photos.desktop mode=644 ;; esac
    sed "s|^Exec=drivedeck-photos|Exec=$bin/drivedeck-photos|" "$from" > "$data/$f.new"
    chmod $mode "$data/$f.new"; mv -f "$data/$f.new" "$data/$f"
done
command -v kbuildsycoca6 >/dev/null && kbuildsycoca6 >/dev/null 2>&1 || true
echo "Photos is installed for you"
