"""A made-up Ultra HDR photo: one of the drawn landscapes with a sun, and the small second picture
that says how much brighter than white each part goes. Used by make-test-library.py."""
import io, struct, sys
from PIL import Image, ImageDraw, ImageFilter

XMP = b"http://ns.adobe.com/xap/1.0/\0"

def part(kind, inside):
    return bytes([0xFF, kind]) + struct.pack(">H", len(inside) + 2) + inside

def make(out, when, stops=3.0):
    w, h = 2000, 1333
    img = Image.new("RGB", (w, h))
    d = ImageDraw.Draw(img)
    for y in range(h):
        f = min(1, y / (h * 0.7))
        d.line((0, y, w, y), fill=(int(40 + 215 * f), int(50 + 120 * f), int(110 + 10 * f)))
    light = Image.new("L", (w, h))
    l = ImageDraw.Draw(light)
    l.ellipse((820, 420, 1180, 780), fill=150)
    light = light.filter(ImageFilter.GaussianBlur(110))
    img.paste((255, 235, 190), mask=light)
    l = ImageDraw.Draw(light)
    for dr in (d, l):
        dr.ellipse((910, 510, 1090, 690), fill=(255, 255, 250) if dr is d else 255)
    d = ImageDraw.Draw(img)
    for k in range(3):
        top = [(x, 900 + 130 * k + 60 * ((x // 100 * 7 + k * 3) % 5 - 2) // 2) for x in range(0, w + 100, 100)]
        shade = (60 - 18 * k, 55 - 16 * k, 80 - 22 * k)
        d.polygon(top + [(w, h), (0, h)], fill=shade)
        l.polygon(top + [(w, h), (0, h)], fill=0)
    # four white squares: as white as paper, then 2, 4 and 8 times brighter
    for k in range(4):
        box = (120 + 170 * k, 1120, 260 + 170 * k, 1260)
        d.rectangle(box, fill=(255, 255, 255))
        l.rectangle(box, fill=85 * k)
    ex = Image.Exif()
    ex[0x010F], ex[0x0110] = "Testcam", "Testcam HDR"
    ex.get_ifd(0x8769)[0x9003] = when
    main, gain = io.BytesIO(), io.BytesIO()
    img.save(main, "JPEG", quality=92, exif=ex)
    light.resize((w // 4, h // 4)).save(gain, "JPEG", quality=92)
    notes = XMP + (b'<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">'
        b'<rdf:Description rdf:about="" xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/" hdrgm:Version="1.0" '
        b'hdrgm:GainMapMin="0" hdrgm:GainMapMax="%.1f" hdrgm:Gamma="1" hdrgm:OffsetSDR="0" hdrgm:OffsetHDR="0" '
        b'hdrgm:HDRCapacityMin="0" hdrgm:HDRCapacityMax="%.1f"/></rdf:RDF></x:xmpmeta>' % (stops, stops))
    gain = b"\xff\xd8" + part(0xE1, notes) + gain.getvalue()[2:]
    main = main.getvalue()
    words = XMP + b'<x:xmpmeta xmlns:x="adobe:ns:meta/" xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/" hdrgm:Version="1.0"/>'
    n = 4 + struct.unpack(">H", main[4:6])[0] if main[2:4] == b"\xff\xe1" else 2
    before = main[:n] + part(0xE1, words)
    index = len(before) + 4 + 4
    long = 8 + 2 + 36 + 4 + 32
    total = index + long + len(main) - n
    i = b"MM\0\x2a\0\0\0\x08" + struct.pack(">H", 3)
    i += struct.pack(">HHI4s", 0xB000, 7, 4, b"0100") + struct.pack(">HHII", 0xB001, 4, 1, 2) + struct.pack(">HHII", 0xB002, 7, 32, 50)
    i += b"\0" * 4
    i += struct.pack(">IIIHH", 0x30000, total, 0, 0, 0) + struct.pack(">IIIHH", 0, len(gain), total - index, 0, 0)
    assert len(i) == long
    open(out, "wb").write(before + part(0xE2, b"MPF\0" + i) + main[n:] + gain)

if __name__ == "__main__":
    make(sys.argv[1], sys.argv[2] if len(sys.argv) > 2 else "2026:12:20 18:00:00")
