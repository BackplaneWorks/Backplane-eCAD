#!/usr/bin/env python3
"""Compare `pcb export pos` (CSV, ASCII, Gerber, and options) against KiCad 17.4.

usage: pos_diff.py BLOOD_CLI [--all] [BOARD...]
"""
import argparse, os, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

def find_ref() -> Path:
    for p in Path(__file__).resolve().parents:
        if (p / ".ref/Backplane_KiCad").is_dir():
            return p / ".ref/Backplane_KiCad"
    raise RuntimeError("could not locate .ref/Backplane_KiCad")


ORACLE = os.environ.get("KICAD_ORACLE_CLI", str(Path.home() / ".backplane-gpui-fresh/home/kicad/10.99.0-bp.17.4/bin/kicad-cli"))
ENV = {**os.environ, "BLOOD_KICAD_NO_BRIDGE": "1", "BLOOD_KICAD_BRIDGE": "/nonexistent"}

OPT_SETS = [
    ("csv-mm-both", ["--format", "csv", "--units", "mm", "--side", "both"]),
    ("csv-in-front", ["--format", "csv", "--units", "in", "--side", "front"]),
    ("csv-mm-back-negx", ["--format", "csv", "--units", "mm", "--side", "back", "--bottom-negate-x"]),
    ("csv-drill-origin", ["--format", "csv", "--units", "mm", "--use-drill-file-origin"]),
    ("csv-smd-only", ["--format", "csv", "--units", "mm", "--smd-only"]),
    ("csv-exclude-th", ["--format", "csv", "--units", "mm", "--exclude-fp-th"]),
    ("csv-exclude-dnp", ["--format", "csv", "--units", "mm", "--exclude-dnp"]),
    ("csv-exclude-bom", ["--format", "csv", "--units", "mm", "--exclude-bom"]),
    ("ascii-mm-negx-origin", ["--format", "ascii", "--units", "mm", "--bottom-negate-x", "--use-drill-file-origin"]),
    ("gerber-front", ["--format", "gerber", "--side", "front"]),
    ("gerber-back-edge", ["--format", "gerber", "--side", "back", "--gerber-board-edge"]),
]


def norm_pos(s):
    lines = []
    for line in s.splitlines():
        if line.startswith("### Footprint positions - created on "):
            line = "### Footprint positions - created on DATE ###"
        elif line.startswith("### Printed by "):
            line = "### Printed by TOOL"
        elif line.startswith("%TF.CreationDate,"):
            line = "%TF.CreationDate,DATE*%"
        elif line.startswith("%TF.GenerationSoftware,"):
            line = "%TF.GenerationSoftware,TOOL*%"
        elif line.startswith("G04 Created by "):
            line = "G04 Created by TOOL*"
        lines.append(line)
    return lines


def compare_one(cli, board, flags, work):
    okf = work / "k.pos"
    obf = work / "b.pos"
    rk = subprocess.run([ORACLE, "pcb", "export", "pos", *flags, "-o", str(okf), str(board)], capture_output=True, text=True)
    rb = subprocess.run([cli, "pcb", "export", "pos", *flags, "-o", str(obf), str(board)], capture_output=True, text=True, env=ENV)
    if rk.returncode != rb.returncode:
        return f"rc k={rk.returncode} b={rb.returncode}"
    if rk.returncode != 0:
        return ""
    lk = norm_pos(okf.read_text(errors="replace")) if okf.exists() else None
    lb = norm_pos(obf.read_text(errors="replace")) if obf.exists() else None
    if lk != lb:
        first = next(((i + 1, a, c) for i, (a, c) in enumerate(zip(lk or [], lb or [])) if a != c), (len(lk or []), "", ""))
        return f"len k={len(lk or [])} b={len(lb or [])} @{first[0]} K={first[1][:80]!r} B={first[2][:80]!r}"
    return ""


