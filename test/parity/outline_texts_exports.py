#!/usr/bin/env python3
"""ODB++, IPC-2581, Gerber, SVG and DXF of texts in outline fonts (with bars, of several lines, knocked out, in boxes, tables, dimensions
and parts) and of the packages of turned parts on both sides, against KiCad.

usage: outline_texts_exports.py OURS KICAD [FONT]

Takes a font that is installed here (DejaVu Sans by default). Exits 1 on any difference, but for single points of
packages and dimensions a nanometre off, which it counts. Not among the cases: several text boxes on the board that are given by
four points and say the same. In IPC-2581 KiCad leaves the borders of all of them where the first is; ours has each in its place.
"""
import math, os, re, shutil, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor

HEAD = ('(kicad_pcb (version 20241229) (generator "pcbnew") (generator_version "9.0") (general (thickness 1.6)) (paper "A3") '
        '(layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (7 "B.SilkS" user) (25 "Edge.Cuts" user) (35 "F.Fab" user) (33 "B.Fab" user)) (setup) (net 0 "")\n')
EDGE = '(gr_rect (start 0 0) (end 330 230) (stroke (width 0.1) (type solid)) (fill no) (layer "Edge.Cuts") (uuid "00000000-0000-4000-8000-ffffffffffff"))\n)\n'
WORDS = ["~{RST}", "x~{RST}y", "~{A}~{B}", "~{A_{2}}", "RST", "~{A}\\nB~{C}", "~{ }", "~{A~{B}}", "A\\n~{B}\\n\\n~{ }", "A_{2}", "A\\n\\nB"]
FORMS = [(0.8, 0.7, 0.16, 0, ""), (1, 2, 0.3, 0, "(justify left mirror)"), (2, 1, 0.15, 33, "(justify right top)"), (1.5, 1.5, 0.21, 270, ""), (1, 1, 0.05, 180, "(justify bottom)")]
PLACES = ["text", "stale", "knockout", "box", "table", "dimension", "part", "field", "stroke part", "stroke dimension"]
FORMATS = {"ODB++": ("odb --compression none -o out/odb",), "IPC-2581": ("ipc2581 -o out/a.xml",), "IPC-2581B": ("ipc2581 --version B -o out/a.xml",),
           "Gerber": ("gerbers -o out/",), "SVG": ("svg --mode-multi -l F.SilkS,B.SilkS,F.Fab,B.Fab,F.Cu,B.Cu -o out/",), "DXF": ("dxf --mode-multi -l F.SilkS,B.SilkS,F.Fab,B.Fab,F.Cu,B.Cu -o out/",)}


def uid(k, n): return f'(uuid "00000000-0000-4000-8000-{k}{n:011x}")'


def corners(x, y, turn):
    if turn % 90 == 0: return f"(start {x} {y}) (end {x + 12} {y + 12})"
    c, s = math.cos(math.radians(turn)), math.sin(math.radians(turn))
    return "(pts " + " ".join("(xy %.6f %.6f)" % (x + u * c + v * s, y - u * s + v * c) for u, v in ((0, 0), (12, 0), (12, 12), (0, 12))) + ")"


def label(kind, name, words, x, y, turn, layer, k, n, effects): return f'({kind} "{name}" "{words}" (at {x} {y} {turn}) (layer "{layer}") {uid(k, n)} {effects})'


