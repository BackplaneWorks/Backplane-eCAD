#!/usr/bin/env python3
"""closed_cutouts.py CLI: boards whose edges are drawn in footprints only, closed or open, one part or two, with copper beside them or not:
what `pcb export` gencad, hyperlynx, vrml, specctra, ipc2581 and odb say of the outline and the outline they write, against KiCad 17.4."""
import itertools, os, re, shutil, subprocess, sys, tempfile, zipfile
from concurrent.futures import ThreadPoolExecutor

OURS = os.path.abspath(sys.argv[1])
KICAD = os.environ.get("KICAD_CLI") or os.path.expanduser("~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.17.5/bin/kicad-cli")
WORK = tempfile.mkdtemp(prefix="closed-cutouts.", dir=os.environ.get("BP_TMP"))
ENV = dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1")
PEN = '(stroke (width 0.1) (type default)) (fill no) (layer "Edge.Cuts")'
EDGES = {"none": "", "circle": f"(fp_circle (center 0 0) (end 3 0) {PEN})", "circles": f"(fp_circle (center -6 0) (end -5 0) {PEN}) (fp_circle (center 6 0) (end 7 0) {PEN})",
         "open": f'(fp_line (start -3 -3) (end 3 -3) (stroke (width 0.1) (type default)) (layer "Edge.Cuts"))'}
WIDE = '(pad "1" smd rect (at 3.8 0) (size 2 1) (layers "F.Cu"))'  # its middle is outside, its edge inside
LANDS = ('(pad "1" thru_hole rect (at 3.4 0) (size 2 1) (drill 0.3) (layers "*.Cu") (padstack (mode front_inner_back) '
         '(layer "Inner" (shape rect) (size 2 1)) (layer "B.Cu" (shape circle) (size 0.6 0.6))))')
SLOT = '(pad "1" thru_hole oval (at {} 0) (size 2 3) (drill oval 1 2) (layers "*.Cu"))'
MASK = '(pad "1" smd rect (at 9 0) (size 1 1) (layers "F.Mask"))'
ROUND = '(pad "1" smd circle (at 3.6 3.6) (size 3.6 3.6) (layers "F.Cu"))'  # its box reaches the circle, the pad does not
PAD = '(pad "1" smd rect (at {} 0) (size 1 1) (layers "F.Cu"))'


def cases():
    for a, b, pad, own in itertools.product(EDGES, EDGES, ("0", "9"), ("", "closed", "open")):
        parts = [f'(footprint "T:F" (layer "F.Cu") (at {x} 100) (property "Reference" "U{x}" (at 0 0 0) (layer "F.SilkS")) {EDGES[e]} {PAD.format(pad)})' for x, e in ((100, a), (140, b))]
        if own == "closed": parts.append(f"(gr_rect (start 80 80) (end 160 120) {PEN})")
        if own == "open": parts.append('(gr_line (start 80 80) (end 160 80) (stroke (width 0.1) (type default)) (layer "Edge.Cuts"))')
        yield f"{a}, {b}, pad at {pad}, board {own or 'without'}", " ".join(parts)


    big = EDGES["circle"].replace("(end 3 0)", "(end 5 0)")
    for name, pad in (("wide", WIDE), ("lands", LANDS), ("slot in", SLOT.format(0)), ("slot out", SLOT.format(9)), ("mask", MASK), ("round", ROUND)):
        for a, b, own in (("circle", "", ""), ("circle", big, ""), (big, "circle", ""), ("circles", "circle", ""), ("circle", "", "closed"), ("open", "", "")):
            parts = [f'(footprint "T:F" (layer "F.Cu") (at {x} {y}) (property "Reference" "U{x}" (at 0 0 0) (layer "F.SilkS")) {EDGES.get(e, e)} {pad})' for x, y, e in ((100, 100, a), (140, 104, b)) if e]
            if own: parts.append(f"(gr_rect (start 80 80) (end 160 120) {PEN})")
            yield f"{name}: {a[:7]}, {b[:7]}, board {own or 'without'}", " ".join(parts)
    for side in ("F.Cu", "B.Cu"):  # turned, with the pad off to one side
        for turn in ("0", "90", "37"):
            for pad in ("(at 0 3.4 {}) (size 1 2)", "(at 0 -4.2 {}) (size 1 2)", "(at 3.2 2 {}) (size 2 0.4)"):
                yield f"turned {side} {turn} {pad}", (f'(footprint "T:F" (layer "{side}") (at 100 100 {turn}) {EDGES["circle"]} (pad "1" smd rect {pad.format(turn)} (layers "{side}")) (pad "2" smd rect (at 0 0 {turn}) (size 1 1) (layers "{side}")))'
                                                     f'(footprint "T:G" (layer "F.Cu") (at 120 100) {big} (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu")))')
    for x in (100, 200):  # cutouts of a part in the board and beside it
        yield f"cutouts at {x}", f'(footprint "T:F" (layer "F.Cu") (at {x} 100) {EDGES["circles"]} {PAD.format(0)}) (gr_rect (start 80 80) (end 160 120) {PEN})'


