"""Run with native CLI, reference CLI, compiled test/step/verify.cpp and QA fixture directory."""
from math import pi, isclose
from pathlib import Path
import os
import shutil
import subprocess
import sys
import tempfile

import u3d_diff


def solids(reader, exe, board, options, target):
    subprocess.run([exe, "pcb", "export", "step", "--board-only", *options,
                    "-o", target, board], check=True, capture_output=True, timeout=180)
    result = subprocess.run([reader, "--solids", target], check=True, capture_output=True, text=True)
    assert "invalid" not in result.stderr, result.stderr
    return [tuple(map(float, line.split()[1:])) for line in result.stdout.splitlines()
            if line.startswith("SOLID ")]


def check_drills(exe, board, dest, commands):
    dest.mkdir()
    subprocess.run([exe, "pcb", "export", "drill", "-o", str(dest) + os.sep, board],
                   check=True, capture_output=True, timeout=90)
    lines = (dest / (board.stem + ".drl")).read_text().splitlines()
    actual = [line for line in lines if line.startswith(("T", "X"))]
    assert actual == commands, (board, exe, actual)


def main(cli, oracle, reader, fixtures):
    os.environ["BLOOD_KICAD_NO_BRIDGE"] = "1"
    u3d_diff.KICAD = str(oracle)
    # Board area less one round bore, then the area of the second cut.
    drills = {
        "issue23467": (15 * 10 - pi * 1.05**2, pi * .8**2 + .6 * 1.6,
                       ["T1C1.600", "T2C2.100", "T2", "X5.0Y-5.0", "T1", "X9.7Y-5.0G85X10.3Y-5.0"]),
        "issue25107": (28.575 * 22.225 - pi * .7**2, pi * .7**2,
                       ["T1C1.400", "T1", "X164.338Y-90.297", "X164.338Y-95.377"]),
    }
    for name in (*drills, "issue9870", "two_board_islands"):
        with tempfile.TemporaryDirectory() as tmp:
            src, = fixtures.rglob(name + ".kicad_pcb")
            board = Path(shutil.copy2(src, tmp))
            if name in drills:
                area, cut, commands = drills[name]
                for i, exe in enumerate((cli, oracle)):
                    check_drills(exe, board, Path(tmp) / str(i), commands)
            for n, opts in enumerate(([], ["--user-origin", "1x2mm"])):
                got, ref = [solids(reader, exe, board, opts, Path(tmp) / f"{n}-{i}.step")
                            for i, exe in enumerate((cli, oracle))]
                if name in drills:
                    (a,), (b,) = got, ref
                    expected = (area - cut) * 1.51
                    assert isclose(a[0], expected, abs_tol=1e-6), (name, a, expected)
                    # Some KiCad builds omit the second drill in STEP despite writing both in Excellon.
                    assert any(isclose(b[0], v, abs_tol=1e-6) for v in (expected, area * 1.51)), b
                    assert max(abs(x-y) for x, y in zip(a[1:], b[1:])) < 1e-5
                    print(name, opts, "excess reference volume", round(b[0] - a[0], 6))
                else:
                    assert len(got) == len(ref) == (2 if name == "two_board_islands" else 1)
                    for a, b in zip(got, ref):
                        assert max(abs(x-y) for x, y in zip(a, b)) < 1e-5, (name, a, b)
                    for kind in ("u3d", "3dpdf"):
                        errors = u3d_diff.compare(str(cli), str(board), ["--board-only", *opts], kind)
                        assert errors == [], (name, opts, kind, errors)
                    print(name, opts, "STEP, U3D and 3D PDF passed")


if __name__ == "__main__":
    main(*(Path(arg).resolve() for arg in sys.argv[1:]))
