#!/usr/bin/env python3
"""Makes the place lists that turn a photo's coordinates into names without asking anyone, from GeoNames (CC BY 4.0,
geonames.org):
  tools/make-places.py                        data/places.ddp: towns and suburbs of 500 people and more, inside the app
  tools/make-places.py --world FILE [ZIP]     the whole world: every town and locality, beaches, islands, mountains, lakes,
                                              parks and landmarks (from GeoNames' allCountries.zip, fetched if not given)
The file (src/places.rs reads it): "DDPLACE1", then little-endian u32s: date made, cells per degree, size of the packed names,
number of cells. The packed names (zlib): "C code name" and "R number name" lines. One entry per cell, sorted: i16 row, i16
column, u64 offset from the first block, u32 size. Then the blocks (zlib), a line per place: kind (P town, N nature, K park,
L landmark), name, and in ten-thousandths of a degree how far it is from the cell's corner north and east, region number,
country, people in thousands."""
import collections, datetime, io, os, pathlib, struct, sys, urllib.request, zipfile, zlib
BASE = "https://download.geonames.org/export/dump/"
GONE = {"PPLH", "PPLQ", "PPLW", "PPLCH"}        # places no longer there; suburbs stay in: people know them by name
KINDS = {}
for kind, codes in {
    "N": "BCH BCHS ISL ISLS ISLET MT MTS PK PKS HLL HLLS VAL CNYN GRGE CAPE HDLD PT PEN VLC DUNE DSRT CLF RK RKS CAVE ATOL "
         "BAY BAYS COVE LK LKS LGN LGNS RSV FLLS GYSR SPNG SPNT HBR RF RFS GLCR FJD SD STRT GULF INLT RPDS",
    "K": "PRK RESN RESW RESF RES RESV AMUS GDN TRL CMPS FRST",
    "L": "AIRP ZOO MUS CSTL STDM THTR LTHSE PIER UNIV MALL HSTS MNMT PAL TMPL CH MSQE SHRN RUIN ANS PYR TOWR BDG DAM OBPT "
         "RSRT SQR MAR FY AQC ARCH OPRA CTRR PGDA MSTY"}.items():
    KINDS.update(dict.fromkeys(codes.split(), kind))
def fetch(name):
    req = urllib.request.Request(BASE + name, headers={"User-Agent": "DriveDeck-Photos-build"})
    return urllib.request.urlopen(req, timeout=60)
clean = lambda s: " ".join(s.split())

def make(lines, target, per_degree, world):
    countries = {f[0]: clean(f[4]) for f in (l.split("\t") for l in fetch("countryInfo.txt").read().decode().splitlines() if l and l[0] != "#")}
    regions = {f[0]: clean(f[1]) for f in (l.split("\t") for l in fetch("admin1CodesASCII.txt").read().decode().splitlines())}
    number, cells, seen, step = {}, collections.defaultdict(list), collections.Counter(), 10000 // per_degree
    for l in lines:
        f = l.split("\t")
        kind = ("P" if f[7] not in GONE else None) if f[6] == "P" else KINDS.get(f[7]) if world else None
        name = clean(f[1])
        if not kind or not name: continue
        lat, lon = round(float(f[4]) * 1e4), round(float(f[5]) * 1e4)
        region = f"{f[8]}.{f[10]}"
        r = number.setdefault(region, len(number)) if region in regions else ""
        k = int(f[14] or 0) // 1000
        cells[lat // step, lon // step].append(f"{kind}\t{name}\t{lat % step}\t{lon % step}\t{r}\t{f[8]}\t{k or ''}")
        seen[kind] += 1
    names = zlib.compress("\n".join([f"C\t{c}\t{n}" for c, n in countries.items()] + [f"R\t{i}\t{regions[r]}" for r, i in number.items()]).encode(), 9)
    index, at = bytearray(), 0
    target = pathlib.Path(target); target.parent.mkdir(parents=True, exist_ok=True)
    part = target.with_name(target.name + ".part"); blocks = target.with_name(target.name + ".blocks")
    with open(blocks, "wb") as b:
        for (row, col) in sorted(cells):
            z = zlib.compress("\n".join(sorted(cells[row, col])).encode(), 9)
            index += struct.pack("<hhQI", row, col, at, len(z)); b.write(z); at += len(z)
    with open(part, "wb") as o, open(blocks, "rb") as b:
        o.write(b"DDPLACE1" + struct.pack("<IIII", int(datetime.date.today().strftime("%Y%m%d")), per_degree, len(names), len(cells)) + names + index)
        while chunk := b.read(1 << 20): o.write(chunk)
    blocks.unlink(); part.replace(target)
    print(f"{sum(seen.values()):,} places {dict(seen)}, {len(cells):,} cells, {target.stat().st_size / 1e6:.1f} MB: {target}")

def lines(z, name):
    with zipfile.ZipFile(z).open(name) as f:
        yield from io.TextIOWrapper(f, "utf-8", newline="\n")

if sys.argv[1:2] == ["--world"]:
    z = sys.argv[3] if len(sys.argv) > 3 else None
    if not z:
        z = sys.argv[2] + ".zip"
        with fetch("allCountries.zip") as r, open(z, "wb") as o:
            while chunk := r.read(1 << 20): o.write(chunk)
    make(lines(z, "allCountries.txt"), sys.argv[2], 2, True)
    if len(sys.argv) <= 3: os.unlink(z)
else:
    make(lines(io.BytesIO(fetch("cities500.zip").read()), "cities500.txt"), pathlib.Path(__file__).resolve().parent.parent / "data/places.ddp", 1, False)
