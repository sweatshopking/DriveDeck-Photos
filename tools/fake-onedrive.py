#!/usr/bin/env python3
# SPDX-FileCopyrightText: © 2026 sweatshopking
# SPDX-License-Identifier: GPL-3.0-or-later
"""A pretend OneDrive for tools/shot.sh (DDP_ONLINE=1), in its sandbox: photos of the made-up
library that are only online.  fake-onedrive.py make DIR | serve DIR PORT"""
import base64, calendar, functools, http.server, io, itertools, json, operator, os, re, subprocess, sys, threading, time, urllib.parse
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
        # an HDR photo: only the file itself says that it is one
        import hdr_sample
        hdr_sample.make(cloud / "Pictures/Far/sun.jpg", "2023:11:27 18:00:00")
        os.utime(cloud / "Pictures/Far/sun.jpg", (1_701_000_000,) * 2)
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

    def lost(what):
        # (asked for by a test: the next change of this kind is made, and its answer never comes)
        f = top / f"lose-{what}"
        there = f.exists()
        f.unlink(missing_ok=True)
        return there

    def tag(p):
        return f'"{p.stat().st_mtime_ns},{p.stat().st_size}"'
    happened = []       # deleted, or got back, by id: what the list tells of later

    # (an id stays with a file wherever it goes, as in the real one)
    ids, at = {cloud: "root!0"}, {"root!0": cloud}

    def ident(p):
        if p not in ids:
            i = "X!" + str(p.relative_to(cloud)).encode().hex()
            while i in at:
                i += "00"
            ids[p], at[i] = i, p
        return ids[p]

    def of(i):
        # (one it told of before it was started again)
        return at[i] if i in at else cloud / bytes.fromhex(i[2:]).decode()

    def goes(p, to):
        i = ident(p)
        p.rename(to)
        del ids[p]
        ids[to], at[i] = i, to

    def quick_xor(b):
        """OneDrive's own sum of a file: every byte 11 bits further round 160, then its length."""
        n = 0
        for at in range(160):
            x = functools.reduce(operator.xor, b[at::160], 0)
            n ^= x << (at * 11 % 160)
        n = (n & (1 << 160) - 1) ^ (n >> 160) ^ (len(b) << 96)
        return base64.b64encode(n.to_bytes(20, "little")).decode()

    def about(p):
        st = p.stat()
        when = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(st.st_mtime))
        v = {"id": ident(p), "name": p.name, "size": st.st_size, "eTag": tag(p), "fileSystemInfo": {"lastModifiedDateTime": when}}
        if p == cloud:
            return v | {"root": {}, "folder": {}}
        v["parentReference"] = {"id": ident(p.parent)}
        if p.is_dir():
            return v | {"folder": {"childCount": 1}}
        v["file"] = {"hashes": {"quickXorHash": quick_xor(p.read_bytes())}}
        if p.suffix == ".mp4":
            return v | {"video": {"duration": 6000, "width": 1280, "height": 720}}
        n = int(re.sub(r"\D", "", p.stem) or 0)
        w, h = ((1600, 1200), (1200, 1600), (1800, 1000))[n % 3]
        return v | {"image": {"width": w, "height": h}, "photo": {"takenDateTime": when, "cameraMake": "Pretend", "cameraModel": "One"}}

    sessions, numbers = {}, itertools.count()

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
            sent = self.rfile.read(int(self.headers.get("Content-Length", 0)))
            if self.path == "/v1.0/$batch":
                time.sleep(0.2)
                return self.out(200, {"responses": [{"id": r["id"], "status": 200, "body": {"url":
                    f"http://127.0.0.1:{port}/thumb/" + re.search(r"/items/([^/]+)/thumbnails/0/large$", r["url"])[1]}}
                    for r in reversed(json.loads(sent)["requests"])]})
            m = re.fullmatch(r"/v1.0/me/drive/items/([^/]+)/children", urllib.parse.unquote(self.path))
            if m:
                d = of(m[1]) / json.loads(sent)["name"]
                d.mkdir()
                return self.out(201, about(d))
            m = re.fullmatch(r"/v1.0/me/drive/items/([^/:]+):/(.+):/createUploadSession", urllib.parse.unquote(self.path))
            if m:
                if not self.allowed():
                    return self.out(401, {})
                n = f"s{next(numbers)}"
                sessions[n] = {"dir": of(m[1]), "name": m[2], "item": json.loads(sent)["item"], "got": b"", "cut": 0}
                return self.out(200, {"uploadUrl": f"http://127.0.0.1:{port}/up/{n}", "nextExpectedRanges": ["0-"]})
            m = re.fullmatch(r"/v1.0/me/drive/items/([^/]+)/restore", urllib.parse.unquote(self.path))
            if m:
                if not (top / "cloud-bin" / m[1]).exists():
                    return self.out(404, {"error": {"code": "itemNotFound"}})
                (top / "cloud-bin" / m[1]).rename(of(m[1]))
                happened.append(m[1])
                return self.out(200, about(of(m[1])))
            # (each use of a sign-in gives a new one; one with "other" in it is somebody else's)
            was = urllib.parse.parse_qs(sent.decode()).get("refresh_token", [""])[0]
            who = "pretend other" if "other" in was else "pretend"
            self.out(200, {"access_token": who, "expires_in": 3600, "refresh_token": was + ", renewed"})

        def allowed(self):
            return self.headers.get("Authorization") in ("Bearer pretend", "Bearer pretend other")

        def do_PATCH(self):
            v = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            p = of(urllib.parse.unquote(self.path).split("/items/")[1])
            if not self.allowed():
                return self.out(401, {})
            to = (of(v["parentReference"]["id"]) if "parentReference" in v else p.parent) / v.get("name", p.name)
            if to != p:
                if to.name.lower() in [k.name.lower() for k in to.parent.iterdir() if k != p]:
                    return self.out(409, {"error": {"code": "nameAlreadyExists"}})
                goes(p, to)
            if "fileSystemInfo" in v:
                t = calendar.timegm(time.strptime(v["fileSystemInfo"]["lastModifiedDateTime"], "%Y-%m-%dT%H:%M:%SZ"))
                os.utime(to, (t, t))
            self.out(200, about(to))

        def piece(self, b):
            # (as Microsoft's: no sign-in here, the pieces in order, and nothing there until all of it is)
            s = sessions.get(self.path[4:])
            if not s or self.headers.get("Authorization"):
                return self.out(404 if not s else 400, {})
            a, z, size = map(int, re.fullmatch(r"bytes (\d+)-(\d+)/(\d+)", self.headers["Content-Range"]).groups())
            if a != len(s["got"]) or z - a + 1 != len(b):
                return self.out(416, {})
            if z + 1 < size and len(b) % 327680:
                return self.out(400, {})
            s["got"] += b
            if a and not s["cut"]:
                # (the piece came, but the answer is lost on the way)
                s["cut"] = 1
                self.close_connection = True
                return self.connection.close()
            if len(s["got"]) < size:
                return self.out(202, {"nextExpectedRanges": [f"{len(s['got'])}-"]})
            del sessions[self.path[4:]]
            p, n = s["dir"] / s["name"], 1
            while p.exists():
                assert s["item"]["@microsoft.graph.conflictBehavior"] == "rename"
                p, n = p.with_name(f"{Path(s['name']).stem} {n}{p.suffix}"), n + 1
            p.write_bytes(s["got"])
            when = calendar.timegm(time.strptime(s["item"]["fileSystemInfo"]["lastModifiedDateTime"], "%Y-%m-%dT%H:%M:%SZ"))
            os.utime(p, (when, when))
            v = about(p)
            v.pop("photo", None)
            self.out(201, v)

        def do_PUT(self):
            b = self.rfile.read(int(self.headers["Content-Length"]))
            if self.path.startswith("/up/"):
                return self.piece(b)
            u = urllib.parse.unquote(self.path).split("/items/")[1].split("?")[0]
            if not self.allowed():
                return self.out(401, {})
            m = re.fullmatch(r"([^/:]+):/(.+):/content", u)
            p = of(m[1]) / m[2] if m else of(u.removesuffix("/content"))
            if m and p.exists():
                return self.out(409, {"error": {"code": "nameAlreadyExists"}})
            if not m and self.headers.get("If-Match") not in (None, tag(p)):
                return self.out(412, {"error": {"code": "preconditionFailed"}})
            p.write_bytes(b)
            if lost("put"):
                self.close_connection = True
                return self.connection.close()
            v = about(p)
            v.pop("photo", None)
            self.out(201 if m else 200, v)

        def do_DELETE(self):
            if self.path.startswith("/up/"):
                return self.out(204 if sessions.pop(self.path[4:], None) else 404, b"")
            m = re.fullmatch(r"/v1.0/me/drive/items/([^/]+)", urllib.parse.unquote(self.path))
            if not self.allowed() or not m or not of(m[1]).exists():
                return self.out(404, {})
            (top / "cloud-bin").mkdir(exist_ok=True)
            of(m[1]).rename(top / "cloud-bin" / m[1])
            happened.append(m[1])
            if lost("delete"):
                self.close_connection = True
                return self.connection.close()
            self.out(204, b"")

        def preview(self, p):
            from PIL import Image
            time.sleep(0.05)
            if p.suffix == ".mp4":
                im = Image.new("RGB", (800, 450), (90, 90, 160))
            else:
                im = Image.open(p)
                im.thumbnail((800, 800))
            b = io.BytesIO()
            im.save(b, "JPEG", quality=80)
            self.out(200, b.getvalue(), "image/jpeg")

        def do_GET(self):
            u = urllib.parse.urlsplit(self.path)
            q = dict(urllib.parse.parse_qsl(u.query))
            base = f"http://127.0.0.1:{port}"
            path = urllib.parse.unquote(u.path)
            if path.startswith("/up/"):
                s = sessions.get(path[4:])
                return self.out(200, {"nextExpectedRanges": [f"{len(s['got'])}-"]}) if s else self.out(404, {})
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
            if path.startswith("/thumb/") and not self.headers.get("Authorization"):
                return self.preview(of(path[7:]))
            if not self.allowed():
                return self.out(401, {})
            path = path.removeprefix("/v1.0/me/drive")
            if path == "":
                return self.out(200, {"id": "pretend", "driveType": "personal", "owner": {"user": {"displayName": "Pretend Person"}}})
            if path == "/root/delta":
                if q.get("token", "").startswith("later"):
                    # (of a folder that's deleted, only that it is)
                    new = [about(of(i)) if of(i).exists() else {"id": i, "deleted": {}} for i in happened[int(q["token"][5:]):]]
                    return self.out(200, {"value": new, "@odata.deltaLink": f"{base}/v1.0/me/drive/root/delta?token=later{len(happened)}"})
                if not said["slow down"]:
                    said["slow down"] = 1
                    return self.out(429, {}, Retry_After=1)
                every, a = [cloud, *sorted(cloud.rglob("*"))], int(q.get("token", 0))
                on = {"@odata.nextLink": f"{base}/v1.0/me/drive/root/delta?token={a + 25}"} if a + 25 < len(every) else {
                    "@odata.deltaLink": f"{base}/v1.0/me/drive/root/delta?token=later{len(happened)}"}
                return self.out(200, {"value": [about(p) for p in every[a:a + 25]], **on})
            if path == "/special/photos":
                return self.out(200, about(cloud / "Pictures"))
            if path == "/root":
                other = self.headers.get("Authorization") == "Bearer pretend other"
                return self.out(200, about(cloud) | ({"id": "root!1"} if other else {}))
            if path.startswith("/special/"):
                return self.out(404, {})
            m = re.fullmatch(r"/root:/(.+):", path)
            if m:
                return self.out(200, about(cloud / m[1])) if (cloud / m[1]).is_dir() else self.out(404, {})
            m = re.fullmatch(r"/items/([^/:]+):/(.+?):?", path)
            if m:
                p = of(m[1]) / m[2]
                return self.out(200, about(p)) if p.exists() else self.out(404, {})
            m = re.fullmatch(r"/items/([^/]+)(/.*)?", path)
            p, what = of(m[1]), m[2] or ""
            if what == "/children":
                if p.name == "Personal Vault":
                    return self.out(423, {"error": {"code": "resourceLocked"}})
                kids, a = sorted(p.iterdir()), int(q.get("$skiptoken", 0))
                r = re.fullmatch(r"name ge '(.*)' and name le '(.*)'", q.get("$filter", ""))
                if r:
                    kids = [k for k in kids if r[1].replace("''", "'") <= k.name <= r[2].replace("''", "'")][:200]
                    return self.out(200, {"value": [{"id": ident(k), "thumbnails": [{"large": {"url": f"{base}/thumb/{ident(k)}"}}]} for k in kids]})
                v = {"value": [about(k) for k in kids[a:a + 15]]}
                if a + 15 < len(kids):
                    v["@odata.nextLink"] = f"{base}{u.path}?$skiptoken={a + 15}"
                return self.out(200, v)
            if what == "/content":
                return self.out(302, b"", Location=f"{base}/store/{m[1]}")
            if what.startswith("/thumbnails/"):
                return self.preview(p)
            return self.out(200, about(p) | {"@microsoft.graph.downloadUrl": f"{base}/store/{m[1]}"})

    http.server.ThreadingHTTPServer(("127.0.0.1", port), H).serve_forever()


if sys.argv[1] == "make":
    make(Path(sys.argv[2]))
else:
    serve(Path(sys.argv[2]), int(sys.argv[3]))
