#!/usr/bin/env bash
# Whether the installer leaves everything alone that isn't Photos' own: when it installs, updates, and takes Photos away.
#   installer-test.sh <…-setup.exe>
# For a throwaway machine (GitHub's), in Git Bash: it installs for whoever runs it. On Linux: WINE=wine installer-test.sh …
# It works in a new temporary folder with made-up files, which it leaves there, and never deletes anything itself.
set -euo pipefail; export LC_ALL=C.UTF-8
SETUP=$(realpath "$1") WINE=${WINE:-} LIST=drivedeck-photos-files.txt BAD=0
# (Git Bash would take "/S" for a path)
export MSYS_NO_PATHCONV=1 MSYS2_ARG_CONV_EXCL='*'
T=$(mktemp -d); echo "in $T"
win() { if [ -n "$WINE" ]; then echo "Z:${1//\//\\}"; else cygpath -w "$1"; fi; }
run() { if [ -n "$WINE" ]; then $WINE "$@"; else "$@"; fi; }
bad() { echo "WRONG: $*"; BAD=$((BAD + 1)); }
# (/D has to be last, and takes no quotes: so a name with a space in it goes in as two words)
install() { local d; read -ra d <<< "/D=$(win "$1")"; run "$SETUP" /S "${@:2}" "${d[@]}" || bad "installing into $1 ended with $?"; }
# (it goes on by itself, from a copy of its own)
remove() { run "$1/uninstall.exe" /S || true; for _ in $(seq 60); do [ -e "$1/uninstall.exe" ] || break; sleep 0.5; done; sleep 2; }
link() { if [ -n "$WINE" ]; then ln -s "$1" "$2"; else cmd /c mklink /J "$(win "$2")" "$(win "$1")" >/dev/null; fi; }
put() { mkdir -p "$(dirname "$1")"; echo mine > "$1"; }
mine() { local f; for f in "$@"; do [ "$(cat "$f" 2>/dev/null)" = mine ] || bad "$f isn't there any more, or was written over"; done; }
there() { local f; for f in "$@"; do [ -e "$f" ] || bad "$f isn't there"; done; }
gone() { local f; for f in "$@"; do [ ! -e "$f" ] || bad "$f is still there"; done; }
# every file and folder, and what's in the files
all() { (cd "$1" && { find . -type d; find . -type f -exec sha256sum {} +; } | sort); }

echo "== a folder with somebody's own files, some with the names of Photos'"
A=$T/Photos
for f in lib/2019/a.jpg lib/libheif.dll licences/scan.jpg LICENSE.txt THIRD-PARTY.md b.jpg; do put "$A/$f"; done
WAS=$(all "$A"); install "$A"; P="$A/DriveDeck Photos"
mine "$A"/{lib/2019/a.jpg,lib/libheif.dll,licences/scan.jpg,LICENSE.txt,THIRD-PARTY.md,b.jpg}
there "$P/drivedeck-photos.exe" "$P/uninstall.exe" "$P/lib/libheif.dll" "$P/LICENSE.txt"
echo "== the same again: it's found where it is"
install "$P"; there "$P/drivedeck-photos.exe"; gone "$P/DriveDeck Photos"
if [ -e "$P/uninstall.exe" ]; then remove "$P"; else remove "$A"; fi
[ "$(all "$A")" = "$WAS" ] || bad "$A isn't as it was"

echo "== a folder of Photos' name with something in it is somebody's too"
B=$T/two; put "$B/b.jpg"; put "$B/DriveDeck Photos/c.jpg"; WAS=$(all "$B"); install "$B"
there "$B/DriveDeck Photos 2/drivedeck-photos.exe"
if [ -e "$B/DriveDeck Photos 2/uninstall.exe" ]; then remove "$B/DriveDeck Photos 2"; fi
[ "$(all "$B")" = "$WAS" ] || bad "$B isn't as it was"

echo "== an empty folder is taken, and one that isn't there; nothing is left of them"
mkdir "$T/empty"
for d in "$T/empty" "$T/new/Zoë 日本"; do install "$d"; there "$d/drivedeck-photos.exe" "$d/lib/libheif.dll"; remove "$d"; gone "$d"; done

