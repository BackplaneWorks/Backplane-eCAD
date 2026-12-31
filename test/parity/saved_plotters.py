"""Compare saved SVG and DXF settings on the released KiCad QA boards."""
from pathlib import Path
import os
import re
import shutil
import subprocess
import sys
import tempfile


def plots(cli, board, root):
    root.mkdir()
    shutil.copy2(board, root)
    result = subprocess.run([cli, "pcb", "export", "gerbers", "--board-plot-params",
                             "-o", "out", board.name], cwd=root, timeout=120, capture_output=True,
                            env=dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1"))
    assert result.returncode == 0, (board.name, result.stderr[:400])
    return {f.name: f.read_bytes() for f in (root / "out").iterdir() if f.suffix != ".gbrjob"}


def normalized(data):
    return re.sub(rb"\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d", b"DATE", data)


def main(native, oracle, source):
    names = {"issue18142", "issue17967", "embedded_table_rotated_legacy_v10", "issue14294",
             "issue12609", "net_name_collision", "stonehenge"}
    boards = [p for p in (source / "qa/data/pcbnew").rglob("*.kicad_pcb") if p.stem in names]
    assert len(boards) == len(names)
    exact = total = 0
    for board in sorted(boards):
        with tempfile.TemporaryDirectory() as tmp:
            expected = plots(oracle, board, Path(tmp) / "oracle")
            actual = plots(native, board, Path(tmp) / "native")
            assert expected and actual.keys() == expected.keys(), (board, actual.keys() ^ expected.keys())
            total += len(actual)
            first = True
            for name, data in actual.items():
                a, b = normalized(data), normalized(expected[name])
                if a == b:
                    exact += 1
                elif first:
                    i = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
                    print(board.name, name, len(a), len(b), "first difference", i, a[i:i+70], b[i:i+70])
                    first = False
    print(exact, "of", total, "plots matched")
    assert exact == total


if __name__ == "__main__":
    main(*(Path(arg).resolve() for arg in sys.argv[1:]))