def item(place, n, word, form, font, bold, x, y):
    h, w, pen, turn, just = form
    side = "B" if "mirror" in just else "F"
    face = "" if place.startswith("stroke") else f'(face "{font}") '
    e = f'(effects (font {face}(size {h} {w}) (thickness {pen}){" (bold yes)" if bold else ""}) {just})'
    silk = f'(layer "{side}.SilkS")'
    if place in ("text", "stale"):
        old = f' (render_cache "{word}" {turn} (polygon (pts (xy {x} {y}) (xy {x + 1} {y}) (xy {x + 1} {y + 1}))))' if place == "stale" else ""
        return f'(gr_text "{word}" (at {x} {y} {turn}) {silk} {uid(0, n)} {e}{old})\n'
    if place == "knockout": return f'(gr_text "{word}" (at {x} {y} {turn}) (layer "{side}.Cu" knockout) {uid(0, n)} {e})\n'
    if place == "box":
        return f'(gr_text_box "{word}" {corners(x, y, turn)} (margins 1 1 1 1) (angle {turn}) {silk} {uid(0, n)} {e} (border {"yes" if n % 2 else "no"}) (stroke (width 0.1) (type solid)))\n'
    if place == "table":
        if n % 10: return ""
        return (f'(table (column_count 1) {silk} (border (external yes) (header yes) (stroke (width 0.1) (type solid))) (separators (rows yes) (cols yes) (stroke (width 0.1) (type solid))) '
                f'(column_widths 14) (row_heights 12) (cells (table_cell "{word}" (start {x} {y}) (end {x + 14} {y + 12}) (margins 1 1 1 1) (span 1 1) {silk} {uid(0, n)} {e})))\n')
    if place.endswith("dimension"):
        return (f'(dimension (type aligned) {silk} {uid(0, n)} (pts (xy {x} {y}) (xy {x + 10} {y + n % 3})) (height 3) (gr_text "{word}" (at {x + 5} {y + 1} 0) {silk} {uid(6, n)} {e}) '
                f'(format (prefix "") (suffix "") (units 3) (units_format 1) (precision 4) (override_value "{word}")) (style (thickness 0.2) (arrow_length 1.27) (text_position_mode {n % 3}) (extension_height 0.58642) (extension_offset 0.5) keep_text_aligned))\n')
    part = (0, 90, 33)[n % 3]
    usual = "(effects (font (size 1 1) (thickness 0.15)))"
    value = label("property", "Value", word.replace("\\n", ""), 0, -3, turn, f"{side}.Fab", 5, n, e) if place == "field" else label("property", "Value", f"V{n}", 0, -3, part, f"{side}.Fab", 5, n, usual)
    own = "" if place == "field" else label("fp_text", "", word, 0, 0, turn + part, f'{side}.{"Fab" if place == "stroke part" or n % 2 == 0 else "SilkS"}', 0, n, e).replace('fp_text ""', "fp_text user")
    return (f'(footprint "X:F{n}" (layer "{side}.Cu") {uid(2, n)} (at {x} {y} {part}) {label("property", "Reference", f"U{n}", 0, 3, 0, f"{side}.SilkS", 4, n, usual)} {value} {own} '
            f'(pad "1" smd rect (at 0 5 {part}) (size 1 1) (layers "{side}.Cu") {uid(3, n)}))\n')


def texts(place, font):
    out, n = "", 0
    for i, word in enumerate(WORDS):
        for k, form in enumerate(FORMS):
            for bold in (False, True):
                n += 1
                out += item(place, n, word, form, font, bold, 20 + 30 * (2 * k + bold), 20 + 18 * i)
    return HEAD + out + EDGE


def turned(side, just, kind, font):
    """Parts at many angles, each with a text at a right angle to it."""
    out, n = "", 0
    for part in (0, 1, 33, 90, 120, 180, 200, 270, 300):
        for own in (0, 90, 180, 270):
            n += 1
            face = f'(face "{font}") ' if "outline" in kind else ""
            loose = "(unlocked yes) " if "unlocked" in kind else ""
            out += (f'(footprint "X:F{n}" (layer "{side}.Cu") {uid(2, n)} (at {20 + 15 * (n % 20)} {20 + 15 * (n // 20)} {part}) '
                    f'(fp_text user "RST{n}" (at 1 0.5 {(part + own) % 360}) {loose}(layer "{side}.SilkS") {uid(1, n)} (effects (font {face}(size 1 1) (thickness 0.15)) (justify {just})))'
                    + "".join(label("property", name, f"{name[0]}{n}", 0, 3, part, f"{side}.Fab", k, n, "(effects (font (size 1 1) (thickness 0.15)))") for name, k in (("Reference", 5), ("Value", 6)))
                    + f'(pad "1" smd rect (at 0 5 {part}) (size 1 {1 + n / 1000}) (layers "{side}.Cu") {uid(3, n)}))\n')
    return HEAD + out + EDGE


