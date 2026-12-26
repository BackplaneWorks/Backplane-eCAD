"""Compare render replies and output naming with KiCad on disposable board copies.

python3 render_live.py SERVER BOARD.kicad_pcb
"""
import os
import sys
import tempfile
from pathlib import Path

from kipc import RUNTIME, encode, ld
from oracle_diff import C, Side

RENDER = "kiapi.board.jobs.RunBoardJobExportRender"


def run(tag, argv, root, board):
    folder = root / tag
    folder.mkdir()
    before = Path.cwd()
    try:
        os.chdir(folder)
        server = Side(tag, argv, str(folder), str(board))
    finally:
        os.chdir(before)
    results = []
    try:
        assert server.ask(C + "OpenDocument", b"\x08\x03" + ld(2, server.path))[0] == "AS_OK"
        cases = [(3, "wrong.kicad_pcb", "bad.png", ""),
                 (1, board.name, "type.png", ""),
                 (3, board.name, "dims.png", ""),
                 (3, board.name, "default.jpg", "width: 64 height: 64"),
                 (3, board.name, "image.png", "width: 64 height: 64 format: RF_JPEG")]
        for side in range(1, 7):
            cases.append((3, board.name, "", f"width: 64 height: 64 side: {side}"))
        for kind, name, output, options in cases:
            target = str(folder / output) if output else ""
            body = encode(RENDER, f'job_settings {{ document {{ type: {kind} board_filename: "{name}" }}'
                                  f' output_path: "{target}" }} zoom: 1 {options}')
            code, msg, typ, raw = server.ask(RENDER, body)
            files = sorted((p.name, p.read_bytes()[:4]) for p in folder.iterdir() if p.is_file() and p.name != "api.lock")
            # The generic unhandled response describes each server's own discovery API.
            results.append((code, "" if code == "AS_UNHANDLED" else msg, typ, raw, files))
    finally:
        server.close()
    return results


if __name__ == "__main__":
    board = Path(sys.argv[2]).resolve()
    with tempfile.TemporaryDirectory() as tmp:
        ref = run("ref", [RUNTIME + "/bin/kicad-cli", "api-server"], Path(tmp), board)
        got = run("native", [str(Path(sys.argv[1]).resolve())], Path(tmp), board)
        assert len(ref[-1][-1]) == 8
        for i, (expected, actual) in enumerate(zip(ref, got, strict=True)):
            assert expected == actual, (i, expected, actual)
        print(len(ref), "render replies and output checks passed")
