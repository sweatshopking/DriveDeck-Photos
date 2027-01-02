#!/usr/bin/env python3
"""Makes the made-up library that every check of the window uses: landscapes drawn by this script,
with invented dates, camera and places. It reads no photos at all, and must stay that way."""
import colorsys, json, math, os, pathlib, random, shutil, sys
from datetime import datetime, timedelta
from PIL import Image, ImageDraw, ImageFilter

COUNT = 36
out = pathlib.Path(__file__).resolve().parent.parent / ".testlib"
if out.exists():
    if not (out / "MADE-UP-LIBRARY").is_file():
        sys.exit(f"{out} exists but isn't the test library: left alone.")
    shutil.rmtree(out)
home = out / "home"
cfg, cache = home / ".config", home / ".cache"
for d in (cfg / "drivedeck", cache, home / ".local/share", out / "shots"):
    d.mkdir(parents=True)
(out / "MADE-UP-LIBRARY").write_text("Drawn by tools/make-test-library.py. No real photos.\n")

rnd = random.Random(7)
PLACES = [(61.23, 7.10), (62.10, 7.21), (68.15, 13.61), (69.65, 18.96)]
FOLDERS = ["Pictures/Fjords", "Pictures/Camera Roll", "Pictures/Camera Roll/Lakes", "Trips/North"]
accounts = {}
for conf, folder, name in (("onedrive", "OneDrive", None), ("onedrive-work", "OneDrive Work", "Work")):
    c = cfg / conf
    c.mkdir()
    (home / folder).mkdir()
    (c / "config").write_text(f'sync_dir = "/ddp-test/home/{folder}"\n')
    accounts[f"/ddp-test/home/.config/{conf}"] = {"name": name} if name else {}
(cfg / "drivedeck/settings.json").write_text(json.dumps({"accounts": accounts}))

def landscape(r):
    """Sky, sun, ridges fading into haze and sometimes a lake."""
    w, h = r.choice([(1500, 1000), (1500, 1000), (1000, 1500), (1600, 900), (2000, 800)])
    hue, warm = r.random(), r.random()
    def col(hu, sa, va):
        return tuple(int(c * 255) for c in colorsys.hsv_to_rgb(hu % 1, sa, va))
    top, low = col(0.55 + 0.12 * hue, 0.65, 0.35 + 0.5 * warm), col(0.04 + 0.1 * hue, 0.45, 0.95)
    img = Image.new("RGB", (w, h))
    dr = ImageDraw.Draw(img)
    for y in range(h):
        f = min(1, y / (h * 0.65))
        dr.line((0, y, w, y), fill=tuple(int(a + (b - a) * f) for a, b in zip(top, low)))
    sx, sy, sr = r.uniform(0.15, 0.85) * w, r.uniform(0.15, 0.45) * h, h * 0.035
    glow = Image.new("L", (w, h))
    ImageDraw.Draw(glow).ellipse((sx - sr * 4, sy - sr * 4, sx + sr * 4, sy + sr * 4), fill=150)
    img.paste((255, 236, 200), mask=glow.filter(ImageFilter.GaussianBlur(sr * 2)))
    dr.ellipse((sx - sr, sy - sr, sx + sr, sy + sr), fill=(255, 246, 225))
    land = 0.28 + 0.3 * r.random()
    for k in range(5):
        base, amp = h * (0.42 + 0.11 * k), h * (0.15 - 0.02 * k)
        ph = [r.uniform(0, 6.3) for _ in range(5)]
        pts = [(x, base - amp * sum(math.sin(x / w * (2.3 ** j) * 4 + ph[j]) / 1.7 ** j for j in range(5)) / 2)
               for x in range(0, w + 8, 8)]
        dr.polygon(pts + [(w, h), (0, h)], fill=col(land + 0.25 * (4 - k) / 4, 0.25 + 0.1 * k, 0.72 - 0.13 * k))
    if r.random() < 0.5:
        y0 = int(h * 0.8)
        lake = img.crop((0, y0 - (h - y0), w, y0)).transpose(Image.Transpose.FLIP_TOP_BOTTOM)
        img.paste(Image.blend(lake.filter(ImageFilter.GaussianBlur(5)), Image.new("RGB", lake.size, top), 0.35), (0, y0))
    return img

