#!/usr/bin/env python3
"""Pads with a size, drill or number that KiCad does not keep, or a stack that leaves out what KiCad fills in, against kicad-cli: `pcb upgrade`, `pcb downgrade`,
`project downgrade`, `fp upgrade` and `fp downgrade`; exit code, messages (but for the time) and every pad written.

usage: pad_sizes.py OURS KICAD
"""
import os, re, shutil, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor

CU, FLAT = '(layers "*.Cu")', '(layers "F.Cu")'
PADS = [f"{kind} (at 0 0) (size {size}) {drill} {CU if 'hole' in kind else FLAT}" for kind, size, drill in (
    ("thru_hole oval", "0.5 -0.625", "(drill 0.3)"), ("smd rect", "0 0", ""), ("smd rect", "0 1", ""), ("connect rect", "1 0", ""),
    ("smd rect", "0.000001 0.000001", ""), ("thru_hole circle", "0 0", "(drill 0)"), ("thru_hole circle", "1 1", "(drill -0.3)"),
    ("thru_hole circle", "1 1", "(drill 0)"), ("thru_hole circle", "1 1", ""), ("thru_hole circle", "1 1", "(drill oval 0 1)"),
    ("thru_hole circle", "1 1", "(drill oval 0.5 0.5)"), ("thru_hole circle", "1 1", "(drill oval 0.5 -1)"), ("thru_hole circle", "1 1", "(drill 0.5 0.6)"),
    ("thru_hole circle", "1 1", "(drill (offset 0.1 0))"), ("thru_hole circle", "1 1", "(drill 0 (offset 0.1 0))"), ("thru_hole circle", "1 1", "(drill 0.5 (offset 0 0))"),
    ("smd rect", "1 1", "(drill 0.3)"), ("smd rect", "1 1", "(drill oval 0.3 0.4)"), ("smd rect", "1 1", "(drill oval 0.3 (offset 0.1 0))"),
    ("np_thru_hole circle", "0 0", "(drill 1)"), ("np_thru_hole circle", "-1 -1", "(drill 0)"), ("np_thru_hole circle", "1 1", ""), ("np_thru_hole circle", "1 1", "(drill 1)"))]
PADS += ['smd rect (at 0 0) (size 1 0) (layers "F.Paste")', 'smd rect (at 3 0) (size 1 1) (layers "F.Paste" "F.Mask")']
SHOWN = int(os.environ.get("SHOWN", 230))
STACKS = [f'thru_hole circle (at 0 0) (size {a}) (drill 0.3) {CU} (remove_unused_layers no) UUID (padstack (mode front_inner_back) (layer "Inner" (shape {b[0]}) (size {b[1]}) {b[2]}(zone_connect -1)) (layer "B.Cu" (shape circle) (size {c}) (zone_connect -1)))'
          for a, b, c in (("0 0", ("circle", "0 0", ""), "1 1"), ("1 1", ("rect", "0 1", "(thermal_bridge_angle 45) "), "-1 1"))]
# Stacks that name only some layers, or not all of a land.
FRONTS = ('circle (at 0 0) (size 3 3) (drill 0.5)', 'roundrect (at 0 0) (size 3 2) (drill 0.5 (offset 0.2 0.1)) MORE (roundrect_rratio 0.1) (clearance 0.3) (zone_connect 2) (thermal_bridge_width 0.4) (thermal_bridge_angle 30) (thermal_gap 0.6)',
          'roundrect (at 0 0) (size 3 2) (drill 0.5) MORE (roundrect_rratio 0.1) (chamfer_ratio 0.3) (chamfer top_left bottom_right)', 'trapezoid (at 0 0) (size 3 2) (rect_delta 0 0.5) (drill 0.5)',
          'custom (at 0 0) (size 1 1) (drill 0.5) MORE (options (clearance convexhull) (anchor rect)) (primitives (gr_circle (center 0 0) (end 1 0) (width 0.1) (fill yes)))', 'circle (at 0 0) (size 0 0) (drill 0.5)')
LANDS = (("front_inner_back", ""), ("front_inner_back", '(layer "Inner" (size 1.5 1.4))'), ("front_inner_back", '(layer "B.Cu" (shape rect) (size 1.5 1.4))'),
         ("front_inner_back", '(layer "Inner" (shape rect) (size 1 1) (clearance 0.5)) (layer "B.Cu" (shape oval) (size 1.5 1.4))'), ("front_inner_back", '(layer "Inner" (size 0 0)) (layer "B.Cu" (clearance 0.2))'),
         ("front_inner_back", '(layer "Inner" (shape roundrect) (size 1 2) (chamfer_ratio 0.1) (chamfer top_left)) (layer "B.Cu" (shape custom) (size 1 1) (options (anchor circle)) (primitives (gr_line (start 0 0) (end 1 0) (width 0.3))))'),
         ("custom", ""), ("custom", '(layer "In1.Cu" (shape roundrect) (size 1.5 1.4) (thermal_bridge_angle 90))'), ("custom", '(layer "B.Cu" (shape circle) (size 1.5 1.5) (zone_connect 1)) (layer "In1.Cu" (size 0 1))'))