def main():
    p = argparse.ArgumentParser()
    p.add_argument("cli")
    p.add_argument("--all", action="store_true", help="sweep all demo + QA boards")
    p.add_argument("--options-only", action="store_true")
    p.add_argument("boards", nargs="*")
    args = p.parse_args()
    cli = str(Path(args.cli).resolve())
    ref = find_ref()

    if args.boards:
        boards = [Path(b).resolve() for b in args.boards]
    elif args.all:
        boards = sorted(set(list(ref.glob("demos/**/*.kicad_pcb")) + list(ref.glob("qa/data/**/*.kicad_pcb"))))
    else:
        boards = [
            ref / "demos/complex_hierarchy/complex_hierarchy.kicad_pcb",
            ref / "demos/cm5_minima/CM5_MINIMA_3.kicad_pcb",
            ref / "demos/pic_programmer/pic_programmer.kicad_pcb",
            ref / "demos/ecc83/ecc83-pp.kicad_pcb",
        ]
    missing = [str(b) for b in boards if not b.is_file()]
    if missing:
        print(f"ERROR: missing board(s): {missing[:5]}", file=sys.stderr)
        return 2

    bad = 0
    if not args.options_only:
        def job(b):
            with tempfile.TemporaryDirectory(dir=os.environ.get("BP_TMP")) as td:
                td = Path(td)
                errs = []
                for label, flags in [
                    ("csv", ["--format", "csv"]),
                    ("ascii", ["--format", "ascii"]),
                    ("gerber-front", ["--format", "gerber", "--side", "front"]),
                    ("gerber-back", ["--format", "gerber", "--side", "back"]),
                ]:
                    e = compare_one(cli, b, flags, td)
                    if e:
                        errs.append(f"{label}: {e}")
                return b, errs

        ok_n = 0
        with ThreadPoolExecutor(max_workers=int(os.environ.get("P", "8"))) as pool:
            for b, errs in pool.map(job, boards):
                if not errs:
                    ok_n += 1
                else:
                    bad += 1
                    print(f"DIFF {b.name}: {' | '.join(errs)}", flush=True)
        print(f"corpus: {ok_n}/{len(boards)} ok, {bad} diff")

    opt_boards = boards[:5]
    opt_ok = opt_bad = 0
    with tempfile.TemporaryDirectory(dir=os.environ.get("BP_TMP")) as td:
        td = Path(td)
        for b in opt_boards:
            for label, flags in OPT_SETS:
                sub = td / f"{b.stem}_{label}"
                sub.mkdir(exist_ok=True)
                e = compare_one(cli, b, flags, sub)
                if not e:
                    opt_ok += 1
                else:
                    opt_bad += 1
                    print(f"OPT DIFF {b.stem} {label}: {e}", flush=True)
        err_board = opt_boards[0]
        for label, extra in [
            ("bad-units", ["--units", "inch"]),
            ("bad-side", ["--side", "bottom"]),
            ("bad-format", ["--format", "xml"]),
            ("gerber-both", ["--format", "gerber", "--side", "both"]),
        ]:
            rk = subprocess.run([ORACLE, "pcb", "export", "pos", *extra, str(err_board)], capture_output=True, text=True)
            rb = subprocess.run([cli, "pcb", "export", "pos", *extra, str(err_board)], capture_output=True, text=True, env=ENV)
            if rk.returncode == rb.returncode and rk.returncode != 0 and rk.stderr == rb.stderr:
                opt_ok += 1
            else:
                opt_bad += 1
                print(f"OPT DIFF {label}: rc k={rk.returncode} b={rb.returncode} kerr={rk.stderr!r} berr={rb.stderr!r}", flush=True)
        for label, extra in [
            ("default-ascii", []),
            ("default-csv", ["--format", "csv"]),
            ("default-gerber-front", ["--format", "gerber", "--side", "front"]),
        ]:
            dk = td / f"{label}_k"
            db = td / f"{label}_b"
            dk.mkdir()
            db.mkdir()
            rk = subprocess.run([ORACLE, "pcb", "export", "pos", *extra, str(err_board)], cwd=dk, capture_output=True, text=True)
            rb = subprocess.run([cli, "pcb", "export", "pos", *extra, str(err_board)], cwd=db, capture_output=True, text=True, env=ENV)
            fk = sorted(p.name for p in dk.iterdir())
            fb = sorted(p.name for p in db.iterdir())
            if rk.returncode == 0 and rb.returncode == 0 and fk == fb and fk and norm_pos((dk / fk[0]).read_text(errors="replace")) == norm_pos((db / fb[0]).read_text(errors="replace")):
                opt_ok += 1
            else:
                opt_bad += 1
                print(f"OPT DIFF {label}: rc k={rk.returncode} b={rb.returncode} files k={fk} b={fb}", flush=True)
    print(f"options: {opt_ok}/{opt_ok + opt_bad} ok, {opt_bad} diff")
    return 1 if (bad or opt_bad) else 0


if __name__ == "__main__":
    sys.exit(main())
