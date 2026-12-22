#!/bin/sh
# Several pictures as one, half as big:  tools/shots2.sh out name name…
set -eu
cd "$(dirname "$0")/.."; out=$1; shift
python3 -I - "$out" "$@" <<'P'
import sys
from PIL import Image
o = Image.new("RGB", (1067, 645 * len(sys.argv[2:])))
for i, n in enumerate(sys.argv[2:]):
    o.paste(Image.open(f".testlib/shots/{n}.png").convert("RGB").resize((1067, 643)), (0, i * 645))
o.save(f".testlib/shots/{sys.argv[1]}.png")
P
