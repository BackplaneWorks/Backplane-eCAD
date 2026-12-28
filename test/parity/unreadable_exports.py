#!/usr/bin/env python3
"""Exports of a file that is no board or schematic, or has text that is not UTF-8, against KiCad's exit code and message.

usage: unreadable_exports.py CLI BOARD
"""
import os, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor

KICAD = os.environ.get("KICAD_CLI", os.path.expanduser("~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.17.4/bin/kicad-cli"))
KINDS = {"vrml": [], "copper-json": [], "svg": ["--layers", "F.Cu"], "pdf": ["--layers", "F.Cu"], "dxf": ["--layers", "F.Cu"], "ps": ["--layers", "F.Cu"], "png": ["--layers", "F.Cu"]}
KINDS = {("pcb", k): a for k, a in KINDS.items()} | {("sch", k): [] for k in ("svg", "pdf", "dxf", "ps")}
SAID = ("Failed to load board", "Failed to load schematic", "Schematic file does not exist or is not accessible", "Board file does not exist or is not accessible")

def run(exe, what, d, name):
    of, kind = what
    out = os.path.join(d, f"{os.path.basename(exe)}-{of}-{name}.{kind}")
    p = subprocess.run([exe, of, "export", kind, *KINDS[what], "-o", out, os.path.join(d, f"{name}.kicad_{of}")], capture_output=True, text=True,
                       timeout=120, env={**os.environ, "BLOOD_KICAD_NO_BRIDGE": "1"})
    return p.returncode, next((s for s in SAID if s in p.stdout + p.stderr), ""), os.path.isfile(out) or os.path.isdir(out) and bool(os.listdir(out))

def main():
    cli, board = os.path.abspath(sys.argv[1]), open(sys.argv[2], "rb").read()
    files = {"junk": b"not a board\n", "empty": b"", "cut": b'(kicad_pcb (version 20240108) (generator "x")\n', "sheet": b"(kicad_sch (version 20231120))\n",
             "old": b"PCBNEW-BOARD Version 1 date 1/1/2012 10:00:00\n\n$GENERAL\n$EndGENERAL\n$EndBOARD\n", "whole": board, "more": board + b"more words (\n",
             "latin1": board.replace(b'(paper "A4")', b'(paper "A4") (title_block (title "caf\xe9"))', 1)}
    assert files["latin1"] != board, "the board has no A4 paper"
    sheet = '(kicad_sch (version 20231120) (generator "x") (uuid "11111111-2222-3333-4444-555555555555") (paper "A4")%s (lib_symbols) (sheet_instances (path "/" (page "1"))))\n'
    sheets = {**files, "cut": b'(kicad_sch (version 20231120) (generator "x")\n', "sheet": b"(kicad_pcb (version 20240108))\n", "old": b"EESchema Schematic File Version 9\n$EndSCHEMATC\n",
              "whole": (sheet % "").encode(), "more": (sheet % "").encode() + b"more (words\n", "latin1": (sheet % ' (title_block (title "caf\u00e9"))').encode("latin-1")}
    bad = 0
    with tempfile.TemporaryDirectory(dir=os.environ.get("BP_TMP")) as d, ThreadPoolExecutor(4) as pool:
        for of, all_of in (("pcb", files), ("sch", sheets)):
            for n, data in all_of.items(): open(os.path.join(d, f"{n}.kicad_{of}"), "wb").write(data)
        cases = [(k, n) for k in KINDS for n in [*files, "missing"]]
        for (k, n), a, b in zip(cases, *(pool.map(lambda c, e=e: run(e, c[0], d, c[1]), cases) for e in (KICAD, cli))):
            # We cannot read these; they must be left to KiCad and never be called no board.
            what = "LEFT" if n in ("latin1", "more") and b[0] == 2 and not b[1] else "SAME" if a == b else "DIFF"
            bad += what == "DIFF"
            print(what, *k, n, a if a == b else f"KiCad {a} ours {b}")
    sys.exit(bad > 0)

main()
