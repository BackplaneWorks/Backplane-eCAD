#!/usr/bin/env python3
"""missing_outline.py CLI [BOARD.kicad_pcb ...]: where `pcb drc` marks a board without an outline, the middle of all there is on it,
against KiCad 17.4: drill maps (offset, mark size, pen, holes on other spans), drill charts, local grids, points and usual items.
Boards given are tried without their Edge.Cuts drawings if they have none in a footprint."""
import itertools, json, os, re, shutil, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor

OURS = os.path.abspath(sys.argv[1])
KICAD = os.environ.get("KICAD_CLI") or os.path.expanduser("~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.17.4/bin/kicad-cli")
WORK = tempfile.mkdtemp(prefix="missing-outline.", dir=os.environ.get("BP_TMP"))
ENV = dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1")
VIA = '(via (at 50 40) (size 0.8) (drill 0.4) (layers "F.Cu" "B.Cu"))'
INNER = '(via blind (at 90 70) (size 0.8) (drill 0.4) (layers "F.Cu" "In1.Cu"))'
PADS = ('(footprint "L:P" (layer "F.Cu") (at 80 20 30) (pad "1" thru_hole oval (at 3 1 30) (size 2 3) (drill oval 1 2 (offset 0.3 0.2)) (layers "*.Cu" "*.Mask")) '
        '(pad "2" np_thru_hole circle (at -4 0) (size 1 1) (drill 1) (layers "*.Cu" "*.Mask")))')
TEXT = '(gr_text "Hi" (at 60 50 20) (layer "F.SilkS") (effects (font (size 1 1) (thickness 0.15))))'


def dmap(offset="0 0", size="(size 1.5)", span="all"): return f'(drill_map (layer "Dwgs.User") (offset {offset}) {size} (span {span}) (outline_slots yes) (guide_cross no))'


def chart(external):
    cells = " ".join(f'(table_cell "x" (start {x} {y}) (end {x + 7} {y + 4}) (margins 1 1 1 1) (span 1 1) (layer "Dwgs.User") (effects (font (size 1 1))))' for y in (20, 24) for x in (10, 17))
    return (f'(drill_chart (layer "Dwgs.User") (column (id symbol)) (column (id drill_diameter)) (column_count 2) (border (external {external}) (header yes) (stroke (width 0.3) (type default))) '
            f'(separators (rows yes) (cols yes) (stroke (width 0.1) (type default))) (column_widths 7 7) (row_heights 4 4) (cells {cells}))')


def cases():
    for offset, size, span, holes in itertools.product(("0 0", "12 -7"), ("(size 1.5)", "(size 0.8)"), ("all", "0 31"), ((), (VIA,), (VIA, INNER), (PADS,))):
        yield f"map {offset} {size} {span} {len(' '.join(holes))}", [dmap(offset, size, span), *holes], ""
    for pen in ("0.05", "0.4"):
        yield f"map pen {pen}", [dmap("5 60"), VIA, INNER], f'(drill_symbol_profile (group_by size) (default_marks letters) (size 1.5) (width {pen}))'
    yield "two maps", [dmap("5 60"), dmap("-70 3", "(size 2)"), VIA], ""
    for ext in ("yes", "no"): yield f"chart {ext}", [chart(ext), TEXT], ""
    for angle in ("0", "33.7"):
        yield f"grid xy {angle}", [f'(grid_item xy (at 70 32) (extent 6.8 4.1) (spacing 1 1) (angle {angle}) (priority 1))', TEXT], ""
        for phi in ("73", "181.3", "359.9", "360"):
            yield f"grid polar {phi} {angle}", [f'(grid_item polar (at 70 32) (extent 6.803 {phi}) (spacing 1 15) (angle {angle}) (priority 1))', TEXT], ""
    yield "point", ['(point (at 20 30) (size 2) (layer "Dwgs.User"))', TEXT], ""
    yield "point without size", ['(point (at 20.0000005 30) (layer "Dwgs.User"))', TEXT], ""
    yield "point in a part", [PADS.replace('(pad "1"', '(point (at 30 40) (size 2) (layer "Dwgs.User")) (pad "1"'), TEXT], ""
    for word, turn in itertools.product(("", "${VALUE}", "\\nlast", "first\\n", " "), ("0", "35")):
        part = f'(footprint "L:Q" (layer "F.Cu") (at 80 20) (property "Value" "" (at 0 0 0) (layer "F.SilkS") (hide yes)) (fp_text user "{word}" (at 0 -9 {turn}) (layer "F.SilkS") (effects (font (size 1 1) (thickness 0.15)))))'
        yield f"no letters {word!r} {turn}", [part, VIA], ""
    for side in ("F.SilkS", "B.SilkS", "F.Fab"):
        for name in ("Reference", "Value", "Other"):
            yield f"{name} on {side}", [f'(footprint "L:Q" (layer "F.Cu") (at 80 20) (property "{name}" "Word" (at 0 -9 0) (layer "{side}") (effects (font (size 1 1) (thickness 0.15)))) (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu")))', VIA], ""
    for turn in ("0", "2.5", "47"):
        yield f"pad with an arc {turn}", [f'(footprint "L:A" (layer "F.Cu") (at 50 50) (pad "1" smd custom (at 0.55 -2.55 {turn}) (size 0.1 0.1) (layers "F.Cu") (options (clearance outline) (anchor circle)) (primitives (gr_arc (start 0 0) (mid 0.704278 1.28373) (end 0.608513 2.744826) (width 0.7)))))'], ""
    for side, turn, fab, words in itertools.product(("F.Cu", "B.Cu"), ("0", "30", "-90"), ("", "fab"), ("", '(property "Reference" "" (at 0 0 0) (layer "F.SilkS") (hide yes))', '(property "Value" "" (at 0 0 0) (layer "F.SilkS"))', '(fp_text reference "" (at 0 0) (layer "F.SilkS") hide)')):
        yield f"part without fields {side} {turn} {words[:20]} {fab}", [f'(footprint "L:N" (layer "{side}") (at 50 50 {turn}) {words} (pad "1" smd rect (at 0 0 {turn}) (size 0.1 0.1) (layers "{side}")))', '(via (at 90 90) (size 0.8) (drill 0.4) (layers "F.Cu" "B.Cu"))'], fab
    yield "usual", [VIA, PADS, TEXT], ""


