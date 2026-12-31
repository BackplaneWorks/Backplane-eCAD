"""Compare the countersunk slot in seven board-only formats.

Pass the native CLI, KiCad CLI, compiled test/step/verify.cpp and the
qa/data/pcbnew/odbpp/slot_machining.kicad_pcb fixture, in that order.
"""
from collections import Counter
from pathlib import Path
import os
import shutil
import subprocess
import sys
import tempfile

import numpy as np

import mesh_geometry
import parts_3d
import u3d_diff


def solid(reader, filename):
    r = subprocess.run([reader, "--solids", filename], capture_output=True, text=True, check=True)
    assert "invalid" not in r.stderr, (filename, r.stderr)
    row, = [line for line in r.stdout.splitlines() if line.startswith("SOLID ")]
    return np.array(row.split()[1:], float)


def mesh(filename, native):
    if filename.suffix == ".ply":
        triangles = parts_3d.ply(filename)["all"]
    else:
        triangles = np.array(mesh_geometry.triangles(filename))
    if native:
        edges = Counter()
        for tri in triangles:
            a, b, c = map(tuple, tri)
            edges.update([(a, b), (b, c), (c, a)])
        broken = [(a, b) for (a, b), n in edges.items() if a == b or n != 1 or edges[b, a] != 1]
        assert not broken, (filename, len(broken), broken[:2])
    return parts_3d.measured(triangles)


def main(cli, oracle, reader, fixture):
    u3d_diff.KICAD = str(oracle)
    with tempfile.TemporaryDirectory() as tmp:
        board = Path(shutil.copy2(fixture, tmp))
        for kind in ("step", "brep", "xao", "stl", "glb", "ply"):
            files = []
            for exe, stem in ((oracle, "ref"), (cli, "native")):
                out = board.with_name(f"{stem}.{kind}")
                subprocess.run([exe, "pcb", "export", kind, "--board-only", "-o", out, board],
                               cwd=tmp, env=dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1"),
                               check=True, timeout=180, stdout=subprocess.DEVNULL)
                files.append(out)
            if kind in ("step", "brep", "xao"):
                ref, got = (solid(reader, f) for f in files)
                np.testing.assert_allclose(got, ref, atol=1e-6, rtol=0)
            else:
                area, volume, box = mesh(files[0], False)
                a, v, b = mesh(files[1], True)
                np.testing.assert_allclose(b, box, atol=0.01, rtol=0)
                np.testing.assert_allclose([a, v], [area, volume], rtol=0.001)
            print(kind, "passed", flush=True)
        errors = u3d_diff.compare(str(cli), str(board), ["--board-only"], "u3d")
        assert errors == [], errors
        print("u3d passed")


if __name__ == "__main__":
    main(*(Path(f).resolve() for f in sys.argv[1:]))
