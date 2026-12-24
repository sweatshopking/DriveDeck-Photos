#!/usr/bin/env python3
"""Makes the library for the pictures of the app (README, release notes, DriveDeck's What's new): real
photos that anybody may use (CC0), with invented dates, places, and cameras. Nobody's own photos.

    tools/make-photo-library.py PACKAGES OUT

PACKAGES: a folder with Ubuntu's budgie-wallpapers-* packages, each taken apart (dpkg-deb -x X.deb X).
Only the photos that their own copyright file says are CC0 are used. OUT: a new folder."""
import datetime as dt, glob, json, os, pathlib, random, re, sys
from PIL import Image

# what's in it, by the start of its name: where it could be, when, and in which folder
SEA, MOUNTAINS = (37.0891, -8.2479, "Portugal"), (46.5369, 12.1357, "Dolomites")
ISLAND, NORTH = (63.5321, -19.5113, "Iceland"), (61.6360, 6.8280, "Norway")
AUSTRALIA, HOME = (-27.4705, 153.0260, "Australia"), (52.3702, 4.8952, "Home")
JAPAN, SCOTLAND = (35.0116, 135.7681, "Japan"), (57.2736, -6.2155, "Scotland")
ASIA, FRANCE = (16.0544, 108.2022, "Vietnam"), (43.7102, 7.2620, "France")
WHERE = {
    "a_day_on_beach": (FRANCE, "2025-06-15"), "beachrock": (SEA, "2026-07-18"), "beauty_of_mandarins": (SEA, "2026-07-21"),
    "before_the_storm": (SCOTLAND, "2025-08-22"), "bike_wheel": (HOME, "2026-05-17"), "bird": (MOUNTAINS, "2026-09-13"),
    "blossom": (JAPAN, "2025-04-03"), "boats": (ASIA, "2024-02-12"), "camera_and_spectacles": (HOME, "2026-12-20"),
    "cat_on_back": (HOME, "2026-12-20"), "clear_water_rocks": (NORTH, "2026-08-09"), "coconut": (AUSTRALIA, "2025-01-04"),
    "coffee_latte": (HOME, "2026-10-18"), "coffee_on_bench": (HOME, "2026-10-18"), "crescent_moon": (HOME, "2026-03-21"),
    "cute_puppy": (HOME, "2026-12-20"), "darksky": (AUSTRALIA, "2025-01-07"), "dog_by_bay": (SCOTLAND, "2025-08-22"),
    "dog_by_will": (HOME, "2026-05-17"), "drop-of-water": (HOME, "2026-03-21"), "eglise": (FRANCE, "2025-06-18"),
    "espresso": (FRANCE, "2025-06-15"), "fish": (ASIA, "2024-02-12"), "foggy_mountain": (MOUNTAINS, "2026-09-13"),
    "forest_road": (HOME, "2026-05-17"), "gift": (HOME, "2025-12-24"), "green-tea": (JAPAN, "2025-04-03"),
    "harmonica": (HOME, "2025-12-25"), "iso-republic-tiny": (HOME, "2026-05-17"), "isorepublic-coffee": (HOME, "2026-10-18"),
    "ladder-to": (AUSTRALIA, "2025-01-07"), "light_bulb": (HOME, "2024-12-24"), "lighthouse_texel": (HOME, "2024-07-06"),
    "living_room": (HOME, "2026-12-20"), "mattress": (HOME, "2026-12-20"), "message-in": (SEA, "2026-07-18"),
    "old_airplane": (HOME, "2024-05-19"), "oldshutters": (FRANCE, "2025-06-18"), "origami": (JAPAN, "2025-04-03"),
    "outdoor-mineral": (ISLAND, "2024-09-04"), "peaking_sun": (MOUNTAINS, "2026-09-13"), "people-walk": (SEA, "2026-07-21"),
    "quignone": (FRANCE, "2025-06-15"), "rough_water": (SCOTLAND, "2025-08-22"), "sea_coast": (SEA, "2026-07-21"),
    "sea_sky": (ISLAND, "2024-09-04"), "selfie-hikers": (ISLAND, "2024-09-04"), "silent_sunrise": (ASIA, "2024-02-12"),
    "sitdown": (FRANCE, "2025-06-18"), "skateboard": (HOME, "2026-05-17"), "skyscraper": (AUSTRALIA, "2025-01-04"),
    "sleeping_beauty": (AUSTRALIA, "2025-01-07"), "sleeping_lion": (AUSTRALIA, "2025-01-07"),
    "sports_5_6": (HOME, "2026-05-17"), "standing_by": (ISLAND, "2024-09-04"), "starry-night": (NORTH, "2026-08-09"),
    "sun_through": (HOME, "2025-11-02"), "sundown_beach": (SEA, "2026-07-18"), "sunlight_on": (HOME, "2026-12-20"),
    "three_skydivers": (MOUNTAINS, "2026-09-13"), "trakking": (NORTH, "2026-08-09"), "trekking": (NORTH, "2023-12-24"),
    "tunnel": (AUSTRALIA, "2025-01-04"), "tyre_swing": (HOME, "2026-05-17"), "warrior_door": (ASIA, "2024-02-12"),
    "water_and_coffee": (HOME, "2025-12-24"), "window_in": (SCOTLAND, "2025-08-22"), "wood_wooden": (NORTH, "2026-08-09"),
    "woman_pauses": (ISLAND, "2024-09-04"),
}
CAMERAS = [("FUJIFILM", "X-T5", 23, 2.0), ("SONY", "ILCE-7M4", 35, 4.0), ("Google", "Pixel 9", 6.9, 1.7)]


