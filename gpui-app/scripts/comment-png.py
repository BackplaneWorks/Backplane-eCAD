#!/usr/bin/env python3
"""Check both editors on Linux with KiCad's ecc83 demo and a private X display.

Run with the editor binary, the directory containing ecc83-pp.kicad_pro and
an output directory. Requires Xvfb, i3, xdotool, Pillow and KICAD_BLOOD_LIB.
"""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
import time

from PIL import Image


@contextmanager
def running(env, *args, **options):
    child = subprocess.Popen(args, env=env, **options)
    try:
        yield child
    finally:
        child.terminate()
        try:
            child.wait(5)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait()


def wait_for(probe):
    end = time.monotonic() + 20
    while time.monotonic() < end:
        if result := probe():
            return result
        time.sleep(0.1)
    raise TimeoutError(probe)


def request(sock, cmd, **params):
    if not sock.exists():
        return None
    with socket.socket(socket.AF_UNIX) as conn:
        conn.settimeout(5)
        conn.connect(str(sock))
        conn.sendall(json.dumps(dict(cmd=cmd, params=params)).encode() + b"\n")
        return json.loads(conn.makefile("rb").readline())


def check(env, binary, root, out, kind):
    def x(*args):
        subprocess.run(["xdotool", *args], env=env, check=True)

    sock = root / (kind + ".sock")
    pics = root / "backplane-comments"
    with running(env, binary, "--ipc", sock, root / "demo" / ("ecc83-pp.kicad_" + kind)):
        wait_for(lambda: (request(sock, "selection.set", ids=["R1"]) or {}).get("ok"))
        chosen = request(sock, "selection.get")["result"]["ids"]
        assert len(chosen) == 1
        time.sleep(0.5)
        # Center ECC83's R1. Click the body away from its value field and pins.
        center = [136.271, 111.76] if kind == "pcb" else [157.48, 85.09]
        assert request(sock, "camera.set", center_mm=center, px_per_mm=40)["ok"]
        px, py = (648, 493) if kind == "pcb" else (716, 408)

        def open_menu():
            x("mousemove", str(px), str(py), "click", "3")
            time.sleep(0.4)
            return request(sock, "selection.get")["result"]["ids"]

        captures = []
        for via in ("key", "menu", "empty"):
            before = set(pics.glob("*.png"))
            if via == "key":
                x("key", "ctrl+semicolon")
            else:
                initial = ["C1"] if via == "menu" else []
                assert request(sock, "selection.set", ids=initial)["ok"]
                old = request(sock, "selection.get")["result"]["ids"]
                assert len(old) == len(initial) and old != chosen
                selected = open_menu()
                assert selected == chosen, (kind, via, old, selected, chosen)
                x("mousemove", str(px + 50), str(py + 15), "click", "1")
            time.sleep(0.4)
            x("type", "Check resistor")
            x("key", "Return")

            def complete_png():
                for candidate in set(pics.glob("*.png")) - before:
                    try:
                        with Image.open(candidate) as png:
                            png.load()
                        return candidate
                    except OSError:
                        pass  # The editor may still be writing the file.
                return None

            dest = out / f"ecad-{kind}-{via}.png"
            shutil.copyfile(wait_for(complete_png), dest)
            assert request(sock, "selection.get")["result"]["ids"] == chosen
            with Image.open(dest) as image:
                # Selection yellow inside the part, not the grid, background or nearby wires.
                w, h = image.size
                center = image.convert("RGB").crop((w // 4, h // 4, 3 * w // 4, 3 * h // 4))
                hits = sum(n for n, color in center.getcolors(w * h) if color == (255, 226, 106))
                assert hits > 100, (dest, hits)
                print(dest, hits, "selected pixels", flush=True)
                captures.append(image.convert("RGB").tobytes())
        assert captures[0] == captures[1] == captures[2], f"{kind}: right-click and keyboard captures differ"

        assert request(sock, "selection.set", ids=["C1", "R1"])["ok"]
        both = request(sock, "selection.get")["result"]["ids"]
        assert len(both) == 2 and open_menu() == both, f"{kind}: right click lost multi-selection"


def main(binary, demo, out):
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        shutil.copytree(demo, root / "demo")
        env = dict(os.environ, HOME=temp, XDG_RUNTIME_DIR=temp, XDG_CONFIG_HOME=temp,
                   XDG_DATA_HOME=temp, XDG_CACHE_HOME=temp)
        for key in ("WAYLAND_DISPLAY", "DISPLAY", "DBUS_SESSION_BUS_ADDRESS"):
            env.pop(key, None)
        with running(env, "Xvfb", "-displayfd", "1", "-screen", "0", "1500x950x24",
                     "-nolisten", "tcp", stdout=subprocess.PIPE) as server:
            env["DISPLAY"] = f":{int(server.stdout.readline())}"
            config = root / "i3.conf"
            config.write_text(f"ipc-socket {root}/i3.sock\nfont pango:monospace 8\ndefault_border none\n")
            with running(env, "i3", "-c", config):
                wait_for((root / "i3.sock").exists)
                for kind in ("pcb", "sch"):
                    check(env, binary, root, out, kind)


if __name__ == "__main__":
    main(*(Path(arg).resolve() for arg in sys.argv[1:]))
