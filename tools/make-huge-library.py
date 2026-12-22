#!/usr/bin/env python3
"""A made-up library of 100,000 pictures for checking speed: the drawings of tools/make-test-library.py
over and over (as links to the same files), with other dates. It reads no real photos."""
import json, os, pathlib, random, shutil, sys

COUNT = int(sys.argv[1]) if len(sys.argv) > 1 else 100_000
top = pathlib.Path(__file__).resolve().parent.parent
small, out = top / ".testlib", top / ".testlib-huge"
if not (small / "MADE-UP-LIBRARY").is_file():
    sys.exit("Run tools/make-test-library.py first.")
if out.exists():
    if not (out / "MADE-UP-LIBRARY").is_file():
        sys.exit(f"{out} exists but isn't a test library: left alone.")
    shutil.rmtree(out)
cfg = out / "home/.config"
for d in (cfg / "drivedeck", cfg / "onedrive", out / "home/.cache", out / "home/.local/share", out / "shots"):
    d.mkdir(parents=True)
(out / "MADE-UP-LIBRARY").write_text("Links to drawings by tools/make-test-library.py. No real photos.\n")
(cfg / "onedrive/config").write_text('sync_dir = "/ddp-test/home/OneDrive"\n')
(cfg / "drivedeck/settings.json").write_text(json.dumps({"accounts": {"/ddp-test/home/.config/onedrive": {}}}))
rnd = random.Random(3)
# Plain bytes per date: the notes of a drawing with another day written over them.
sources = []
for f in sorted(small.glob("home/OneDrive*/**/sample-*.jpg")):
    b = f.read_bytes()
    i = b.find(b"2026:") if b.find(b"2026:") >= 0 else b.find(b"2025:")
    if i > 0:
        sources.append((b, i))
if not sources:
    sys.exit("No drawings found.")
# (cut short after their notes and a small picture: 100,000 whole ones would fill the disk)
from io import BytesIO
from PIL import Image
tiny = []
for b, i in sources:
    img = Image.open(BytesIO(b))
    o = BytesIO()
    s = img.resize((img.width // 5, img.height // 5))
    s.save(o, "JPEG", quality=80, exif=img.getexif())
    o = o.getvalue()
    j = max(o.find(b"2026:"), o.find(b"2025:"), o.find(b"2024:"))
    if j > 0:
        tiny.append((o, j))
for n in range(COUNT):
    b, j = tiny[n % len(tiny)]
    y, m, d = 2006 + int(20.9 * (n / COUNT) ** 0.7), rnd.randint(1, 12), rnd.randint(1, 28)
    t = f"{y}:{m:02}:{d:02} {rnd.randint(6, 22):02}:{rnd.randint(0, 59):02}:{rnd.randint(0, 59):02}".encode()
    p = out / f"home/OneDrive/{y}/{m:02} {['Beach', 'Home', 'Trip', 'Garden'][n % 4]}"
    if n % 97 < 60 or not p.exists():
        p.mkdir(parents=True, exist_ok=True)
    (p / f"IMG_{n:06}.jpg").write_bytes(b[:j] + t + b[j + 19:])
print(f"Made-up library: {COUNT} pictures in {out}")