LEGS = '(layers "*.Cu") (remove_unused_layers no)'
PARTIAL = [f"thru_hole {f.replace('MORE', LEGS) if 'MORE' in f else f'{f} {LEGS}'} UUID (padstack (mode {m}) {rows})" for f in FRONTS for m, rows in LANDS]
# Pads that only their shape, layers or id tell apart.
TWINS = [f'smd {shape} (at 1 1) (size 1 1) (layers {layers}) {more}' for shape, more in (("roundrect", "(roundrect_rratio 0.25) (chamfer_ratio 0.2) (chamfer top_left)"), ("roundrect", "(roundrect_rratio 0.25)"), ("oval", ""), ("rect", ""), ("circle", ""))
         for layers in ('"B.Cu" "B.Mask"', '"F.Cu" "F.Mask"', '"F.Cu"')]


def footprint(pads, twin):
    rows = []
    for i, p in enumerate(pads):
        uid = f'(uuid "00000000-0000-4000-8000-0000000001{99 - i:02d}")'
        rows.append(f'(pad "{"A" if twin else i + 1}" ' + (p.replace("UUID", uid) if "UUID" in p else f"{p} {uid}") + ")")
    return "\n".join(rows) + "\n"


def main():
    tools = [os.path.abspath(x) for x in sys.argv[1:3]]
    top = tempfile.mkdtemp(prefix="pads-", dir=os.environ.get("BP_TMP"))
    sets = {f"p{i}": ([p], False) for i, p in enumerate(PADS + STACKS)} | {"all": (PADS + STACKS, False), "twins": (TWINS, True), "partial": (PARTIAL, False)} | {f"s{i}": ([p], False) for i, p in enumerate(PARTIAL)}
    for name, (pads, twin) in sets.items():
        for version in ("20260206", "20241229"):
            d = os.path.join(top, name + "-" + version)
            os.makedirs(d + "/L.pretty")
            body = footprint(pads, twin)
            open(d + "/p.kicad_pcb", "w").write(f'(kicad_pcb (version {version}) (generator "pcbnew") (generator_version "9.0") (general (thickness 1.6) (legacy_teardrops no)) (paper "A4") (layers (0 "F.Cu" signal) (4 "In1.Cu" signal) (6 "In2.Cu" signal) (2 "B.Cu" signal) (35 "F.Fab" user)) (setup (pad_to_mask_clearance 0))\n(footprint "L:P" (layer "F.Cu") (uuid "00000000-0000-4000-8000-000000000001") (at 50 50)\n{body}(embedded_fonts no)) (embedded_fonts no))')
            open(d + "/p.kicad_pro", "w").write('{"meta": {"filename": "p.kicad_pro", "version": 3}}')
            open(d + "/L.pretty/P.kicad_mod", "w").write(f'(footprint "P" (version {version}) (generator "pcbnew") (generator_version "9.0") (layer "F.Cu")\n{body}(embedded_fonts no))')
    commands = {"up": "pcb upgrade --force IN/p.kicad_pcb", "libup": "fp upgrade --force IN/L.pretty", "libdown": "fp downgrade --force --target 9.0 -o OUT/L.pretty IN/L.pretty",
                "dry": "pcb downgrade --dry-run --target 9.0 IN/p.kicad_pcb", "down9": "pcb downgrade --force --target 9.0 -o OUT/p.kicad_pcb IN/p.kicad_pcb",
                "down10": "pcb downgrade --force --target 10.0 -o OUT/p.kicad_pcb IN/p.kicad_pcb", "project": "project downgrade --force --target 9.0 -o OUT/q IN/p.kicad_pro"}

    def one(job):
        name, what = job
        seen = []
        for k, tool in enumerate(tools):
            out = os.path.join(top, "out", f"{name}-{what}-{k}")
            os.makedirs(out)
            source = os.path.join(top, name)
            if " upgrade " in commands[what]:
                source = shutil.copytree(source, out + "/in")
            r = subprocess.run([tool, *(a.replace("IN", source).replace("OUT", out) for a in commands[what].split())], capture_output=True, text=True, env=dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1", LC_ALL="C"))
            said = re.sub(r"\d\d:\d\d:\d\d:", "", r.stdout + "\n" + r.stderr).replace(out, "OUT").replace(source, "IN")
            rows = []
            for root, folders, names in os.walk(out):
                folders.sort()
                for n in sorted(names):
                    if n.endswith((".kicad_pcb", ".kicad_mod")) and not (what == "up" and n.endswith("mod")) and not (what == "libup" and n.endswith("pcb")):
                        text = open(os.path.join(root, n)).read()
                        rows += re.split(r"\n\t+(?=\(pad )", text)[1:]
            seen.append((r.returncode, said, [" ".join(x.split()) for x in rows]))
        return job, seen

    bad = 0
    jobs = [(f"{n}-{v}", c) for n in sets for v in ("20260206", "20241229") for c in commands]
    with ThreadPoolExecutor(8) as pool:
        for (name, what), (mine, theirs) in pool.map(one, jobs):
            if mine == theirs: continue
            bad += 1
            print("DIFFERENT", name, what, [k for k, x, y in zip(("code", "words", "pads"), mine, theirs) if x != y])
            for x, y in [z for z in zip(mine[2], theirs[2]) if z[0] != z[1]][:2]: print("  ours ", x[:SHOWN], "\n  KiCad", y[:SHOWN])
            if mine[1] != theirs[1]: print("  ours ", repr(mine[1][:200]), "\n  KiCad", repr(theirs[1][:200]))
    shutil.rmtree(top)
    print(f"{len(jobs) - bad} of {len(jobs)} the same")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