def dms(v):
    v = abs(v); d = int(v); m = int((v - d) * 60)
    return (float(d), float(m), round(((v - d) * 60 - m) * 60, 2))

when = datetime(2026, 12, 14, 17, 20)
for i in range(COUNT):
    img = landscape(rnd)
    ex = Image.Exif()
    ex[0x010F], ex[0x0110] = "Testcam", "Testcam One"
    sub = ex.get_ifd(0x8769)
    sub[0x9003] = when.strftime("%Y:%m:%d %H:%M:%S")
    sub[0x829A], sub[0x829D] = 1 / rnd.choice([60, 125, 250, 500]), rnd.choice([1.8, 2.8, 5.6])
    sub[0x8827], sub[0x920A] = rnd.choice([50, 100, 400]), 24.0
    if i % 3 != 2:
        lat, lon = PLACES[i % len(PLACES)]
        g = ex.get_ifd(0x8825)
        g[1], g[2], g[3], g[4] = "S", dms(lat), "E", dms(lon)
    d = home / ("OneDrive Work/Site visits" if i % 9 == 8 else f"OneDrive/{FOLDERS[i % 4]}")
    d.mkdir(parents=True, exist_ok=True)
    img.save(d / f"sample-{i + 1:02}.jpg", quality=90, exif=ex)
    when -= timedelta(days=rnd.choice([0, 0, 1, 3, 17, 40]), hours=rnd.randint(1, 5))

# some of today's date in earlier years, for "On this day"
for n, years in enumerate((1, 1, 1, 4, 9)):
    img = landscape(rnd)
    ex = Image.Exif()
    ex[0x010F], ex[0x0110] = "Testcam", "Testcam One"
    now = datetime.now()
    ex.get_ifd(0x8769)[0x9003] = (now - timedelta(days=round(365.25 * years))).strftime(f"{now.year - years}:%m:{now.day:02} 1{n}:00:00")
    img.save(home / f"OneDrive/Trips/North/memory-{n + 1}.jpg", quality=90, exif=ex)

# an HDR photo, whose sun and squares go past white
import hdr_sample
hdr_sample.make(home / "OneDrive/Pictures/Camera Roll/hdr-sun.jpg", "2026:12:20 18:00:00")

# drawn map tiles, so the map can be checked with no network
for lat, lon in PLACES:
    n = 2 ** 14
    x = int((lon + 180) / 360 * n)
    y = int((1 - math.asinh(math.tan(math.radians(lat))) / math.pi) / 2 * n)
    for tx in range(x - 2, x + 3):
        for ty in range(y - 2, y + 3):
            t = Image.new("RGB", (256, 256), (242, 239, 233))
            dr = ImageDraw.Draw(t)
            dr.line((0, 128, 256, 128), fill=(250, 200, 120), width=8)
            dr.line((128, 0, 128, 256), fill=(255, 255, 255), width=6)
            f = cache / f"drivedeck-photos/tiles/14/{tx}/{ty}.png"
            f.parent.mkdir(parents=True, exist_ok=True)
            t.save(f)
print(f"Made-up library: {COUNT} pictures in {out}")

# three made-up videos: wide with sound, upright (turned by its notes, as phones do), and with a place
import shutil, subprocess
if shutil.which("ffmpeg"):
    roll = out / "home/OneDrive/Pictures/Camera Roll"
    def video(name, more, when):
        f = roll / name
        subprocess.run(["ffmpeg", "-v", "error", "-y", *more, str(f)], check=True)
        os.utime(f, (when, when))
    picture = ["-f", "lavfi", "-i", "testsrc2=s=1280x720:r=30:d=12"]
    sound = ["-f", "lavfi", "-i", "sine=f=330:d=12"]
    code = ["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"]
    video("20261213_101500.mp4", [*picture, *sound, *code], 1797110100)
    video("flat.mp4", [*picture, *code], 1797110100)
    video("20261212_160000.mp4", ["-display_rotation", "90", "-i", str(roll / "flat.mp4"), "-c", "copy",
          "-metadata", "creation_time=2026-12-12T03:00:00Z", "-metadata", "location=-44.6414+167.8974/"], 1797044400)
    (roll / "flat.mp4").unlink()

