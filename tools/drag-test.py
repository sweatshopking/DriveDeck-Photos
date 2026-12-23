#!/usr/bin/env python3
"""Drags files onto Photos from another window with the mouse, or pastes them with Ctrl+V: for
tools/shot.sh (DDP_DRAG=drag|over|paste), on the sandbox's own desktop.
  drag-test.py drag|over|paste FILE..."""
import os, socket, struct, subprocess, sys, time


class Input:
    """KWin's pretend mouse and keyboard, for tests: plain Wayland, a few requests of it."""

    def __init__(self):
        self.s = socket.socket(socket.AF_UNIX)
        self.s.connect(os.path.join(os.environ["XDG_RUNTIME_DIR"], os.environ["WAYLAND_DISPLAY"]))
        self.ask(1, 1, struct.pack("<I", 2))  # wl_display.get_registry
        self.ask(1, 0, struct.pack("<I", 3))  # wl_display.sync
        got = b""
        name = None
        while True:
            got += self.s.recv(65536)
            while len(got) >= 8 and len(got) >= (n := struct.unpack("<I", got[4:8])[0] >> 16):
                who, what = struct.unpack("<II", got[:8])
                if who == 2 and what & 0xFFFF == 0:
                    num, size = struct.unpack("<II", got[8:16])
                    if got[16:16 + size - 1] == b"org_kde_kwin_fake_input":
                        name = num
                got = got[n:]
                if who == 3:
                    assert name is not None, "KWin has no pretend input here"
                    self.ask(2, 0, struct.pack("<I", name) + self.text("org_kde_kwin_fake_input") + struct.pack("<II", 4, 4))
                    self.ask(4, 0, self.text("test") + self.text("test"))
                    return

    def text(self, t):
        b = t.encode() + b"\0"
        return struct.pack("<I", len(b)) + b + b"\0" * (-len(b) % 4)

    def ask(self, who, what, data):
        self.s.sendall(struct.pack("<II", who, (len(data) + 8) << 16 | what) + data)

    def at(self, x, y):
        self.ask(4, 9, struct.pack("<ii", x * 256, y * 256))
        time.sleep(0.03)

    def button(self, down):
        self.ask(4, 2, struct.pack("<II", 0x110, down))
        time.sleep(0.2)

    def key(self, code, down):
        self.ask(4, 10, struct.pack("<II", code, down))
        time.sleep(0.05)


def window(files):
    from PySide6.QtCore import QMimeData, Qt, QUrl
    from PySide6.QtGui import QDrag
    from PySide6.QtWidgets import QApplication, QWidget

    class W(QWidget):
        def mousePressEvent(self, _):
            d, m = QDrag(self), QMimeData()
            m.setUrls([QUrl.fromLocalFile(f) for f in files])
            d.setMimeData(m)
            print("drag: ended as", d.exec(Qt.CopyAction | Qt.MoveAction, Qt.CopyAction), flush=True)

    a = QApplication([])
    w = W()
    w.resize(300, 300)
    w.show()
    a.exec()


how, files = sys.argv[1], sys.argv[2:]
if how == "window":
    window(files)
    sys.exit()
time.sleep(4)
if how == "paste":
    uris = "".join(f"file://{f}\r\n" for f in files)
    subprocess.run(["wl-copy", "--type", "text/uri-list"], input=uris.encode(), check=True)
else:
    subprocess.Popen([sys.executable, __file__, "window", *files])
time.sleep(2.5)
i = Input()
if how == "paste":
    i.at(1200, 600)
    i.button(1), i.button(0)
    i.key(29, 1), i.key(47, 1), i.key(47, 0), i.key(29, 0)
else:
    i.at(800, 480)
    i.button(1)
    for n in range(30):
        i.at(800 - n * 20, 480 - n * 8)
    if how == "drag":
        i.button(0)
print("drag: done", flush=True)
time.sleep(30)