def box(n, k, side, part, own, words, just="", border=True, pen=0.1, margins="1 1 1 1", reach=(-5, -4, 6, 4), points=False, face=""):
    """A text box of a part, by two corners or all four."""
    x0, y0, x1, y1 = reach
    c, s = math.cos(math.radians(own)), math.sin(math.radians(own))
    u, v = (x0 + x1) / 2, (y0 + y1) / 2
    shape = "(pts " + " ".join("(xy %.6f %.6f)" % (u + (x - u) * c + (y - v) * s, v - (x - u) * s + (y - v) * c) for x, y in ((x0, y0), (x1, y0), (x1, y1), (x0, y1))) + ")" if points else f"(start {x0} {y0}) (end {x1} {y1})"
    just = f"{just} mirror".strip() if side == "B" else just
    return (f'(fp_text_box "{words}" {shape} (margins {margins}) (angle {own}) (layer "{side}.{"SilkS" if n % 2 else "Fab"}") {uid(k, n)} (effects (font {face}(size 1 1) (thickness 0.15)) {f"(justify {just})" if just else ""}) '
            f'(border {"yes" if border else "no"}) {"" if pen is None else f"(stroke (width {pen}) (type solid))"})\n')


def boxed_part(n, side, part, name, inside):
    usual = "(effects (font (size 1 1) (thickness 0.15)))"
    yard = f'(fp_rect (start -8 -7) (end 8 7) (stroke (width 0.05) (type solid)) (fill no) (layer "{side}.CrtYd") {uid(7, n)})' if n % 5 == 0 else ""
    return (f'(footprint "X:{name}" (layer "{side}.Cu") {uid(2, n)} (at {20 + 25 * (n % 12)} {20 + 25 * (n // 12)} {part}) '
            + "".join(label("property", nm, f"{nm[0]}{n}", 0, 3, part, f"{side}.Fab", k, n, usual) for nm, k in (("Reference", 4), ("Value", 5))) + inside + yard
            + "".join(f'(pad "{k + 1}" smd rect (at {3 * k} 5 {part}) (size 1 1) (layers "{side}.Cu") {uid(8 + k, n)})' for k in (0, 1)) + ")\n")


def boxes(kind, font):
    """Text boxes of parts: turned every way, sharing a package or not, and of odd sizes and words."""
    out, n = "", 0
    face = f'(face "{font}") '
    for side in "FB":
        if kind == "plain":
            for just in ("", "left top", "right bottom"):
                for part, own in ((0, 0), (90, 0), (33, 0), (180, 90), (200, 270), (0, 180)):
                    for border, pen in ((True, 0.1), (False, 0.3)):
                        n += 1
                        out += boxed_part(n, side, part, f"F{n}", box(n, 1, side, part, own, f"one two three {n}", just, border, pen))
            for part, own in ((0, 33), (33, 120), (90, 33)):
                n += 1
                out += boxed_part(n, side, part, f"F{n}", box(n, 1, side, part, own, f"free {n}", "left top", points=True))
        if kind == "alike":
            # Parts of one name that differ in one thing each, every one placed three ways.
            ways = [{}, {"words": "same  words here"}, {"margins": "2 1 1 1"}, {"border": False}, {"pen": 0.2}, {"pen": None}, {"pen": None, "words": ""}, {"pen": 0, "words": ""}, {"just": "right top"}, {"own": 90}, {"reach": (-5, -4, 7, 4)}, {"words": "${REFERENCE}"}, {"twice": 0}, {"twice": 1}]
            # The first part of a package gives its shape, so the back has them the other way round.
            for way in ways if side == "F" else ways[::-1]:
                for part in (0, 90, 33):
                    n += 2
                    given = {"own": 0, "words": "same words here", "just": "left top", **way}
                    first = given.pop("twice", None)
                    one = box(n + 1, 1, side, part, **given)
                    two = box(n + 1, 6, side, part, 0, "other words", border=False, reach=(-5, 1, 6, 4))
                    out += boxed_part(n + 1, side, part, "S", one if first is None else two + one if first else one + two)
        if kind == "odd":
            for part, own, points, words in ((0, 33, False, "a b"), (33, 33, False, "a b"), (33, 0, True, "level"), (20, 90, True, "up"), (0, 0, False, ""), (45, 0, False, " "), (0, 0, False, "${VALUE} x"), (90, 270, False, "two\\nlines _{a}"), (10, 350, False, "~{RST} b")):
                for just in ("", "right top"):
                    for border in (True, False):
                        n += 1
                        out += boxed_part(n, side, part, f"F{n}", box(n, 1, side, part, own, words + (str(n) if points else ""), just, border, 0.12, "0.7 0.5 0.3 0.1", (-5, -3.33333, 6.123457, 4), points))
        if kind == "outline":
            for part, own in ((0, 0), (33, 90), (90, 180), (200, 270)):
                for just in ("", "right top"):
                    for border in (True, False):
                        n += 1
                        out += boxed_part(n, side, part, f"F{n}", box(n, 1, side, part, own, ("Ab ~{c}", "~{x}y", "8g", "iB", "_{a} b", " @")[n % 6], just, border, 0.12, face=face))
    return HEAD.replace('(35 "F.Fab" user)', '(31 "F.CrtYd" user) (29 "B.CrtYd" user) (35 "F.Fab" user)') + out + EDGE