# photos that are there twice: the same files under other names, and one made smaller
import make_twins
make_twins.make(home / "OneDrive")

# photos that move
import make_motion
make_motion.make(home / "OneDrive")

# days at home before it, or nobody could tell that it was one
for n in range(10):
    img = landscape(rnd)
    ex = Image.Exif()
    ex[0x010F], ex[0x0110] = "Testcam", "Testcam Two"
    ex.get_ifd(0x8769)[0x9003] = f"2026:05:{2 * n + 3:02} 16:30:00"
    g = ex.get_ifd(0x8825)
    g[1], g[2], g[3], g[4] = "N", dms(60.39), "E", dms(5.32)
    img.save(home / f"OneDrive/Pictures/Fjords/home-{n + 1:02}.jpg", quality=90, exif=ex)

# a trip far from the rest: some without a place between those that have one, and some too dark
for n in range(18):
    img = landscape(rnd)
    if n in (2, 3, 7, 8, 11):
        img = img.point([int(v * 0.24) for v in range(256)] * 3)
    ex = Image.Exif()
    ex[0x010F], ex[0x0110] = "Testcam", "Testcam Two"
    at = datetime(2026, 6, 10, 9, 0) + timedelta(days=n // 4, minutes=25 * (n % 4))
    ex.get_ifd(0x8769)[0x9003] = at.strftime("%Y:%m:%d %H:%M:%S")
    if n % 4 in (0, 3):
        g = ex.get_ifd(0x8825)
        g[1], g[2], g[3], g[4] = "N", dms(48.86), "E", dms(2.35)
    img.save(home / f"OneDrive/Trips/North/trip-{n + 1:02}.jpg", quality=90, exif=ex)

# drawn pictures of a phone's and a computer's screen
def screen(r, size):
    w, h = size
    dark, tint = r.random() < 0.4, tuple(int(c * 255) for c in colorsys.hsv_to_rgb(r.random(), 0.55, 0.8))
    paper, ink = ((24, 26, 32), (210, 214, 222)) if dark else ((246, 247, 250), (70, 76, 88))
    img = Image.new("RGB", size, paper)
    dr = ImageDraw.Draw(img)
    dr.rectangle((0, 0, w, h * 0.08), fill=tint)
    y = int(h * 0.11)
    while y < h * 0.95:
        high = int(h * r.choice([0.05, 0.08, 0.16]))
        left = r.random() < 0.5
        x0, x1 = (w * 0.05, w * r.uniform(0.5, 0.9)) if left else (w * r.uniform(0.15, 0.5), w * 0.95)
        dr.rounded_rectangle((x0, y, x1, y + high), h // 60, fill=tuple((a + b) // 2 for a, b in zip(paper, tint)))
        for k in range(high // max(1, h // 45)):
            dr.line((x0 + w * 0.03, y + (k + 0.6) * h / 45, x1 - w * r.uniform(0.04, 0.2), y + (k + 0.6) * h / 45), fill=ink, width=max(2, h // 300))
        y += high + h // 50
    return img
for n in range(23):
    at = datetime(2026, 12, 11, 9, 30) - timedelta(days=3 * n, hours=n)
    phone = n % 4 != 3
    img = screen(rnd, (720, 1560) if phone else (1600, 900))
    d = home / ("OneDrive/Pictures/Camera Roll" if phone else "OneDrive/Pictures/Screenshots")
    d.mkdir(parents=True, exist_ok=True)
    f = d / (at.strftime("Screenshot_%Y%m%d_%H%M%S.png"))
    img.save(f)
    os.utime(f, (at.timestamp(), at.timestamp()))
