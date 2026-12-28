#!/usr/bin/env python3
"""The order of texts, text boxes, tables, barcodes, dimensions, targets, images, points and shapes on a board and in
its footprints, against kicad-cli: `pcb upgrade` and `pcb downgrade` to 10.0 and 9.0. Many items are alike but for
one thing, so each step of KiCad's comparison counts. Compares exit codes, the ids in the order they are written and the
text of each item but for made-up ids.

usage: drawing_order.py OURS KICAD [SEED]
"""
import os, random, re, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor

ROW = re.compile(r'^(\t{1,2})\((\w+)[^\n]*\n(?:\1\t[^\n]*\n)*?\1\t\(uuid "(1a7e0000-[-0-9a-f]+)"\)', re.M)
ITEM = re.compile(r"^(\t{1,2})\((?!footprint|property|embedded)\w+[^\n]*\n(?:\1\t[^\n]*\n)+\1\)", re.M)
ID = re.compile(r"[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}")
DOT = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAAAAAA6fptVAAAACklEQVR4nGNgAAAAAgABSK+kcQAAAABJRU5ErkJggg=="


def effects(rng, box=False):
    pick = lambda *of: of[0] if rng.random() < 0.8 else rng.choice(of)
    face, size = pick("", '(face "DejaVu Sans")'), pick("1 1", "1.5 1", "1 1.5")
    just = " ".join(x for x in (pick("left", "", "right"), pick("top", "", "bottom"), pick("", "mirror")) if x)
    font = f'(font {face} (size {size}) (thickness {pick("0.1", "0.2")}) {pick("", "(bold yes)")} {pick("", "(italic yes)")} {pick("", "(line_spacing 1.2)")})'
    return f'(effects {font} {f"(justify {just})" if just else ""})'


def drawings(rng, own, head, kinds):
    rows = []
    near = lambda: f"{rng.randrange(20, 23)} {rng.randrange(20, 22)}"
    layer = lambda: f'(layer "{rng.choice(("F.SilkS", "Dwgs.User"))}")'
    line = lambda: f'(stroke (width {rng.choice(("0.1", "0.1", "0.2"))}) (type {rng.choice(("solid", "solid", "dash"))}))'
    words = lambda: rng.choice(("A", "A", "B", "a", "Ä"))
    for kind in kinds:
        for _ in range(rng.randrange(2, 7)):
            if kind == "text":
                rows.append(f'({head}_text {"user " if head == "fp" else ""}"{words()}" (at {near()} {rng.choice((0, 0, 90))}) {layer()} {own()} {effects(rng)})')
            elif kind == "box":
                turned = rng.random() < 0.2
                where = "(pts (xy 20 20) (xy 23 23) (xy 20 26) (xy 17 23)) (angle 45)" if turned else f"(start {near()}) (end {rng.choice((30, 31))} 26)"
                rows.append(f'({head}_text_box "{words()}" {where} (margins 1 1 1 1) {layer()} {own()} {effects(rng)} (border {rng.choice(("yes", "no"))}) {line()} (knockout no))')
            elif kind == "shape":
                shape = rng.choice((f"poly (pts (xy {near()}) (xy 30 21) (xy 30 {rng.choice((30, 31))}) (xy 22 30))",
                                    f"rect (start {near()}) (end {rng.choice((10, 30))} 30) (radius {rng.choice((1, 1.5))})",
                                    f"line (start {near()}) (end 30 30)", f"rect (start {near()}) (end 30 30)", f"circle (center {near()}) (end 30 30)"))
                rows.append(f'({head}_{shape} {line()} {"" if "line" in shape else "(fill no)"} {layer()} {own()})')
            elif kind == "table":
                side = layer(); wide = rng.choice((8, 8, 9)); x, y = near().split()
                cells = " ".join(f'(table_cell "{words()}" (start {int(x) + wide * i} {y}) (end {int(x) + wide * (i + 1)} {int(y) + 5}) (margins 1 1 1 1) (span 1 1) {side} (uuid "{own.other()}") {effects(rng)} (knockout no))' for i in range(2))
                rows.append(f'(table {own()} {side} (column_count 2) (border (external yes) (header yes) (stroke (width 0.1) (type solid))) (separators (rows no) (cols yes) (stroke (width 0.1) (type solid))) (column_widths {wide} {wide}) (row_heights 5) (cells {cells}))')
            elif kind == "barcode":
                rows.append(f'(barcode (at {near()} {rng.choice((0, 0, 90))}) {layer()} (size {rng.choice(("14 14", "14 14", "15 15"))}) (text "{words()}") (text_height {rng.choice(("1.27", "1"))}) (type {rng.choice(("qr", "qr", "datamatrix"))}) (ecc_level {rng.choice("LLQ")}) (hide yes) (knockout no) {own()})')
            elif kind == "dimension":
                side, what = layer(), rng.choice(("aligned", "aligned", "leader", "center", "orthogonal", "radial"))
                more = {"aligned": "(height 5)", "orthogonal": "(height 5) (orientation 0)", "radial": "(leader_length 3)"}.get(what, "")
                mine = own(); text = f'(gr_text "9" (at 25 25 0) {side} {mine} (effects (font (size 1 1) (thickness 0.1))))' if what != "center" else ""
                form = "(format (prefix \"\") (suffix \"\") (units 3) (units_format 1) (precision 4))" if what != "center" else ""
                rows.append(f'(dimension (type {what}) {side} {mine} (pts (xy {near()}) (xy 40 40)) {more} {form} (style (thickness 0.1) (arrow_length 1.27) (text_position_mode 0) {"(arrow_direction outward) (extension_height 0.58642)" if what in ("aligned", "orthogonal") else ""} {"(text_frame 0)" if what == "leader" else ""} (extension_offset 0.5) (keep_text_aligned yes)) {text})')
            elif kind == "target":
                rows.append(f'(target plus (at {near()}) (size 5) (width 0.1) {layer()} {own()})')
            elif kind == "image":
                rows.append(f'(image (at {near()}) {layer()} {own()} (data "{DOT}"))')
            elif kind == "point":
                rows.append(f'(point (at {near()}) (size {rng.choice((1, 1, 2))}) {layer()} {own()})')
    if head == "gr":
        # KiCad takes places at most 2 nm apart for equal, so the order of a chain of them hangs on how it went in.
        for _ in range(40):
            x, y = 50 + rng.randrange(9) * 1e-6, 50 + rng.randrange(6) * 1e-6
            rows.append(f'(gr_line (start {x:.6f} {y:.6f}) (end 60 60) (stroke (width 0.1) (type solid)) (layer "Dwgs.User") {own()})')
    rng.shuffle(rows)
    return rows