echo "== files that are put into Photos' own folders later, through an update and to the end"
C=$T/own; install "$C"; there "$C/$LIST"
put "$C/lib/mine.jpg"; put "$C/lib/more/x.jpg"; put "$C/licences/mine.txt"; put "$C/notes.txt"
# (an older version had two files more; and one that the new version has wasn't in it, so it's somebody's own)
echo old > "$C/lib/old.dll"; echo old > "$C/old.txt"; printf 'lib\\old.dll\r\nold.txt\r\n' >> "$C/$LIST"
sed -i '/^THIRD-PARTY\.md/d' "$C/$LIST"; echo mine > "$C/THIRD-PARTY.md"
# (links of somebody's: one in there, and one in the place of a whole folder)
put "$T/far/f.jpg"; put "$T/far2/libheif-COPYING"; put "$T/far2/g.jpg"
link "$T/far" "$C/lib/far"
# (Wine gives what a link leads to the new name, and Windows the link itself)
if [ -z "$WINE" ]; then mv "$C/licences" "$T/licences-was"; link "$T/far2" "$C/licences"; fi
run "$SETUP" /S /UPDATE || bad "the update ended with $?"; sleep 2
# (it has opened Photos)
run taskkill /F /IM drivedeck-photos.exe >/dev/null 2>&1 || true; sleep 2
gone "$C/lib/old.dll" "$C/old.txt"; there "$C/lib/libheif.dll" "$C/drivedeck-photos.exe" "$C/licences/libheif-COPYING"
KEPT=("$C/lib/mine.jpg" "$C/lib/more/x.jpg" "$C/notes.txt" "$C/THIRD-PARTY.md.yours" "$T/far/f.jpg" "$T/far2/libheif-COPYING" "$T/far2/g.jpg")
mine "${KEPT[@]}"
[ "$(cat "$C/THIRD-PARTY.md")" != mine ] || bad "Photos' own THIRD-PARTY.md isn't there"
[ "$(ls "$T/far2" | wc -l)" = 2 ] || bad "something was put where a link leads"
# (and a link there when Photos is taken away)
mv "$C/licences" "$T/licences-new"; link "$T/far2" "$C/licences"; remove "$C"; mine "${KEPT[@]}"
LEFT=$(cd "$C" && find . -type f | sort | tr '\n' ' ')
[ "$LEFT" = "./THIRD-PARTY.md.yours ./lib/mine.jpg ./lib/more/x.jpg ./notes.txt " ] || bad "what's left is: $LEFT"

echo "== an update that goes wrong leaves what was there as it was"
D=$T/stays; install "$D"; U=$D/drivedeck-photos-update; gone "$U"
echo "the one before" > "$D/lib/libheif.dll"; put "$D/lib/mine.jpg"; WAS=$(all "$D")
# (a folder is in the way: where the new files are unpacked, and where the old ones go)
for w in new old; do
  put "$U/$w/lib/libheif.dll/mine.jpg"
  if run "$SETUP" /S /UPDATE; then bad "it went well though it couldn't ($w)"; fi
  sleep 2; run taskkill /F /IM drivedeck-photos.exe >/dev/null 2>&1 || bad "Photos wasn't opened again ($w)"; sleep 2
  mine "$U/$w/lib/libheif.dll/mine.jpg"; mv "$U" "$T/was-$w"
  [ "$(find "$T/was-$w" -type f | wc -l)" = 1 ] || bad "it left files of its own ($w): $(find "$T/was-$w" -type f | tr '\n' ' ')"
  [ "$(all "$D")" = "$WAS" ] || bad "what was there isn't as it was ($w)"
done
run "$SETUP" /S || bad "the next one ended with $?"
if grep -qx "the one before" "$D/lib/libheif.dll"; then bad "the new version isn't there"; fi
mine "$D/lib/mine.jpg"; gone "$U"; remove "$D"; gone "$D/drivedeck-photos.exe" "$U"; mine "$D/lib/mine.jpg"

if [ $BAD = 0 ]; then echo "all as it should be"; else echo "$BAD went wrong"; exit 1; fi