def free(packages):
    """The photos that are CC0 and nothing else, by name."""
    said, files = {}, {}
    for f in glob.glob(f"{packages}/budgie-wallpapers-*/usr/share/doc/*/copyright"):
        for part in re.split(r"\n\s*\n", open(f, errors="replace").read()):
            names = re.search(r"^Files:((?:.*\n?)(?:[ \t]+.*\n)*)", part, re.M)
            how = re.search(r"^License:\s*(\S+)", part, re.M)
            for n in names[1].split() if names and how else ():
                said.setdefault(n, set()).add(how[1])
    for f in glob.glob(f"{packages}/budgie-wallpapers-*/usr/share/**/*.jpg", recursive=True):
        if said.get(os.path.basename(f)) == {"CC0"}:
            files[os.path.basename(f)] = f
    return files


def main():
    packages, out = sys.argv[1], pathlib.Path(sys.argv[2])
    out.mkdir()
    (out / "MADE-UP-LIBRARY").write_text("Made by tools/make-photo-library.py. CC0 photos, with invented dates and places.\n")
    home = out / "home"
    pictures = home / "OneDrive/Pictures"
    for d in (pictures, home / ".config/onedrive", home / ".config/drivedeck", home / ".cache", home / ".local/share", out / "shots"):
        d.mkdir(parents=True)
    (home / ".config/onedrive/config").write_text('sync_dir = "/ddp-test/home/OneDrive"\n')
    (home / ".config/drivedeck/settings.json").write_text(json.dumps({"accounts": {"/ddp-test/home/.config/onedrive": {}}}))
    rnd, files, credits = random.Random(4), free(packages), []
    for start, ((lat, lon, folder), day) in WHERE.items():
        name = next((n for n in sorted(files) if n.startswith(start)), None)
        if name is None:
            sys.exit(f"No CC0 photo called {start}…")
        img = Image.open(files[name]).convert("RGB")
        img.thumbnail((3600, 3600), Image.Resampling.LANCZOS)
        when = dt.datetime.fromisoformat(day) + dt.timedelta(minutes=rnd.randrange(8 * 60, 20 * 60))
        make, model, mm, f = CAMERAS[2 if folder == "Home" else rnd.randrange(2)]
        exif = Image.Exif()
        exif[0x010F], exif[0x0110], exif[0x0132] = make, model, when.strftime("%Y:%m:%d %H:%M:%S")
        more = exif.get_ifd(0x8769)
        more[0x9003] = exif[0x0132]
        more[0x829A], more[0x829D], more[0x920A], more[0x8827] = 1 / rnd.choice([60, 125, 250, 500]), f, mm, rnd.choice([100, 200, 400])
        lat, lon = lat + rnd.uniform(-0.05, 0.05), lon + rnd.uniform(-0.05, 0.05)
        exif.get_ifd(0x8825).update({1: "S" if lat < 0 else "N", 2: dms(lat), 3: "W" if lon < 0 else "E", 4: dms(lon)})
        (pictures / folder).mkdir(exist_ok=True)
        to = pictures / folder / when.strftime("IMG_%Y%m%d_%H%M%S.jpg")
        img.save(to, quality=88, exif=exif)
        os.utime(to, (when.timestamp(), when.timestamp()))
        credits.append(name)
    (out / "credits.txt").write_text("\n".join(sorted(credits)) + "\n")
    print(len(credits), "photos")


def dms(v):
    v = abs(v)
    return (int(v), int(v * 60 % 60), round(v * 3600 % 60, 2))


main()
