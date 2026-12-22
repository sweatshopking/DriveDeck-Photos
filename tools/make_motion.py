# SPDX-FileCopyrightText: © 2026 sweatshopking
# SPDX-License-Identifier: GPL-3.0-or-later
"""Photos that move, for the made-up library:  tools/make_motion.py .testlib/home/OneDrive
One keeps its video inside (as Google's and Samsung's phones do), one beside it (an iPhone's Live Photo).
And a burst of five, and a RAW with its JPEG."""
import subprocess, sys, tempfile
from datetime import datetime
from pathlib import Path
from PIL import Image

XMP = ('<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description '
       'xmlns:GCamera="http://ns.google.com/photos/1.0/camera/" GCamera:MotionPhoto="1" GCamera:MotionPhotoVersion="1" '
       'GCamera:MicroVideoOffset="%d"/></rdf:RDF></x:xmpmeta>')

def make(drive):
    assert any((d / "MADE-UP-LIBRARY").is_file() for d in drive.resolve().parents), "not the made-up library"
    out = drive / "Trips/Moving"
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        clip, still = Path(tmp) / "a.mp4", Path(tmp) / "a.jpg"
        # a ball that rolls over the hills
        subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "gradients=s=1440x1080:c0=0x1d3a6b:c1=0xd98f5c:x0=0:y0=0:x1=0:y1=1080:speed=0.01:d=2.5:r=30",
            "-f", "lavfi", "-i", "color=c=0xffe9a8:s=160x160:d=2.5:r=30", "-f", "lavfi", "-i", "sine=f=440:d=2.5",
            "-filter_complex", "[0][1]overlay=x='100+480*t':y='600-260*sin(t*1.25)',format=yuv420p", "-c:v", "libx264", "-c:a", "aac", "-shortest", str(clip)], check=True)
        subprocess.run(["ffmpeg", "-v", "error", "-y", "-ss", "1.2", "-i", str(clip), "-frames:v", "1", str(still)], check=True)
        img, video = Image.open(still), clip.read_bytes()
        def exif(hour, second=0):
            e = Image.Exif()
            e[0x010F], e[0x0110] = "Testcam", "Moving"
            e.get_ifd(0x8769)[0x9003] = f"2026:12:21 {hour:02}:00:{second:02}"
            return e
        for n in range(5):
            shot = Path(tmp) / f"{n}.jpg"
            subprocess.run(["ffmpeg", "-v", "error", "-y", "-ss", str(n * 0.5), "-i", str(clip), "-frames:v", "1", str(shot)], check=True)
            Image.open(shot).save(out / f"BURST_{n + 1}.jpg", quality=92, exif=exif(12, n))
        img.save(out / "DSC_0007.jpg", quality=92, exif=exif(14))
        img.save(out / "DSC_0007.dng", format="TIFF", exif=exif(14))
        inside = out / "PXL_20261221_090000000.MP.jpg"
        img.save(inside, quality=92, exif=exif(9), xmp=(XMP % len(video)).encode())
        with inside.open("ab") as f: f.write(video)
        img.save(out / "IMG_0042.jpg", quality=92, exif=exif(10))
        subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", str(clip), "-c", "copy", "-metadata", "creation_time=2026-12-20T21:00:01Z", str(out / "IMG_0042.MOV")], check=True)

if __name__ == "__main__":
    make(Path(sys.argv[1]))
