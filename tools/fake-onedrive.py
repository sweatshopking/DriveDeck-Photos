#!/usr/bin/env python3
# SPDX-FileCopyrightText: © 2026 sweatshopking
# SPDX-License-Identifier: GPL-3.0-or-later
"""A pretend OneDrive for tools/shot.sh (DDP_ONLINE=1), in its sandbox: photos of the made-up
library that are only online.  fake-onedrive.py make DIR | serve DIR PORT"""
import http.server, io, json, os, re, subprocess, sys, threading, time, urllib.parse
from pathlib import Path


def make(top):
    """Drawn, not photographed: 70 pictures, a video, and the settings of a computer that has few of them."""
    from PIL import Image, ImageDraw
    cloud = top / "cloud"
    if not (cloud / "Pictures/Far/clip.mp4").exists():
        for n in range(70):
            d = cloud / ("Pictures/Here" if n < 6 else "Pictures/Far" if n < 40 else "Trips/Island/Day %d" % (n % 3))
            d.mkdir(parents=True, exist_ok=True)
            w, h = ((1600, 1200), (1200, 1600), (1800, 1000))[n % 3]
            im = Image.new("RGB", (w, h), (40 + n * 3 % 200, 90 + n * 7 % 150, 200 - n * 5 % 150))
            dr = ImageDraw.Draw(im)
            dr.ellipse((w * .6, h * .1, w * .8, h * .1 + w * .2), fill=(250, 220, 120))
            dr.polygon([(0, h), (w * .4, h * .45), (w * .75, h)], fill=(30, 60 + n, 50))
            dr.text((w * .1, h * .1), str(n), fill="white", font_size=200)
            f = d / f"far-{n:02}.jpg"
            im.save(f, quality=88)
            os.utime(f, (1_700_000_000 - n * 400_000,) * 2)
        subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=s=1280x720:d=6", "-pix_fmt", "yuv420p",
                        "-movflags", "+faststart", cloud / "Pictures/Far/clip.mp4"], check=True)
        os.utime(cloud / "Pictures/Far/clip.mp4", (1_700_500_000,) * 2)
        (cloud / "Personal Vault").mkdir()
    pc = top / "home/.pc3"
    here = pc / "OneDrive/Pictures/Here"
    here.mkdir(parents=True, exist_ok=True)
    for f in (cloud / "Pictures/Here").iterdir():
        if not (here / f.name).exists():
            subprocess.run(["cp", "-p", f, here], check=True)
    conf = pc / "config/onedrive"
    conf.mkdir(parents=True, exist_ok=True)
    at = "/ddp-test/home/.pc3"
    (conf / "config").write_text(f'sync_dir = "{at}/OneDrive"\n')
    (conf / "refresh_token").write_text("made-up\n")
    (pc / "config/drivedeck").mkdir(exist_ok=True)
    (pc / "config/drivedeck/settings.json").write_text(json.dumps({"accounts": {f"{at}/config/onedrive": {"kind": "personal"}}}))