class Ids:
    """`(uuid "...")` with a new id at each call, in random order."""
    def __init__(self, rng):
        self.left = list(range(1, 600)); rng.shuffle(self.left)

    def other(self):
        return f"{self.left.pop():08x}-1a7e-4000-8000-000000000000"

    def __call__(self):
        return f'(uuid "1a7e0000-{self.left.pop():04x}-4000-8000-000000000000")'


def board(rng):
    own = Ids(rng)
    kinds = ["text", "box", "shape", "table", "barcode", "dimension", "target", "image", "point"]
    rows = drawings(rng, own, "gr", kinds)
    for side in "FB":
        turn = rng.choice((0, 90, 30))
        inner = "\n".join(drawings(rng, own, "fp", ["text", "box", "shape", "table", "barcode", "dimension", "image", "point"]))
        rows.append(f'(footprint "L:P" (layer "{side}.Cu") {own()} (at 90 40 {turn}) {inner} (embedded_fonts no))')
    names = "".join(f'({n} "{name}" {"signal" if name.endswith(".Cu") else "user"}) ' for n, name in ((0, "F.Cu"), (2, "B.Cu"), (5, "F.SilkS"), (7, "B.SilkS"), (17, "Dwgs.User"), (25, "Edge.Cuts")))
    return f'(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6) (legacy_teardrops no)) (paper "A4") (layers {names}) (setup (pad_to_mask_clearance 0))\n' + "\n".join(rows) + "\n(embedded_fonts no))"


