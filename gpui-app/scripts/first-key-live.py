"""Linux window test: a tool's key starts at the cursor, as in KiCad, and with "First hotkey selects tool" on only takes
the tool up. Needs Xvfb and ImageMagick's `import`. Pass the editor binary. It draws a track with X and a wire with W, in a display of its own."""
import ctypes as c
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time

BOARD = ('(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.99") (general (thickness 1.6)) (paper "A4") '
         '(layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) '
         '(gr_rect (start 50 50) (end 150 110) (stroke (width 0.1) (type solid)) (fill no) (layer "Edge.Cuts") (uuid "00000000-0000-4000-8000-000000000001")))')
SHEET = ('(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.99") (uuid "00000000-0000-4000-8000-000000000002") '
         '(paper "A4") (lib_symbols) (sheet_instances (path "/" (page "1"))))')
END = 0xff57


class Screen:
    def __init__(self, name):
        self.x, self.t = c.CDLL("libX11.so.6"), c.CDLL("libXtst.so.6")
        self.x.XOpenDisplay.restype = c.c_void_p
        self.on = c.c_void_p(self.x.XOpenDisplay(name.encode()))
        assert self.on.value

    def move(self, x, y):
        for px in (x - 4, x):
            self.t.XTestFakeMotionEvent(self.on, 0, px, y, 0)
            self.x.XSync(self.on, 0)
            time.sleep(.15)

    def key(self, sym):
        code = self.x.XKeysymToKeycode(self.on, c.c_ulong(sym))
        for down in (1, 0):
            self.t.XTestFakeKeyEvent(self.on, code, down, 0)
            self.x.XSync(self.on, 0)
            time.sleep(.05)
        time.sleep(.25)

    def click(self):
        for down in (1, 0):
            self.t.XTestFakeButtonEvent(self.on, 1, down, 0)
            self.x.XSync(self.on, 0)
            time.sleep(.05)
        time.sleep(.2)


def settle(display, app):
    """Until the window shows its drawing and nothing changes in it any more."""
    before = None
    for _ in range(120):
        assert app.poll() is None
        picture = subprocess.run(["import", "-display", display, "-window", "root", "rgb:-"], stdout=subprocess.PIPE, check=True).stdout
        if picture == before and len(set(picture[::997])) > 8:
            return
        before = picture
        time.sleep(.5)
    raise SystemExit("The window never came to rest")


def drawn(editor, display, name, text, item, key, presses, immediate, show=None):
    """How many of `item` are in the file after the key was pressed that often at one place and End at another."""
    with tempfile.TemporaryDirectory(prefix="keys-") as tmp:
        file, endpoint = Path(tmp) / name, Path(tmp) / "sock"
        file.write_text(text)
        kept = Path(tmp) / "kicad-blood"
        kept.mkdir()
        if immediate is not None:
            (kept / "keys.json").write_text(json.dumps(dict(immediate_actions=immediate)))
        env = dict(os.environ, DISPLAY=display, HOME=tmp, XDG_CONFIG_HOME=tmp)
        env.pop("WAYLAND_DISPLAY", None)
        with subprocess.Popen([editor, "--ipc", endpoint, file], env=env, stderr=subprocess.DEVNULL) as app:
            try:
                for _ in range(300):
                    if endpoint.exists() or app.poll() is not None:
                        break
                    time.sleep(.1)
                assert endpoint.exists(), app.poll()
                settle(display, app)
                screen = Screen(display)
                screen.move(760, 420)
                screen.key(0xff1b)
                for _ in range(presses):
                    screen.key(ord(key))
                screen.move(900, 480)
                if show:
                    subprocess.run(["import", "-display", display, "-window", "root", show])
                screen.key(END)
                screen.key(0xff1b)
                with socket.socket(socket.AF_UNIX) as client:
                    client.settimeout(20)
                    client.connect(str(endpoint))
                    ask = dict(id=1, cmd="action.run", params=dict(frame=2 if item == "wire" else 3, action="common.Control.save"))
                    client.sendall((json.dumps(ask) + "\n").encode())
                    reply = json.loads(client.makefile("rb").readline())
                assert reply["ok"] and reply["result"]["status"] == 0, reply
                time.sleep(.5)
                return file.read_text().count("(" + item)
            finally:
                app.terminate()


def main(editor):
    with subprocess.Popen(["Xvfb", "-displayfd", "1", "-screen", "0", "1600x1000x24", "-nolisten", "tcp"], stdout=subprocess.PIPE) as xvfb:
        try:
            display = ":" + str(int(xvfb.stdout.readline()))
            wrong = 0
            for name, text, item, key in (("t.kicad_pcb", BOARD, "segment", "x"), ("t.kicad_sch", SHEET, "wire", "w")):
                for presses, immediate, want in ((1, None, True), (1, False, False), (2, False, True)):
                    got = 0 < drawn(editor, display, name, text, item, key, presses, immediate, os.environ.get("KEYS_PICTURE"))
                    print(f"{key} pressed {presses} times, starts at once: {immediate}: {item} {got}, expected {want}")
                    wrong += got != want
            raise SystemExit(wrong)
        finally:
            xvfb.terminate()


if __name__ == "__main__":
    main(sys.argv[1])