def serve(top, port):
    cloud = top / "cloud"
    said = {"slow down": 0}

    def ident(p):
        r = str(p.relative_to(cloud))
        return "root!0" if r == "." else "X!" + r.encode().hex()

    def of(i):
        return cloud if i == "root!0" else cloud / bytes.fromhex(i[2:]).decode()

    def about(p):
        st = p.stat()
        when = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(st.st_mtime))
        v = {"id": ident(p), "name": p.name, "size": st.st_size, "fileSystemInfo": {"lastModifiedDateTime": when}}
        if p == cloud:
            return v | {"root": {}, "folder": {}}
        v["parentReference"] = {"id": ident(p.parent)}
        if p.is_dir():
            return v | {"folder": {"childCount": 1}}
        v["file"] = {}
        if p.suffix == ".mp4":
            return v | {"video": {"duration": 6000, "width": 1280, "height": 720}}
        n = int(re.sub(r"\D", "", p.stem) or 0)
        w, h = ((1600, 1200), (1200, 1600), (1800, 1000))[n % 3]
        return v | {"image": {"width": w, "height": h}, "photo": {"takenDateTime": when, "cameraMake": "Pretend", "cameraModel": "One"}}

    class H(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *a):
            print("ms:", re.sub(r"[0-9a-f]{12,}", "…", " ".join(map(str, a)))[:160], flush=True)

        def out(self, code, body, kind="application/json", **more):
            body = body if isinstance(body, bytes) else json.dumps(body).encode()
            self.send_response(code)
            for k, v in {"Content-Type": kind, "Content-Length": len(body), **more}.items():
                self.send_header(k.replace("_", "-"), str(v))
            self.end_headers()
            self.wfile.write(body)

        def do_POST(self):
            self.rfile.read(int(self.headers.get("Content-Length", 0)))
            self.out(200, {"access_token": "pretend", "expires_in": 3600})

        def do_GET(self):
            u = urllib.parse.urlsplit(self.path)
            q = dict(urllib.parse.parse_qsl(u.query))
            base = f"http://127.0.0.1:{port}"
            path = urllib.parse.unquote(u.path)
            if path.startswith("/store/"):
                # (where files are really kept: without the sign-in, in pieces when asked)
                if self.headers.get("Authorization"):
                    return self.out(400, {"error": "the sign-in was sent to a stranger"})
                b = of(path[7:]).read_bytes()
                r = re.match(r"bytes=(\d+)-(\d*)", self.headers.get("Range", ""))
                if r:
                    a, z = int(r[1]), min(int(r[2] or len(b) - 1), len(b) - 1)
                    return self.out(206, b[a:z + 1], "video/mp4", Content_Range=f"bytes {a}-{z}/{len(b)}", Accept_Ranges="bytes")
                return self.out(200, b, "application/octet-stream", Accept_Ranges="bytes")
            if self.headers.get("Authorization") != "Bearer pretend":
                return self.out(401, {})
            path = path.removeprefix("/v1.0/me/drive")
            if path == "/root/delta":
                return self.out(200, {"value": [], "@odata.deltaLink": f"{base}/v1.0/me/drive/root/delta?token=later"})
            if path == "/root":
                return self.out(200, about(cloud))
            m = re.fullmatch(r"/items/([^/]+)(/.*)?", path)
            p, what = of(m[1]), m[2] or ""
            if what == "/children":
                if p.name == "Personal Vault":
                    return self.out(423, {"error": {"code": "resourceLocked"}})
                if p.name == "Island" and not said["slow down"]:
                    said["slow down"] = 1
                    return self.out(429, {}, Retry_After=1)
                kids, a = sorted(p.iterdir()), int(q.get("$skiptoken", 0))
                v = {"value": [about(k) for k in kids[a:a + 15]]}
                if a + 15 < len(kids):
                    v["@odata.nextLink"] = f"{base}{u.path}?$skiptoken={a + 15}"
                return self.out(200, v)
            if what == "/content":
                return self.out(302, b"", Location=f"{base}/store/{m[1]}")
            if what.startswith("/thumbnails/"):
                from PIL import Image
                time.sleep(0.05)
                if p.suffix == ".mp4":
                    im = Image.new("RGB", (800, 450), (90, 90, 160))
                else:
                    im = Image.open(p)
                    im.thumbnail((800, 800))
                b = io.BytesIO()
                im.save(b, "JPEG", quality=80)
                return self.out(200, b.getvalue(), "image/jpeg")
            return self.out(200, about(p) | {"@microsoft.graph.downloadUrl": f"{base}/store/{m[1]}"})

    http.server.ThreadingHTTPServer(("127.0.0.1", port), H).serve_forever()


if sys.argv[1] == "make":
    make(Path(sys.argv[2]))
else:
    serve(Path(sys.argv[2]), int(sys.argv[3]))
