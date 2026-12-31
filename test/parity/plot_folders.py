"""Check directory output paths against KiCad, with no usable CLI bridge."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def plot(exe, source, fmt, existing):
    with tempfile.TemporaryDirectory() as work:
        out = Path(work) / "plots"
        if existing:
            out.mkdir()
        board = source.suffix == ".kicad_pcb"
        command = [exe, "pcb" if board else "sch", "export", fmt]
        if board:
            command.extend(["--mode-single", "--layers", "F.Cu"])
        result = subprocess.run(
            [*command, "-o", "plots/", source], cwd=work,
            env=dict(os.environ, BLOOD_KICAD_BRIDGE=str(out / "must-never-run")),
            timeout=60, capture_output=True,
        )
        assert result.returncode == (2 if board else 0), result
        files = sorted(p.name for p in out.iterdir())
        if board:
            assert not files
        else:
            assert files == [source.stem + ".pdf"], files
            assert (out / files[0]).read_bytes().startswith(b"%PDF-")
        return result.stdout, result.stderr, files


def main(cli, oracle, board, sheet):
    for source, fmt in [(board, "svg"), (board, "ps"), (board, "pdf"), (sheet, "pdf")]:
        for existing in [False, True]:
            expected = plot(oracle, source, fmt, existing)
            got = plot(cli, source, fmt, existing)
            assert got == expected, (source, fmt, existing, got, expected)
    print("Eight plot directory cases matched KiCad")


if __name__ == "__main__":
    main(*(Path(arg).resolve() for arg in sys.argv[1:]))
