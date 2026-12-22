#!/usr/bin/env python3
"""Makes data/map.ddp, the world map inside the app: Natural Earth's most detailed set (1:10 million, public domain).
  tools/make-map.py [FOLDER]     FOLDER: where the zips are, or are fetched to
The file (src/world.rs reads it): "DDPMAP01", u32 number of cells, u32 0; per cell, sorted: i16 row, i16 column (5 degrees
each), u32 offset from the first block, u32 size. Then the blocks (zlib): paths, each a layer number (u8), how many points
(varint), and the points as zigzag varints: longitude and latitude in ten-thousandths of a degree, each from the one before.
Shapes are cut at the cells' edges, so a small map reads a few cells and not the world."""
import multiprocessing, pathlib, struct, sys, tempfile, urllib.request, zipfile, zlib
BASE = "https://naciscdn.org/naturalearth/10m/"
# number, file, areas (or lines), rows to leave out
LAYERS = [
    (0, "physical/ne_10m_land", True, None), (0, "physical/ne_10m_minor_islands", True, None),
    (1, "cultural/ne_10m_urban_areas", True, None), (2, "physical/ne_10m_lakes", True, None),
    (3, "physical/ne_10m_rivers_lake_centerlines", False, "Lake Centerline"), (4, "cultural/ne_10m_roads", False, "Ferry"),
    (5, "cultural/ne_10m_admin_1_states_provinces_lines", False, None), (6, "cultural/ne_10m_admin_0_boundary_lines_land", False, None)]
STEP = 50000        # a cell: 5 degrees

def rows(dbf):
    n, head, size = struct.unpack("<IHH", dbf[4:12])
    return [dbf[head + i * size:head + (i + 1) * size].decode("utf-8", "replace") for i in range(n)]

def shapes(shp):
    """The rings or lines of each record, in ten-thousandths of a degree."""
    at = 100
    while at < len(shp):
        size = struct.unpack(">I", shp[at + 4:at + 8])[0] * 2
        rec = shp[at + 8:at + 8 + size]; at += 8 + size
        if struct.unpack("<I", rec[:4])[0] == 0: yield []; continue
        parts, points = struct.unpack("<II", rec[36:44])
        starts = struct.unpack(f"<{parts}I", rec[44:44 + 4 * parts]) + (points,)
        xy = struct.unpack(f"<{points * 2}d", rec[44 + 4 * parts:44 + 4 * parts + 16 * points])
        out = []
        for a, b in zip(starts, starts[1:]):
            line = []
            for i in range(a, b):
                p = (round(xy[2 * i] * 1e4), round(xy[2 * i + 1] * 1e4))
                if not line or p != line[-1]: line.append(p)
            out.append(line)
        yield out

def half(ring, axis, edge, above):
    """The part of an area on one side of a line (Sutherland-Hodgman)."""
    out, other = [], 1 - axis
    for a, b in zip([ring[-1]] + ring[:-1], ring):
        ia, ib = (a[axis] >= edge, b[axis] >= edge) if above else (a[axis] <= edge, b[axis] <= edge)
        if ia != ib:
            v = round(a[other] + (b[other] - a[other]) * (edge - a[axis]) / (b[axis] - a[axis]))
            out.append((edge, v) if axis == 0 else (v, edge))
        if ib: out.append(b)
    return out

def cut_area(ring, axis=0):
    """(column, row) and the piece in it, by halving: a continent is walked a few times, not once per cell."""
    if len(ring) < 3: return
    lo, hi = min(p[axis] for p in ring) // STEP, -(-max(p[axis] for p in ring) // STEP)
    if hi - lo <= 1:
        if axis == 0:
            for (_, row), piece in cut_area(ring, 1): yield (lo, row), piece
        else: yield (None, lo), ring
        return
    mid = (lo + hi) // 2 * STEP
    for side in (False, True):
        yield from cut_area(half(ring, axis, mid, side), axis)

def cut_line(line):
    piece, cell = [], None
    for a, b in zip(line, line[1:]):
        # (where this stretch crosses the cells' edges)
        ts = {0.0, 1.0}
        for k in (0, 1):
            d = b[k] - a[k]
            if d:
                for e in range(min(a[k], b[k]) // STEP + 1, -(-max(a[k], b[k]) // STEP)):
                    ts.add((e * STEP - a[k]) / d)
        ts = sorted(ts)
        at = lambda t: (round(a[0] + (b[0] - a[0]) * t), round(a[1] + (b[1] - a[1]) * t))
        for t, u in zip(ts, ts[1:]):
            m = (t + u) / 2
            c = (int((a[0] + (b[0] - a[0]) * m) // STEP), int((a[1] + (b[1] - a[1]) * m) // STEP))
            if c != cell:
                if len(piece) > 1: yield cell, piece
                piece, cell = [at(t)], c
            if at(u) != piece[-1]: piece.append(at(u))
    if len(piece) > 1: yield cell, piece

def varint(v):
    v = v * 2 if v >= 0 else -v * 2 - 1
    out = bytearray()
    while v > 127: out.append(v & 127 | 128); v >>= 7
    out.append(v); return out

def layer(job):
    (number, name, area, skip), folder = job
    file = folder / (name.split("/")[1] + ".zip")
    if not file.exists():
        req = urllib.request.Request(BASE + name + ".zip", headers={"User-Agent": "DriveDeck-Photos-build"})
        file.write_bytes(urllib.request.urlopen(req, timeout=60).read())
    z = zipfile.ZipFile(file); stem = name.split("/")[1]
    keep = rows(z.read(stem + ".dbf"))
    cells, n = {}, 0
    for row, parts in zip(keep, shapes(z.read(stem + ".shp"))):
        if skip and skip in row: continue
        for part in parts:
            for (col, r), piece in (cut_area(part[:-1]) if area else cut_line(part)):
                out = bytearray([number]); c = len(piece)
                while c > 127: out.append(c & 127 | 128); c >>= 7
                out.append(c); last = (0, 0)
                for p in piece:
                    out += varint(p[0] - last[0]) + varint(p[1] - last[1]); last = p
                cells.setdefault((r, col), bytearray()).extend(out); n += len(piece)
    return stem, n, cells

if __name__ == "__main__":
    folder = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else tempfile.mkdtemp()); folder.mkdir(exist_ok=True)
    world = {}
    with multiprocessing.Pool(len(LAYERS)) as pool:
        for stem, n, cells in pool.imap(layer, [(l, folder) for l in LAYERS]):
            print(f"{stem}: {n:,} points")
            for k, v in cells.items(): world.setdefault(k, bytearray()).extend(v)
    index, blocks = bytearray(), bytearray()
    for (r, c) in sorted(world):
        b = zlib.compress(bytes(world[r, c]), 9)
        index += struct.pack("<hhII", r, c, len(blocks), len(b)); blocks += b
    out = pathlib.Path(__file__).resolve().parent.parent / "data/map.ddp"
    out.write_bytes(b"DDPMAP01" + struct.pack("<II", len(world), 0) + index + blocks)
    print(f"{len(world)} cells, {out.stat().st_size / 1e6:.1f} MB")