def shuffled(text, rng):
    """KiCad's own file `text` with its drawings in random order, those of each footprint too."""
    def mixed(body, tabs):
        found = [m for m in re.finditer(rf"^{tabs}\((?:(?:gr|fp)_\w+|table|barcode|dimension|target|image|point|footprint)\b.*?^{tabs}\)\n", body, re.M | re.S)]
        rows = [m[0] for m in found]; rng.shuffle(rows)
        out, last = [], 0
        for m, row in zip(found, rows):
            if row.startswith("\t(footprint"): row = mixed(row, "\t\t")
            out += [body[last:m.start()], row]; last = m.end()
        return "".join(out) + body[last:]
    return mixed(text, "\t")


def main():
    tools, seed = [os.path.abspath(x) for x in sys.argv[1:3]], int((sys.argv + ["1"])[3])
    env = dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1", LC_ALL="C")
    with tempfile.TemporaryDirectory(dir=os.environ.get("BP_TMP")) as top:
        def source(i):
            """A board as KiCad 10 has it, in another order."""
            first, then = os.path.join(top, f"{i}.kicad_pcb"), os.path.join(top, f"{i}-10.kicad_pcb")
            with open(first, "w") as f: f.write(board(random.Random(seed * 100 + i)))
            subprocess.run([tools[1], "pcb", "downgrade", "--force", "--target", "10.0", "-o", then, first], check=True, capture_output=True, env=env, timeout=60)
            return shuffled(open(then).read(), random.Random(seed * 100 + i))

        def run(job):
            i, what = job
            text, seen = texts[i], []
            for k, tool in enumerate(tools):
                d = os.path.join(top, f"{i}-{what}-{k}")
                os.makedirs(d)
                name = os.path.join(d, "b.kicad_pcb")
                out = name if what == "up" else os.path.join(d, "o.kicad_pcb")
                with open(name, "w") as f: f.write(text)
                args = ["upgrade", "--force", name] if what == "up" else ["downgrade", "--force", "--target", what, "-o", out, name]
                r = subprocess.run([tool, "pcb", *args], capture_output=True, text=True, env=env, timeout=60)
                text_of = open(out).read() if os.path.exists(out) else ""
                rows = [(m[1], m[2], m[3]) for m in ROW.finditer(text_of)] if text_of else [r.stderr[-300:]]
                named = {}
                for m in ITEM.finditer(text_of):
                    ids = [x[0] for x in ID.finditer(m[0]) if x[0] in text]
                    if ids: named[ids[0]] = ID.sub(lambda x: x[0] if x[0] in text else "NEW", m[0])
                seen.append((r.returncode, rows, named))
            return i, what, text, seen

        jobs = [(i, what) for i in range(14) for what in ("up", "10.0", "9.0")]
        same = 0
        with ThreadPoolExecutor(4) as pool:
            texts = list(pool.map(source, range(14)))
            for i, what, text, (ours, theirs) in pool.map(run, jobs):
                if ours == theirs and len(theirs[1]) > 10: same += 1; continue
                if ours[:2] == theirs[:2]:
                    odd = [k for k in theirs[2] if theirs[2][k] != ours[2].get(k)]
                    print(f"DIFFERENT board {i} {what}: the text of {len(odd)} items")
                    print("  kinds:", ", ".join(sorted({theirs[2][k].split("\n")[0].strip().split()[0] for k in odd})))
                    odd.sort(key=lambda k: "dimension" in theirs[2][k])
                    for u, v in [(u, v) for k in odd[:3] for u, v in zip(ours[2].get(k, "").split("\n"), theirs[2][k].split("\n")) if u != v][:4]:
                        print(f"  ours  {u.strip()[:200]}\n  KiCad {v.strip()[:200]}")
                    continue
                j = next((j for j, (x, y) in enumerate(zip(ours[1], theirs[1])) if x != y), min(len(ours[1]), len(theirs[1])))
                print(f"DIFFERENT board {i} {what}: codes {ours[0]} {theirs[0]}, {len(ours[1])} and {len(theirs[1])} items, from {j}")
                for who, rows in (("ours", ours[1]), ("KiCad", theirs[1])):
                    for row in rows[j:j + 2]:
                        print(f"  {who:5} {row[1:] if len(row) == 3 else row}", next((x[:230] for x in (" ".join(m[0].split()) for m in ITEM.finditer(text)) if len(row) == 3 and row[2] in x), ""))
    print(f"{same} of {len(jobs)} the same")
    return same != len(jobs)


if __name__ == "__main__":
    sys.exit(main())
