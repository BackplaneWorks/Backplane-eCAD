#!/usr/bin/env python3
"""DRC, ERC, upgrades, renders and schematic exports of files that KiCad cannot open, or that only we cannot, against
KiCad's exit code, message and the files it writes. The exports of boards are in unreadable_exports.py.

usage: unreadable_files.py CLI
"""
import os, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

KICAD = os.environ.get("KICAD_CLI", os.path.expanduser("~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.17.5/bin/kicad-cli"))
PCB = ["pcb drc -o OUT", "pcb drc --format json -o OUT", "pcb upgrade", "pcb render -o OUT.png"]
SCH = ["sch erc -o OUT", "sch erc --format json -o OUT", "sch upgrade", "sch export netlist -o OUT", "sch export bom -o OUT",
       "sch export python-bom -o OUT", "sch export pdf -o OUT", "sch export svg -o DIR", "sch export dxf -o DIR", "sch export ps -o DIR"]
SAID = ("Failed to load board", "Failed to load schematic", "file does not exist or is not accessible")
# KiCad opens these and we cannot, so they are left to it and must never be called unreadable.
LEFT = ("latin1", "tail")

def files(ext):
    root = ext.encode()
    whole = b'(' + root + b' (version 20231120) (generator "x") (uuid "2b5f5f5e-0000-4000-8000-000000000001") (paper "A4") (title_block (title "plain")))\n' if ext == "kicad_sch" else \
        b'(' + root + b' (version 20240108) (generator "x") (general (thickness 1.6)) (paper "A4") (title_block (title "plain")) (layers (0 "F.Cu" signal) (31 "B.Cu" signal) (44 "Edge.Cuts" user)) (gr_rect (start 10 10) (end 30 30) (layer "Edge.Cuts") (width 0.1)))\n'
    old = b"EESchema Schematic File Version 2\nEELAYER 25 0\nEELAYER END\n$EndSCHEMATC\n" if ext == "kicad_sch" else b"PCBNEW-BOARD Version 1 date 1/1/2012 10:00:00\n\n$GENERAL\n$EndGENERAL\n$EndBOARD\n"
    return {"junk": b"hello there\n", "empty": b"", "cut": whole[:60], "cut late": whole[:-3], "wrong": b'(kicad_wks (version 20220228) (generator "x"))\n', "old": old,
            "mark": b"\xef\xbb\xbf" + whole, "latin1": whole.replace(b"plain", b"caf\xe9"), "tail": whole + b"(more\n", "whole": whole, "missing": None}

def run(exe, cmd, ext, data):
    with tempfile.TemporaryDirectory(dir=os.environ.get("BP_TMP")) as t:
        given = Path(t, "t." + ext)
        if data is not None: given.write_bytes(data)
        Path(t, "d").mkdir()
        p = subprocess.run([exe, *(w.replace("OUT", t + "/o").replace("DIR", t + "/d") for w in cmd.split()), str(given)], capture_output=True, text=True, errors="replace",
                           cwd=t, timeout=120, env={**os.environ, "BLOOD_KICAD_NO_BRIDGE": "1"})
        said = p.stdout + p.stderr
        left = sorted(str(f.relative_to(t)) for f in Path(t).rglob("*") if f.is_file() and not f.name.endswith((".kicad_prl", ".lck")))
        return p.returncode, next((s for s in SAID if s in said), ""), left, "unsupported a file" in said

def main():
    cli = os.path.abspath(sys.argv[1])
    cases = [(c, e, n, d) for cs, e in ((PCB, "kicad_pcb"), (SCH, "kicad_sch")) for c in cs for n, d in files(e).items()]
    bad = 0
    with ThreadPoolExecutor(6) as pool:
        for (c, e, n, _), a, b in zip(cases, *(pool.map(lambda x, exe=exe: run(exe, x[0], x[1], x[3]), cases) for exe in (KICAD, cli))):
            what = "LEFT" if n in LEFT and a[0] == 0 and b[0] == 2 and b[3] and not b[1] else "SAME" if a[:3] == b[:3] else "DIFF"
            bad += what == "DIFF"
            if what == "DIFF": print(what, "|", c, "|", n, "| KiCad", a[:3], "| ours", b[:3])
    print(f"{len(cases) - bad} of {len(cases)} as in KiCad or left to it")
    sys.exit(bad > 0)

if __name__ == "__main__": main()
