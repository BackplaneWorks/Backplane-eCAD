#!/usr/bin/env python3
"""pcb import of files that are no board, or not of the kind that was asked for: test/parity/pcb_refusals.py BLOOD_CLI KICAD_CLI

Text, random bytes, and files that begin nearly as a board does, under every ending KiCad knows and with every --format.
Compared are the exit status and all that is said. What is left to KiCad is counted apart. SEED gives other bytes, P how many run at once.
"""
import collections, os, random, re, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
from pcb_import_status import deferred

CLI, KICAD = map(os.path.abspath, sys.argv[1:3])
R = random.Random(os.environ.get("SEED", "1"))
CFB = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1"
FILES = {
    "text": b"hello world\nsecond line\n", "bytes": R.randbytes(3000), "one": b"x", "empty": b"", "blank": b"\n \n\t\n", "zeros": bytes(600),
    "altium_text": b"|RECORD=Board|FILENAME=a.PcbDoc|KIND=Protel_Advanced_PCB|VERSION=3.00\r\n|RECORD=Net|ID=0|NAME=GND\r\n",
    "box_head": CFB, "box_short": CFB + bytes(503), "box_hurt": CFB[:7] + b"\xe0" + bytes(2000), "zip": b"PK\3\4" + R.randbytes(40),
    "accel": b"ACCEL_ASCII \"x\"\n", "accel_sheet": b"ACCEL_ASCII \"x\"\r\n(schematicDesign \"a\")\r\n", "accel_late": b" ACCEL_ASCII \"x\"\n(pcbDesign \"a\")\n",
    "protel": b"PCB FILE 6 VERSION 2.80\r\nCOMP\r\n", "bars": b"A!B!C!\nREF!DES!\n", "xml": b"<?xml version=\"1.0\"?>\n<a/>\n", "pads_low": b"!pads-x\n",
    "late_pads": b"x\n!PADS-POWERPCB-V9.5-MILS!\n", "pcb_word": b"PCB \"x\"\n", "dip": b"\7DTBOARX" + bytes(40), "legacy": b"PCBNEW-BOAR Version 1\n", "json": b"{\"a\": 1}",
}
ENDS = "PcbDoc CSPcbDoc CMPcbDoc SWPcbDoc pcb brd mdd asc txt fab dip lay lay6 cpa json zip epro epro2 t3001 T3001 xml cvg tgz foo sch".split() + [""]
FORMATS = "altium solidworks easypc pcad pads eagle cadstar fabmaster target3001".split()
ROOT = tempfile.mkdtemp(prefix="refusals-", dir=os.environ.get("BP_TMP"))


def said(cli, form, name):
    home = f"{ROOT}/{os.path.basename(cli)}-{form}-{name}"
    os.mkdir(home)
    open(f"{home}/{name}", "wb").write(FILES[name.split(".")[0]])
    r = subprocess.run([cli, "pcb", "import", "--format", form, name, "-o", "out.kicad_pcb"], cwd=home, env=dict(os.environ, BLOOD_KICAD_BRIDGE="/nonexistent"), capture_output=True, timeout=120)
    clean = lambda t: re.sub(r"(?m)^\d{1,2}:\d\d:\d\d(?: [AP]M)?: ", "", t.decode("utf-8", "replace"))
    return r.returncode, clean(r.stdout), clean(r.stderr)


def one(case):
    ours, theirs = said(CLI, *case), said(KICAD, *case)
    if ours[0] == 127 and "cannot run KiCad bridge" in ours[2]: return "left to KiCad", case, theirs
    if ours[0] == 2 and deferred(ours[0], ours[2]): return "left to KiCad", case, theirs
    return "same" if ours == theirs else "DIFFERS", case, (ours, theirs)


cases = [("auto", n + ("." + e if e else "")) for n in FILES for e in ENDS] + [(f, f"{n}.{e}") for n in FILES for f in FORMATS for e in ("foo", "PcbDoc")]
count = collections.Counter()
with ThreadPoolExecutor(int(os.environ.get("P", "8"))) as pool:
    for how, case, what in pool.map(one, cases):
        count[how] += 1
        if how != "same" and (how == "DIFFERS" or "SHOW" in os.environ): print(how, *case, what)
print(f"{count['same']} of {len(cases)} the same, {count['left to KiCad']} left to KiCad")
sys.exit(1 if count["DIFFERS"] else 0)
