"""Linux window test. Pass the editor binary, KiCad source tree and reference CLI."""
import ctypes as c
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
import time


def call(endpoint, action):
    params = dict(frame=3, action=action)
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(20)
        client.connect(str(endpoint))
        client.sendall((json.dumps(dict(id=1, cmd="action.run", params=params)) + "\n").encode())
        reply = json.loads(client.makefile("rb").readline())
    assert reply["ok"] and reply["result"]["status"] == 0, (action, reply)
    time.sleep(.15)


def exercise(display, endpoint, board, oracle):
    x = c.CDLL("libX11.so.6")
    xt = c.CDLL("libXtst.so.6")
    x.XOpenDisplay.restype = c.c_void_p
    connection = c.c_void_p(x.XOpenDisplay(display.encode()))
    assert connection.value
    enter = x.XKeysymToKeycode(connection, 0xff0d)
    try:
        call(endpoint, "pcbnew.BoardStructure.drawFlexRegion")
        for px, py in [(640, 445), (880, 445), (880, 565), (640, 565), (640, 445)]:
            xt.XTestFakeMotionEvent(connection, 0, px, py, 0)
            x.XSync(connection, 0)
            time.sleep(.1)
            for down in (1, 0):
                xt.XTestFakeButtonEvent(connection, 1, down, 0)
                x.XSync(connection, 0)
                time.sleep(.1)
        for _ in range(4):  # name, new flex stack, copper and dielectric thickness
            for down in (1, 0):
                xt.XTestFakeKeyEvent(connection, enter, down, 0)
                x.XSync(connection, 0)
            time.sleep(.25)
    finally:
        x.XCloseDisplay(connection)
    call(endpoint, "common.Control.save")
    companion = Path(str(board) + ".backplane.json")
    data = companion.read_bytes()
    structure = json.loads(data)["items"]["root"]["board_structure"]
    assert len(structure["regions"]) == 1 and structure["stacks"][0]["kind"] == "flex"
    assert len(structure["regions"][0]["shape"]["outline"]) == 4
    subprocess.run([oracle, "pcb", "structure", board], check=True)
    call(endpoint, "common.Interactive.undo")
    call(endpoint, "common.Control.save")
    assert not companion.exists()
    call(endpoint, "common.Interactive.redo")
    call(endpoint, "common.Control.save")
    assert companion.read_bytes() == data
    print("Flex region drawn, validated, undone and restored byte for byte")


def run(editor, source, oracle):
    with tempfile.TemporaryDirectory(prefix="flex-") as tmp:
        board = Path(tmp) / "rigid-flex-bridge.kicad_pcb"
        shutil.copyfile(Path(source) / "demos/backplane-structure" / board.name, board)
        endpoint = Path(tmp) / "sock"
        # Always use a private display. Generated input cannot reach a desktop session.
        with subprocess.Popen(["Xvfb", "-displayfd", "1", "-screen", "0", "1600x1000x24",
                               "-nolisten", "tcp"], stdout=subprocess.PIPE) as xvfb:
            try:
                display = ":" + str(int(xvfb.stdout.readline()))
                env = dict(os.environ, DISPLAY=display, HOME=tmp, XDG_CONFIG_HOME=tmp)
                env.pop("WAYLAND_DISPLAY", None)
                with subprocess.Popen([editor, "--ipc", endpoint, board], env=env) as app:
                    try:
                        for _ in range(300):
                            if endpoint.exists() or app.poll() is not None:
                                break
                            time.sleep(.1)
                        assert endpoint.exists(), app.poll()
                        time.sleep(2)
                        exercise(display, endpoint, board, oracle)
                    finally:
                        app.terminate()
            finally:
                xvfb.terminate()


if __name__ == "__main__":
    run(*sys.argv[1:])
