#!/usr/bin/env python3
"""pad_openings.py CLI [BOARD.kicad_pcb ...]: solder paste and mask openings that are smaller, larger or unevenly larger than their
pads, for every pad shape, turned and in scaled footprints, in `pcb export dxf`, `svg` and `gerbers`, against KiCad 17.4. Also the
order in which `pcb export pos` checks its options and the board.

Left out, as we differ there on purpose: openings of trapezoid and chamfered pads in scaled footprints outside DXF, which KiCad
scales twice (12 mm for a pad of 3 mm at scale 4), and a custom pad with nothing left, which KiCad writes as an aperture of no size."""
import itertools, os, re, shutil, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor

OURS = os.path.abspath(sys.argv[1])
KICAD = os.environ.get("KICAD_CLI") or os.path.expanduser("~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.17.5/bin/kicad-cli")
WORK = tempfile.mkdtemp(prefix="pad-openings.", dir=os.environ.get("BP_TMP"))
ENV = dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1")
SHAPES = ("circle (at AT) (size 1 1)", "oval (at AT) (size 1 1.6)", "rect (at AT) (size 1 1)", "rect (at AT) (size 1.025 1.4)",
          "trapezoid (at AT) (size 1.5 1) (rect_delta 0 0.2)", "roundrect (at AT) (size 1 1) (roundrect_rratio 0.25)",
          "roundrect (at AT) (size 1 2) (roundrect_rratio 0.25)", "roundrect (at AT) (size 1.025 1.4) (roundrect_rratio 0.243902)",
          "roundrect (at AT) (size 1 1.5) (roundrect_rratio 0.2) (chamfer_ratio 0.2) (chamfer top_left bottom_right)",
          "roundrect (at AT) (size 1 1.5) (roundrect_rratio 0) (chamfer_ratio 0.3) (chamfer top_left top_right bottom_left bottom_right)",
          "custom (at AT) (size 0.5 0.5) (options (clearance outline) (anchor rect)) (primitives (gr_poly (pts (xy 0 0) (xy 1 0.2) (xy 0.8 1) (xy -0.2 0.7)) (width 0.1) (fill yes)))")
MARGINS = ((0, 0), (-0.0762, 0), (0.05, 0), (0, -0.1), (0, 0.1), (0.05, -0.1), (-0.05, 0.1), (-0.000005, -0.05), (-0.6, 0), (0, -0.5))


def board(margin, share, mask, scale, angle, twice=True):
    pads = []
    for i, shape in enumerate(SHAPES):
        if shape.startswith("custom") and (scale != 1 or margin < -0.5): continue
        if not twice and scale != 1 and ("trapezoid" in shape or "chamfer" in shape): continue
        pads.append(f'(pad "{i + 1}" smd {shape.replace("AT", f"{i * 3} 0 {angle}")} (layers "F.Cu" "F.Mask" "F.Paste"))')
    place = f"(transform (translate 50 50) (rotate {angle}) (scale {scale} {scale}))" if scale != 1 else f"(at 50 50 {angle})"
    return (f'(kicad_pcb (version 20261031) (generator "pcbnew") (general (thickness 1.6)) (paper "A3") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) '
            f'(1 "F.Mask" user) (3 "B.Mask" user) (13 "F.Paste" user) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance {mask:.6f}) '
            f'(pad_to_paste_clearance {margin:.6f}) (pad_to_paste_clearance_ratio {share})) '
            f'(footprint "L:P" (layer "F.Cu") {place} {" ".join(pads)}))\n')


def clean(data):
    text = data.decode("latin1")
    text = re.sub(r"\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d(?:[+-]\d\d:\d\d)?|\d{4}/\d\d/\d\d[ .]\d\d:\d\d:\d\d", "WHEN", text)
    text = re.sub(r'"(Vendor|Application|Version)": "[^"]*"', "SOFT", text)
    return [re.sub(r"(?<= date )\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d(?:[+-]\d\d:\d\d|Z)?", "DATE", x) for x in text.splitlines() if not re.search(r"CreationDate|ProjectId|SVG Image created", x)]


