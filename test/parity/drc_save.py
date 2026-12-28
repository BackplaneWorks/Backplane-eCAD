#!/usr/bin/env python3
"""The board that `pcb drc --refill-zones --save-board` writes, against kicad-cli.

usage: drc_save.py KICAD_CLI OURS [--every N] [--show N] BOARD|FOLDER...

From folders every Nth board under 1 MB. Compared: exit code, what is said, and the saved file without its copper fills,
its lines sorted and ids left out, as KiCad makes some up and sorts by them. The fills are compared by their corners and
counted by themselves. Properties that only ours keeps, see below, count apart. Boards KiCad cannot load are compared by exit code, and that the file is left alone.
"""
import argparse, collections, os, re, shutil, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ask = argparse.ArgumentParser()
ask.add_argument("kicad"), ask.add_argument("ours"), ask.add_argument("--every", type=int, default=1), ask.add_argument("--show", type=int, default=4)
ask.add_argument("boards", nargs="+")
A = ask.parse_args()
KICAD, OURS = (os.path.abspath(p) for p in (A.kicad, A.ours))
ENV = {k: v for k, v in os.environ.items() if not k.startswith("BLOOD_KICAD")} | {"BLOOD_KICAD_NO_BRIDGE": "1", "KICAD_STOCK_DATA_HOME": str(Path(KICAD).resolve().parents[1] / "share/kicad")}
ID = re.compile(r"[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}")
FILL = re.compile(r"\n\t\t\(filled_polygon\n.*?\n\t\t\)(?=\n)", re.S)


def run(cli, src, tmp):
    with tempfile.TemporaryDirectory(dir=tmp) as d:
        d = Path(d)
        for f in (src, src.with_suffix(".kicad_pro"), src.with_suffix(".kicad_dru")):
            if f.exists():
                shutil.copy(f, d)
        f = d / src.name
        r = subprocess.run([cli, "pcb", "drc", "--refill-zones", "--save-board", "-o", "r.rpt", f.name], cwd=d, env=ENV, capture_output=True, text=True, errors="replace", timeout=170)
        return r.returncode, re.sub(r"(?m)^\d\d:\d\d:\d\d( [AP]M)?: ", "", r.stdout), f.read_text(errors="replace"), r.stderr


def compare(job):
    src, tmp = job
    try:
        (ka, kout, ktext, _), (oa, oout, otext, oerr) = run(KICAD, src, tmp), run(OURS, src, tmp)
    except subprocess.TimeoutExpired:
        return src, "too slow", []
    was = src.read_text(errors="replace")
    if ka:
        return src, "refused by both" if oa and otext == was else "DIFF", [f"exit {ka} and {oa}"]
    if "keeps its file format" in oerr:
        return src, "old format kept", [oerr.strip()[-200:]]
    bad = [] if ka == oa else [f"exit {ka} and {oa} {oerr[-200:]}"]
    if kout != oout:
        bad.append(f"said {kout!r} and {oout!r}")
    lines = [collections.Counter(ID.sub("ID", FILL.sub("", t)).split("\n")) for t in (ktext, otext)]
    bad += [f"{who}: {n}x {line.strip()[:150]}" for who, a, b in (("kicad", *lines), ("ours ", *lines[::-1])) for line, n in (a - b).items()]
    # KiCad forgets the properties of a board that has no project file. Ours keeps them.
    if bad and not src.with_suffix(".kicad_pro").exists() and all(b.startswith('ours : ') and "(property " in b for b in bad):
        return src, "same but for kept properties", []
    fills = [collections.Counter(re.findall(r"\(xy [^)]*\)", "".join(FILL.findall(t)))) for t in (ktext, otext)]
    if bad:
        return src, "DIFF", bad
    if fills[0] != fills[1]:
        return src, "same but for fills", [f"{sum((fills[0] - fills[1]).values())} of {sum(fills[0].values())} corners"]
    return src, "same", []


found = []
for p in map(Path, A.boards):
    found += [p] if p.is_file() else sorted(f for f in p.rglob("*.kicad_pcb") if f.stat().st_size < 1_000_000)[:: A.every]
tally = collections.Counter()
with tempfile.TemporaryDirectory(prefix="drcsave-") as tmp, ThreadPoolExecutor(int(os.environ.get("P", 6))) as pool:
    for src, verdict, why in pool.map(compare, [(f, tmp) for f in found]):
        tally[verdict] += 1
        if verdict not in ("same", "refused by both", "same but for kept properties"):
            print(verdict, src, *why[: A.show], sep="\n    ")
print(dict(tally))
sys.exit(tally["DIFF"] > 0)
