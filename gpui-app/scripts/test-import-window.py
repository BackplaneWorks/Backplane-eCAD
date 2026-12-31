"""Run the ignored GPUI import test on a private X server with the GTK portal.

Usage: KICAD_BLOOD_CLI=... python3 scripts/test-import-window.py TEST_BINARY INPUT...
Requires Xvfb, xwininfo, xclip, libXtst, dbus-run-session and xdg-desktop-portal-gtk.
"""
import ctypes as c
import os
from pathlib import Path
import re
import subprocess as sp
import sys
import tempfile
import time


def interactive(binary):
    x = c.CDLL("libX11.so.6")
    xt = c.CDLL("libXtst.so.6")
    x.XOpenDisplay.restype = c.c_void_p
    display = c.c_void_p(x.XOpenDisplay(None))
    assert display.value
    def key(name, control=False, alt=False):
        codes = [x.XKeysymToKeycode(display, x.XStringToKeysym(k)) for k in
                 ([b"Control_L", name] if control else [b"Alt_L", name] if alt else [name])]
        for code in codes:
            xt.XTestFakeKeyEvent(display, code, True, 0)
        for code in reversed(codes):
            xt.XTestFakeKeyEvent(display, code, False, 0)
        x.XSync(display, False)
        time.sleep(.2)

    proc = sp.Popen([binary, "--ignored", "--nocapture", "import_project_window"])
    try:
        for title, value in [("Open File", os.environ["ECAD_IMPORT_FILE"]),
                             ("Open Folder", os.environ["ECAD_IMPORT_FOLDER"]),
                             ("Save File", None)]:
            until = time.monotonic() + 65
            while True:
                tree = sp.check_output(["xwininfo", "-root", "-tree"], text=True)
                match = re.search(r'(0x[0-9a-f]+) "' + title + '"', tree)
                if match:
                    break
                if time.monotonic() > until or proc.poll() is not None:
                    raise RuntimeError(f"Waiting for {title}\n{tree[:900]}")
                time.sleep(.1)
            time.sleep(.6)
            x.XSetInputFocus(display, int(match[1], 16), 2, 0)
            print(title, flush=True)
            if title == "Open Folder":
                # Home goes directly to the isolated import destination.
                key(b"Home", alt=True)
                time.sleep(.7)
                bounds = re.search(r"(\d+)x(\d+)\+([0-9]+)\+([0-9]+)", tree[match.end():].splitlines()[0])
                width, height, left, top = map(int, bounds.groups())
                xt.XTestFakeMotionEvent(display, -1, left + width - 76, top + height - 21, 0)
                for pressed in [True, False]:
                    xt.XTestFakeButtonEvent(display, 1, pressed, 0)
                x.XSync(display, False)
                continue
            elif value:
                sp.run(["xclip", "-selection", "clipboard", "-i"], input=value.encode(), check=True)
                key(b"l", True)
                key(b"a", True)
                key(b"v", True)
                time.sleep(.6)
            key(b"Return")
        assert proc.wait(timeout=90) == 0
        assert (Path(os.environ["ECAD_IMPORT_FOLDER"]) / "import-report.txt").is_file()
    finally:
        if proc.poll() is None:
            proc.terminate()
            proc.wait()


def isolated(binary, source):
    with tempfile.TemporaryDirectory() as home:
        root = Path(home)
        dest = root / "import destination"
        dest.mkdir()
        (root / ".runtime").mkdir(mode=0o700)
        config = root / ".config/xdg-desktop-portal"
        config.mkdir(parents=True)
        (config / "portals.conf").write_text("[preferred]\ndefault=gtk\n")
        env = dict(os.environ, HOME=str(dest), XDG_RUNTIME_DIR=str(root / ".runtime"), XDG_CONFIG_HOME=str(config.parent),
                   XDG_DATA_HOME=str(root / ".local/share"), XDG_CACHE_HOME=str(root / ".cache"),
                   XDG_CURRENT_DESKTOP="Xfce", GTK_USE_PORTAL="0", GIO_USE_VFS="local", GIO_USE_VOLUME_MONITOR="unix", GDK_BACKEND="x11", LC_ALL="C.UTF-8",
                   ECAD_IMPORT_FILE=str(source.resolve()), ECAD_IMPORT_FOLDER=str(dest),
                   LIBGL_ALWAYS_SOFTWARE="1")
        for name in ("WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS", "DISPLAY", "XAUTHORITY"):
            env.pop(name, None)
        xv = sp.Popen(["Xvfb", "-displayfd", "1", "-screen", "0", "1440x900x24", "-nolisten", "tcp"],
                      env=env, stdout=sp.PIPE)
        try:
            number = int(xv.stdout.readline())
            env["DISPLAY"] = f":{number}"
            sp.run(["dbus-run-session", "--", sys.executable, __file__, "--inside", binary], env=env, check=True)
        finally:
            xv.terminate()
            xv.wait()


if __name__ == "__main__":
    if sys.argv[1] == "--inside":
        interactive(sys.argv[2])
    else:
        assert len(sys.argv) >= 3
        for source in sys.argv[2:]:
            isolated(sys.argv[1], Path(source))
