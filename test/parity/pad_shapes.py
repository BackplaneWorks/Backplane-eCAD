#!/usr/bin/env python3
"""Shapes inside custom pads in plots and fabrication files, against kicad-cli: lines, arcs, circles, rectangles, polygons and curves, hollow, solid and
hatched, with and without a pen, in turned pads on both sides, alone and with others. Compares copper and mask in SVG, PDF, DXF
and Gerber, and whole IPC-2581, ODB++, Specctra and HyperLynx files.

usage: pad_shapes.py OURS KICAD [--seed N] [--count N of mixed boards]
"""
import argparse, os, pathlib, random, re, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import plot_diff

U = "11111111-1111-4111-8111-1111111111"
HOLLOW = ["line", "arc", "oldarc", "curve"]
FULL = ["circle", "rect", "round", "poly"]
FILLS = ["yes", "no", "hatch", "reverse_hatch", "cross_hatch", ""]
FORMATS = {"svg": ["--mode-single"], "pdf": ["--mode-single"], "dxf": [], "gerber": []}
WHOLE = {"ipc2581": [], "odb": ["--compression", "none"], "specctra": [], "hyperlynx": []}
# What says when, where and with what a file was made.
MADE = re.compile(r"^\{BOARD |HistoryRecord|<Avl|(CREATION|SAVE)_(DATE|APP|USER)|SAVE_|SOURCE|^\(pcb |host_|^\* |^# \d{4}-|\{VERSION|created", re.I)


def shape(kind, fill, width, dx=0, dy=0):
    at = lambda x, y: f"{x + dx} {y + dy}"
    pen, full = f"(width {width})", f"(fill {fill})" if fill else ""
    return {"line": f"(gr_line (start {at(-3, -2)}) (end {at(3, 1)}) {pen})", "arc": f"(gr_arc (start {at(-3, 0)}) (mid {at(0, 2)}) (end {at(3, 0)}) {pen})",
            "curve": f"(gr_curve (pts (xy {at(-3, 0)}) (xy {at(-1, 3)}) (xy {at(1, -3)}) (xy {at(3, 0)})) {pen})",
            "oldarc": f"(gr_arc (start {at(0, 0)}) (end {at(3, 0)}) (angle 250) {pen})", "round": f"(gr_rect (start {at(-3, -2)}) (end {at(3, 2)}) (radius 1.2) {pen} {full})",
            "circle": f"(gr_circle (center {at(0, 0)}) (end {at(3, 0)}) {pen} {full})", "rect": f"(gr_rect (start {at(-3, -2)}) (end {at(3, 2)}) {pen} {full})",
            "poly": f"(gr_poly (pts (xy {at(-3, -2)}) (xy {at(3, -2)}) (xy {at(4, 2)}) (xy {at(-3, 3)})) {pen} {full})"}[kind]


def board(shapes, turn, side, anchor):
    # Only old files have arcs by an angle, and they number their layers in another way.
    old = any("(angle" in s for s in shapes)
    first = '(version 20200829) (generator pcbnew)' if old else '(version 20260206) (generator "pcbnew") (generator_version "10.0")'
    back, front_mask, back_mask = (31, 39, 38) if old else (2, 1, 3)
    return (f'(kicad_pcb {first} (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) ({back} "B.Cu" signal) ({front_mask} "F.Mask" user) ({back_mask} "B.Mask" user))'
            f' (setup (pad_to_mask_clearance 0.05)) (footprint "L:P" (layer "{side}.Cu") (uuid "{U}20") (at 50 50 {turn}) (pad "1" smd custom (at 1 0 {turn}) (size 1 1) (layers "{side}.Cu" "{side}.Mask")'
            f' (options (clearance outline) (anchor {anchor})) (primitives {" ".join(shapes)}) (uuid "{U}21"))))')


def drawn(path, form):
    """What a file draws, without the names, dates and versions in it."""
    if not os.path.exists(path): return "no file"
    if form in WHOLE:
        files = [path] if os.path.isfile(path) else sorted(os.path.join(d, n) for d, _, ns in os.walk(path) for n in ns)
        return [(os.path.relpath(f, path), [l for l in open(f, encoding="utf-8", errors="replace").read().splitlines() if not MADE.search(l)]) for f in files]
    if form == "pdf": return plot_diff.pdf_shapes(pathlib.Path(path))
    text = open(path, encoding="utf-8", errors="replace").read()
    if form == "svg": return re.sub(r"<title>.*?</title>", "", text, flags=re.S)
    if form == "gerber": return re.sub(r"^%TF\.(CreationDate|ProjectId).*\n|(?<= date )\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d(?:[+-]\d\d:\d\d|Z)?", "", text, flags=re.M)
    return text