def board(items, setup):
    more, setup = (' (35 "F.Fab" user)', "") if setup == "fab" else ("", setup)
    return ('(kicad_pcb (version 20261031) (generator "pcbnew") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (4 "In1.Cu" signal) (6 "In2.Cu" signal) (2 "B.Cu" signal) '
            f'(5 "F.SilkS" user) (1 "F.Mask" user) (3 "B.Mask" user) (17 "Dwgs.User" user) (25 "Edge.Cuts" user){more}) (setup (pad_to_mask_clearance 0) {setup}) {" ".join(items)})\n')


def mark(exe, path, out):
    p = subprocess.run([exe, "pcb", "drc", "--format", "json", "--severity-all", "-o", out, path], env=ENV, capture_output=True, text=True, timeout=300)
    try:
        with open(out) as f: found = json.load(f)["violations"]
    except (OSError, ValueError): return p.returncode, (p.stdout + p.stderr)[-200:]
    return p.returncode, [(v["pos"]["x"], v["pos"]["y"]) for v in found if v["type"] == "invalid_outline"]


def bare(text):
    """A board without its own drawings of the outline, or None if it has them elsewhere."""
    text = re.sub(r'(?ms)^(\t|  )\(gr_(?!text)\w+$.*?^\1\)\n', lambda m: "" if '"Edge.Cuts"' in m[0] else m[0], text)
    return None if re.search(r'\(layers? [^)]*"Edge\.Cuts"', text) else text


jobs = []
if sys.argv[2:]:
    for path in sys.argv[2:]:
        with open(path, errors="replace") as f: text = bare(f.read())
        if text: jobs.append((os.path.basename(path), text))
else: jobs = [(name, board(items, setup)) for name, items, setup in cases()]


def one(job):
    i, (name, text) = job
    path = f"{WORK}/case{i}.kicad_pcb"
    with open(path, "w") as f: f.write(text)
    return (name, *(mark(exe, path, f"{WORK}/{who}{i}.json") for who, exe in (("K", KICAD), ("O", OURS))))


bad = 0
with ThreadPoolExecutor(int(os.environ.get("J", "6"))) as pool:
    for name, k, o in pool.map(one, enumerate(jobs)):
        if k != o: bad += 1; print("DIFF", name, "| KiCad", k, "| ours", o)
        elif os.environ.get("SHOW"): print("same", name, k)
print(f"{len(jobs) - bad} of {len(jobs)} the same")
shutil.rmtree(WORK, True)
sys.exit(bad > 0)