def runs(exe, path, out):
    got = {}
    plots = path.replace("case", "plot")
    if not os.path.exists(plots): plots = path
    for name, words in (("dxf", ["dxf", "--mode-multi"]), ("svg", ["svg", "--mode-multi"]), ("gerbers", ["gerbers"])):
        os.makedirs(f"{out}/{name}")
        p = subprocess.run([exe, "pcb", "export", *words, "-l", "F.Paste,F.Mask", "-o", f"{out}/{name}", path if name == "dxf" else plots], env=ENV, capture_output=True, text=True, timeout=300)
        got[f"{name} code"] = [p.returncode]
        for f in sorted(os.listdir(f"{out}/{name}")):
            with open(f"{out}/{name}/{f}", "rb") as h: got[f"{name} {f}"] = clean(h.read())
    return got


def orders(exe, path, out):
    """What `pos` says of a wrong option, for a board that loads and one that does not."""
    os.makedirs(out)
    got = {}
    for words in ("--format gerber", "--format gerber --side front", "--side up", "--units mil", "--units mil --side up", "--format gerber --units mil", "--format gerber --side both --variant A --variant B"):
        p = subprocess.run([exe, "pcb", "export", "pos", *words.split(), "-o", f"{out}/p.pos", path], env=ENV, capture_output=True, text=True, timeout=300)
        got[words] = [p.returncode, # KiCad adds where the file goes wrong.
                      re.sub(r"(Failed to load board): .*", r"\1", (p.stdout + p.stderr).replace(out, ""))]
    return got


def one(job):
    i, name, path, how = job
    k, o = (how(exe, path, f"{WORK}/{who}{i}") for who, exe in (("K", KICAD), ("O", OURS)))
    odd = []
    for what in sorted(k.keys() | o.keys()):
        a, b = k.get(what), o.get(what)
        if a != b: odd.append((what, next(((x, y) for x, y in zip(a or [], b or []) if x != y), f"{len(a or [])} and {len(b or [])} lines")))
    for who in "KO": shutil.rmtree(f"{WORK}/{who}{i}", True)
    return name, odd


jobs = []
if sys.argv[2:]:
    jobs = [(os.path.basename(p), os.path.abspath(p), runs) for p in sys.argv[2:]]
else:
    cases = [(m, s, mask, scale, angle) for (m, s), mask, (scale, angle) in itertools.product(MARGINS, (-0.05, 0.05), ((1, 0), (1, 30), (4, 0), (0.7, 0)))]
    for i, case in enumerate(cases):
        path = f"{WORK}/case{i}.kicad_pcb"
        with open(path, "w") as f: f.write(board(*case))
        with open(f"{WORK}/plot{i}.kicad_pcb", "w") as f: f.write(board(*case, twice=False))
        jobs.append(("paste %g share %g mask %g scale %g angle %g" % case, path, runs))
    with open(f"{WORK}/bad.kicad_pcb", "w") as f: f.write("(kicad_pcb (version 20261031")
    jobs += [("pos, a board", f"{WORK}/case0.kicad_pcb", orders), ("pos, a broken board", f"{WORK}/bad.kicad_pcb", orders), ("pos, no board", f"{WORK}/none.kicad_pcb", orders)]
bad = 0
with ThreadPoolExecutor(int(os.environ.get("J", "6"))) as pool:
    for name, odd in pool.map(one, [(i, *j) for i, j in enumerate(jobs)]):
        bad += bool(odd)
        for what, first in odd: print("DIFF", name, "|", what, "|", str(first)[:300])
print(f"{len(jobs) - bad} of {len(jobs)} the same")
shutil.rmtree(WORK, True)
sys.exit(bad > 0)
