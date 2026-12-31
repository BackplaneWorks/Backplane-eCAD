"""Compare track net resolution and extension handling with KiCad 17.4."""
from pathlib import Path
import os
import re
import subprocess
import sys
import tempfile


def run(exe, folder, source):
    board = folder / "test.KiCaD_pCb"
    board.write_bytes(source)
    result = subprocess.run(
        [exe, "pcb", "upgrade", "--force", board.name],
        env=dict(os.environ, BLOOD_KICAD_BRIDGE=str(folder / "must-never-run")),
        cwd=folder, capture_output=True, timeout=30, check=False,
    )
    if result.returncode:
        assert board.read_bytes() == source, "failed upgrade changed the board"
    return result.returncode, result.stdout, result.stderr, board.read_bytes()


def main(cli, oracle):
    head = '(kicad_pcb (version 20240101) (generator pcbnew) (layers (0 "F.Cu" signal) (31 "B.Cu" signal)) (net 1 "N")'
    items = []
    for i, net in enumerate(['99', '-1', '"0"', '"99"', None, '1', '0']):
        field = '' if net is None else f'(net {net})'
        items.append(f'(segment (start 0 {i}) (end 1 {i}) (width 0.2) (layer "F.Cu") {field} (uuid "00000000-0000-4000-8000-{i+1:012d}"))')
    source = (head + ''.join(items) + ')').encode()
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp)
        for data in (source, source[:-1]):
            expected = run(Path(oracle).resolve(), folder, data)
            got = run(Path(cli).resolve(), folder, data)
            assert got[:2] == expected[:2], (got[:3], expected[:3])
            if data == source:
                assert got[0] == 0 and got[2] == expected[2], got[:3]
                def nets(board):
                    return sorted(re.findall(rb'\(net "[^"]*"\)', board))
                assert len(nets(expected[3])) == 7
                assert nets(got[3]) == nets(expected[3]), (nets(got[3]), nets(expected[3]))
            else:
                assert got[0] == 3
    print("Mixed-case board upgrade and failed write protection passed")


if __name__ == "__main__":
    main(*sys.argv[1:])
