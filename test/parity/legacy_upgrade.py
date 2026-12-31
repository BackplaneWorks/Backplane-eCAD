"""Compare in-place legacy upgrades on copies of KiCad QA boards.

Usage: legacy_upgrade.py CLI KICAD_CLI KICAD_SOURCE
"""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def upgrade(cli, board, options):
    before = board.read_bytes()
    result = subprocess.run(
        [cli, "pcb", "upgrade", *options, board.name], cwd=board.parent,
        env=dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1"), capture_output=True,
    )
    if result.returncode:
        assert board.read_bytes() == before, board
    return result.returncode, result.stdout, result.stderr


def main(cli, oracle, source):
    qa = Path(source) / "qa/data"
    boards = sorted((qa / "pcbnew/plugins/legacy_demos").rglob("*.brd"))
    assert boards
    boards.append(qa / "cli/artwork_generation_regressions/ZoneFill-Legacy.brd")
    compare = Path(__file__).with_name("import_diff.py")
    count = 0
    for src in boards:
        for suffix, options in [(".brd", []), (".BRD", ["--force"])]:
            with tempfile.TemporaryDirectory() as temp:
                outputs = []
                for tool, name in [(cli, "native"), (oracle, "oracle")]:
                    folder = Path(temp) / name
                    folder.mkdir()
                    board = folder / (src.stem + suffix)
                    shutil.copyfile(src, board)
                    result = upgrade(Path(tool).resolve(), board, options)
                    assert result[0] == 0, (src, name, result)
                    extra = set(folder.iterdir()) - {board}
                    # KiCad 11 also saves its local viewer preferences.
                    if name == "oracle" and os.environ.get("KICAD_IMPORT_COMPARE_11") == "1":
                        extra.discard(board.with_suffix(".kicad_prl"))
                    assert not extra, (src, name, extra)
                    outputs.append((board, result))
                (ours, got), (theirs, expected) = outputs
                assert got == expected, (src, got, expected)
                diff = subprocess.run([sys.executable, compare, ours, theirs],
                                      capture_output=True, text=True)
                assert diff.returncode == 0 and diff.stdout.strip() == "same", (
                    src, diff.stdout[:1200], diff.stderr[:400])
                # A second run sees modern board syntax under a legacy suffix.
                again = upgrade(Path(cli).resolve(), ours, options)
                assert again == upgrade(Path(oracle).resolve(), theirs, options), again
                assert again[0] == 3
                count += 1
        print(src.name, "passed")
    print(count, "legacy upgrades and protected retries matched KiCad")


if __name__ == "__main__":
    main(*sys.argv[1:])