def read(folder):
    """What was written, without times and who wrote it."""
    out = {}
    for at, _, names in os.walk(folder):
        for name in names:
            s = open(f"{at}/{name}", errors="replace").read()
            s = re.sub(r"\d{4}[-/]?\d\d[-/]?\d\d[T .]?\d\d:?\d\d:?\d\d\S*", "TIME", s)
            out[os.path.relpath(f"{at}/{name}", folder)] = [l for l in s.split("\n") if not re.search(r"<SoftwarePackage|SAVE_|CREATION|GenerationSoftware|Created by|CreationDate|\"(Vendor|Application|Version)\":", l)]
    return out


def one(job):
    name, board, form, loose, tools = job
    got = []
    for tool in tools:
        d = tempfile.mkdtemp(prefix="letters-")
        os.mkdir(d + "/out")
        open(d + "/in.kicad_pcb", "w").write(board)
        r = subprocess.run([tool, "pcb", "export", *FORMATS[form][0].split(), "in.kicad_pcb"], cwd=d, capture_output=True, text=True, env=dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1"))
        got.append((r.returncode, read(d + "/out"), (r.stdout + r.stderr)[-300:]))
        shutil.rmtree(d)
    (kicad_code, kicad, said), (code, ours, words) = got
    if kicad_code or not kicad: return f"{name}, {form}: KiCad wrote nothing to compare: {said}", 1
    if code: return f"{name}, {form}: exit {code}: {words}", 1
    wrong, near = [], 0
    for f in sorted(set(kicad) | set(ours)):
        a, b = kicad.get(f, []), ours.get(f, [])
        if a == b: continue
        # Gerbers count in nanometres, plots write four digits.
        number, off = (r"(?<=[XYIJ])-?\d+", 1) if form == "Gerber" else (r"-?\d+\.\d+", 1.01e-4 if form == "SVG" else 2.5e-6)
        if loose and len(a) == len(b) and all(re.sub(number, "#", x) == re.sub(number, "#", y) and all(abs(float(u) - float(v)) <= off for u, v in zip(re.findall(number, x), re.findall(number, y))) for x, y in zip(a, b)):
            near += sum(x != y for x, y in zip(a, b))
            continue
        wrong.append(f + next((f": {x[:90]!r}, ours {y[:90]!r}" for x, y in zip(a, b) if x != y), ": of another length"))
    return f"{name}, {form}: " + ("; ".join(wrong[:3]) if wrong else f"{near} points a nanometre off" if near else "same"), bool(wrong)


def main():
    tools = [os.path.abspath(sys.argv[2]), os.path.abspath(sys.argv[1])]
    font = (sys.argv[3:] or ["DejaVu Sans"])[0]
    boards = [(place, texts(place, font), place == "stroke dimension") for place in PLACES]
    for side, just in (("B", "left mirror"), ("B", "right bottom mirror"), ("F", "left"), ("F", "right bottom")):
        for kind in ("stroke", "outline", "unlocked stroke", "unlocked outline"):
            boards.append((f"turned parts {side} {just}, {kind}", turned(side, just, kind, font), "outline" in kind))
    boards += [(f"text boxes of parts, {kind}", boxes(kind, font), False) for kind in ("plain", "alike", "odd", "outline")]
    jobs = [(name, board, form, loose, tools) for name, board, loose in boards for form in FORMATS]
    bad = 0
    with ThreadPoolExecutor(8) as pool:
        for line, wrong in pool.map(one, jobs):
            print(line, flush=True)
            bad += wrong
    print(f"{len(jobs) - bad} of {len(jobs)} the same")
    sys.exit(bad > 0)


main()
