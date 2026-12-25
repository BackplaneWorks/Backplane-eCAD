#!/usr/bin/env python3
"""Exports of a file that is no board, or has text that is not UTF-8, against KiCad's exit code and message.

usage: unreadable_boards.py CLI BOARD
"""
import os, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor

KICAD = os.environ.get("KICAD_CLI", os.path.expanduser("~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.17.4/bin/kicad-cli"))
KINDS = {"vrml": [], "copper-json": [], "svg": ["--layers", "F.Cu"], "pdf": ["--layers", "F.Cu"], "dxf": ["--layers", "F.Cu"], "ps": ["--layers", "F.Cu"], "png": ["--layers", "F.Cu"]}
SAID = ("Failed to load board", "Board file does not exist or is not accessible")

def run(exe, kind, d, name):
    out = os.path.join(d, f"{os.path.basename(exe)}-{name}.{kind}")
    p = subprocess.run([exe, "pcb", "export", kind, *KINDS[kind], "-o", out, os.path.join(d, name + ".kicad_pcb")], capture_output=True, text=True,
                       timeout=120, env={**os.environ, "BLOOD_KICAD_NO_BRIDGE": "1"})
    return p.returncode, next((s for s in SAID if s in p.stdout + p.stderr), ""), os.path.exists(out)

def main():
    cli, board = os.path.abspath(sys.argv[1]), open(sys.argv[2], "rb").read()
    files = {"junk": b"not a board\n", "empty": b"", "cut": b'(kicad_pcb (version 20240108) (generator "x")\n', "sheet": b"(kicad_sch (version 20231120))\n",
             "old": b"PCBNEW-BOARD Version 1 date 1/1/2012 10:00:00\n\n$GENERAL\n$EndGENERAL\n$EndBOARD\n", "whole": board,
             "latin1": board.replace(b'(paper "A4")', b'(paper "A4") (title_block (title "caf\xe9"))', 1)}
    assert files["latin1"] != board, "the board has no A4 paper"
    bad = 0
    with tempfile.TemporaryDirectory(dir=os.environ.get("BP_TMP")) as d, ThreadPoolExecutor(4) as pool:
        for n, data in files.items(): open(os.path.join(d, n + ".kicad_pcb"), "wb").write(data)
        cases = [(k, n) for k in KINDS for n in [*files, "missing"]]
        for (k, n), a, b in zip(cases, *(pool.map(lambda c, e=e: run(e, c[0], d, c[1]), cases) for e in (KICAD, cli))):
            # We cannot read these; they must be left to KiCad and never be called no board.
            what = "LEFT" if n == "latin1" and b[0] == 2 and not b[1] else "SAME" if a == b else "DIFF"
            bad += what == "DIFF"
            print(what, k, n, a if a == b else f"KiCad {a} ours {b}")
    sys.exit(bad > 0)

main()
