"""A board named from the working directory keeps its own 3D models where the system has neither /proc nor PWD, as on Windows.

usage: relative_path.py PROGRAM BOARD    (Linux, needs bwrap; the board has models under ${KIPRJMOD})
"""
import os, subprocess, sys, tempfile
from pathlib import Path

program, board = Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve()
env = os.environ | {"BLOOD_KICAD_NO_BRIDGE": "1"}
bad = 0
with tempfile.TemporaryDirectory() as out:
    for kind in ("vrml", "glb"):
        made = {}
        for way, folder, name in (("full", board.parent, board), ("bare", board.parent, board.name), ("folder", board.parent.parent, f"{board.parent.name}/{board.name}")):
            file = Path(out) / f"{way}.{kind}"
            subprocess.run(["bwrap", "--dev-bind", "/", "/", "--tmpfs", "/proc", "--chdir", folder, "env", "-u", "PWD", program, "pcb", "export", kind, "-o", file, name], env=env, check=True, capture_output=True)
            made[way] = file.read_bytes()
        for way in ("bare", "folder"):
            same = made[way] == made["full"]
            bad += not same
            print(kind, way, "same" if same else f"DIFFERENT: {len(made[way])} bytes, {len(made['full'])} with the full path")
sys.exit(bool(bad))
