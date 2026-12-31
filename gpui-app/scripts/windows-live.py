#!/usr/bin/env python3
"""Drives a running Backplane-eCAD over its socket: schematic, board, 3D view and multi-board files in windows of their own.
usage: windows-live.py KICAD_BLOOD_BINARY MULTIBOARD_SAMPLE_FOLDER   (Linux, macOS, Windows; on Linux run it under an own X display)"""
import json, os, shutil, socket, subprocess, sys, tempfile, time

WINDOWS = os.name == "nt"
app, sample = (os.path.abspath(p) for p in sys.argv[1:3])
tmp = tempfile.mkdtemp(prefix="ew")
design = os.path.join(tmp, "s")
shutil.copytree(sample, design)


class Editor:
    count = 0

    def __init__(self, target):
        Editor.count += 1
        name = f"ew-{os.getpid()}-{Editor.count}"
        self.at = rf"\\.\pipe\{name}" if WINDOWS else os.path.join(tmp, name)
        self.log = open(os.path.join(tmp, name + ".log"), "w+", errors="replace")
        self.p = subprocess.Popen([app, "--ipc", self.at, target], stdout=self.log, stderr=subprocess.STDOUT)

    def send(self, line):
        if WINDOWS:
            with open(self.at, "r+b", 0) as pipe:
                pipe.write(line)
                got = b""
                while not got.endswith(b"\n"):
                    got += pipe.read(65536)
                return got
        with socket.socket(socket.AF_UNIX) as s:
            s.settimeout(30)
            s.connect(self.at)
            s.sendall(line)
            got = b""
            while not got.endswith(b"\n"):
                more = s.recv(65536)
                if not more:
                    raise OSError("closed")
                got += more
            return got

    def call(self, cmd, **params):
        return json.loads(self.send((json.dumps({"id": 1, "cmd": cmd, "params": params}) + "\n").encode()).splitlines()[0])

    def windows(self):
        out = []
        for w in self.call("window.list")["result"]["windows"]:
            out.append([os.path.basename(p["path"]) if p["shows"] == "file" else p["shows"] for p in w["panes"]])
        return out

    def until(self, what, want):
        end, got = time.time() + 20, None
        while time.time() < end:
            assert self.p.poll() is None, f"{what}: the editor ended with {self.p.returncode}\n{self.said()}"
            try:
                got = self.windows()
                if got == want:
                    print("ok", what, got, flush=True)
                    return
            except (OSError, ValueError):
                pass
            time.sleep(0.2)
        raise AssertionError(f"{what}: {got}, not {want}\n{self.said()}")

    def said(self):
        self.log.flush()
        self.log.seek(0)
        return self.log.read()[-3000:]

    def end(self):
        self.p.terminate()
        self.p.wait(10)
        said = self.said()
        assert "panicked" not in said, said


e = Editor(os.path.join(design, "carrier", "carrier.kicad_pcb"))
try:
    e.until("the board", [["board"]])
    assert e.call("window.open", show="schematic")["ok"]
    e.until("its schematic in a second window", [["board"], ["schematic"]])
    assert e.call("window.open", show="3d")["ok"]
    e.until("the 3D view in a third", [["board"], ["schematic"], ["3d"]])
    assert e.call("window.open")["ok"]
    e.until("the board again", [["board"], ["schematic"], ["3d"], ["board"]])
    assert not e.call("window.open", show="x")["ok"] and not e.call("window.close", window=9)["ok"] and not e.call("window.close", window=0)["ok"]
    assert e.call("window.close", window=2)["ok"]
    e.until("the 3D window closed on its own", [["board"], ["schematic"], ["board"]])
    assert e.call("save")["ok"]
finally:
    e.end()

e = Editor(os.path.join(design, "sample_system.kicad_pro"))
try:
    e.until("a project with only multi-board files", [["project", "system.kicad_mbsch"]])
    assert e.call("window.list")["result"]["windows"][0]["panes"][0]["title"] == "sample_system.kicad_pro"
    for what in ("the assembly in a window of its own", "asked for again it is not opened twice"):
        assert e.call("window.open", path=os.path.join(design, "system.kicad_mbasm"))["ok"]
        e.until(what, [["project", "system.kicad_mbsch"], ["system.kicad_mbasm"]])
    assert e.call("window.open", path=os.path.join(design, "daughter", "daughter.kicad_pcb"))["ok"]
    e.until("a child board in a third", [["project", "system.kicad_mbsch"], ["system.kicad_mbasm"], ["board"]])
    assert e.call("window.close", window=1)["ok"]
    e.until("the assembly's window closed", [["project", "system.kicad_mbsch"], ["board"]])
finally:
    e.end()
shutil.rmtree(tmp, ignore_errors=True)
print("all passed")