def says(exe, path, out):
    got = {}
    for kind, end in (("gencad", "cad"), ("hyperlynx", "hyp"), ("vrml", "wrl"), ("specctra", "dsn"), ("ipc2581", "xml"), ("odb", "zip")):
        p = subprocess.run([exe, "pcb", "export", kind, "-o", f"{out}.{end}", path], env=ENV, capture_output=True, text=True, timeout=300)
        got[kind] = p.returncode, [re.sub(r"^\d\d:\d\d:\d\d: ", "", x) for x in (p.stdout + p.stderr).splitlines() if "outline" in x.lower()]
        if kind == "gencad" and os.path.exists(f"{out}.cad"):
            with open(f"{out}.cad") as f: got["gencad board"] = re.search(r"(?s)\$BOARD.*?\$ENDBOARD", f.read())[0]
        if kind == "specctra" and os.path.exists(f"{out}.dsn"):
            with open(f"{out}.dsn") as f: got["specctra board"] = re.findall(r"(?s)\(boundary.*?\n    \)|\(keepout.*?\n", f.read())
        if kind == "hyperlynx" and os.path.exists(f"{out}.hyp"):
            with open(f"{out}.hyp") as f: got["hyperlynx board"] = re.search(r"(?s)\{BOARD.*?(?=\{STACKUP)", f.read())[0]
        if kind == "ipc2581" and os.path.exists(f"{out}.xml"):
            with open(f"{out}.xml") as f: got["ipc2581 board"] = re.findall(r"(?s)<Profile>.*?</Profile>", f.read())
        if kind == "odb" and os.path.exists(f"{out}.zip"):
            with zipfile.ZipFile(f"{out}.zip") as z:
                for n in z.namelist():
                    if n.endswith("/profile") or "/rout" in n and n.endswith("/features"): got["odb " + "/".join(n.split("/")[-2:])] = z.read(n).decode()
    return got


def one(job):
    i, (name, items) = job
    path = f"{WORK}/case{i}.kicad_pcb"
    with open(path, "w") as f:
        f.write('(kicad_pcb (version 20260206) (generator "pcbnew") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (1 "F.Mask" user) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) ' + items + ")\n")
    k, o = (says(exe, path, f"{WORK}/{who}{i}") for who, exe in (("K", KICAD), ("O", OURS)))
    return name, [(x, k.get(x), o.get(x)) for x in sorted(k.keys() | o.keys()) if k.get(x) != o.get(x)]


jobs, bad = list(cases()), 0
with ThreadPoolExecutor(int(os.environ.get("J", "6"))) as pool:
    for name, odd in pool.map(one, enumerate(jobs)):
        bad += bool(odd)
        for x, a, b in odd:
            a, b = str(a), str(b)
            at = max(0, len(os.path.commonprefix([a, b])) - 40) if min(len(a), len(b)) > 160 else 0
            print("DIFF", name, "|", x, "| KiCad", repr(a[at:at + 200]), "| ours", repr(b[at:at + 200]))
print(f"{len(jobs) - bad} of {len(jobs)} the same")
shutil.rmtree(WORK, True)
sys.exit(bad > 0)