def first_difference(ours, theirs):
    for (name, mine), (other, his) in zip(ours[0][1], theirs[0][1]):
        if name != other: return f"files {name} {other}"
        if mine != his: return f"{name}: {next(((a[:70], b[:70]) for a, b in zip(mine, his) if a != b), (len(mine), len(his)))}"
    return "files"


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("ours"); p.add_argument("kicad"); p.add_argument("--seed", type=int, default=1); p.add_argument("--count", type=int, default=24); p.add_argument("--only", nargs="*", help="formats")
    a = p.parse_args()
    rnd = random.Random(a.seed)
    boards = []
    for kind in HOLLOW + FULL:
        for fill in FILLS if kind in FULL else [""]:
            for width in ("0", "0.2"):
                boards.append((f"{kind}-{fill or 'unsaid'}-{width}", board([shape(kind, fill, width)], rnd.choice([0, 30, 90]), rnd.choice("FB"), "circle")))
    for i in range(a.count):
        # KiCad reads an arc by three points and one by an angle in different versions of the file.
        kinds = HOLLOW + FULL
        kinds.remove(rnd.choice(["arc", "oldarc"]))
        some = [shape(rnd.choice(kinds), rnd.choice(FILLS), rnd.choice(["0", "0.15", "0.3"]), rnd.randrange(-3, 4), rnd.randrange(-3, 4)) for _ in range(rnd.randrange(2, 5))]
        boards.append((f"mixed-{i}", board(some, rnd.choice([0, 30, 45, 90, 200]), rnd.choice("FB"), rnd.choice(["rect", "circle"]))))
    with tempfile.TemporaryDirectory(prefix="pads-", dir=os.environ.get("BP_TMP")) as top:
        def run(job):
            name, text, form = job
            seen = []
            for who, tool in (("o", a.ours), ("k", a.kicad)):
                d = os.path.join(top, f"{name}-{form}-{who}")
                os.makedirs(d)
                src = os.path.join(d, "b.kicad_pcb")
                with open(src, "w") as f: f.write(text)
                got = []
                if form in WHOLE:
                    out = os.path.join(d, "out" if form == "odb" else "out." + form)
                    r = subprocess.run([tool, "pcb", "export", form, *WHOLE[form], "-o", out, src], capture_output=True, text=True, env=dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1"), timeout=60)
                    seen.append([(r.returncode, drawn(out, form))])
                    continue
                for layer in [f"{text.split('(footprint')[1].split('(layer ')[1][1]}.{x}" for x in ("Cu", "Mask")]:
                    out = os.path.join(d, layer + "." + form)
                    kind = "gerbers" if form == "gerber" else form
                    to = os.path.join(d, layer) + "/" if form == "gerber" else out
                    if form == "gerber": os.makedirs(to)
                    r = subprocess.run([tool, "pcb", "export", kind, *FORMATS[form], "--layers", layer, "-o", to, src], capture_output=True, text=True, env=dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1"), timeout=60)
                    if form in ("gerber", "dxf"):
                        out = next((os.path.join(r_, n) for r_, _, ns in os.walk(d) for n in sorted(ns) if layer.replace(".", "_") in n and not n.endswith("gbrjob")), out)
                    got.append((r.returncode, drawn(out, form)))
                seen.append(got)
            return name, form, seen

        jobs = [(n, t, f) for n, t in boards for f in a.only or [*FORMATS, *WHOLE]]
        same = 0
        with ThreadPoolExecutor(8) as pool:
            for name, form, (ours, theirs) in pool.map(run, jobs):
                if ours == theirs and all(x[0] == 0 and x[1] != "no file" for x in theirs): same += 1
                else: print("DIFFERENT", form, name, "codes", [x[0] for x in ours], [x[0] for x in theirs], "no file" if any(x[1] == "no file" for x in ours + theirs) else first_difference(ours, theirs) if form in WHOLE else "")
        print(f"{same} of {len(jobs)} the same")
        return same != len(jobs)


if __name__ == "__main__":
    sys.exit(main())
