# SPDX-FileCopyrightText: © 2026 sweatshopking
# SPDX-License-Identifier: GPL-3.0-or-later
"""Duplicates for the made-up library:  tools/make_twins.py .testlib/home/OneDrive"""
import shutil, sys
from pathlib import Path
from PIL import Image

def make(drive):
    marked = any((d / "MADE-UP-LIBRARY").is_file() for d in drive.resolve().parents)
    assert marked, "not the made-up library"
    roll = drive / "Pictures/Camera Roll"
    photos = sorted(p for p in roll.glob("*.jpg") if "hdr" not in p.name and "(" not in p.name)[:9]
    saved = drive / "Pictures/Saved"
    saved.mkdir(exist_ok=True)
    for p in photos[:4]:
        shutil.copy2(p, saved / p.name)
    shutil.copy2(photos[0], roll / (photos[0].stem + " (1).jpg"))
    for p in photos[5:9]:
        img = Image.open(p)
        img.thumbnail((640, 640))
        img.save(saved / ("small-" + p.name), quality=60)

if __name__ == "__main__":
    make(Path(sys.argv[1]))
