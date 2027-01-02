#!/usr/bin/env python3
"""Drawings on a sheet as `sch upgrade` and `sch downgrade` rewrite them, against kicad-cli: arcs that are turned, straight or almost
straight, fills like the outline with and without a colour of the stroke, in shapes, text boxes, tables and rule areas, and symbols
with pins that count as one number (1 and 01).

    sheet_drawings.py OURS KICAD [--show]

Each case is one generated sheet, through sch upgrade and sch downgrade to 10.0 and 9.0, by exit code and the whole file. The bridge is off.
Left out: line endings and hatches, which the older versions lack."""
import concurrent.futures as cf, difflib, os, random, subprocess, sys, tempfile
from pathlib import Path

OURS, KICAD = map(os.path.abspath, [a for a in sys.argv[1:] if a != "--show"][:2])
SHOW = "--show" in sys.argv
FX = "(effects (font (size 1.27 1.27)))"
FORMATS = (20211123, 20231120, 20250114, 20260306)


class Ids:
    def __init__(self): self.n = 0
    def __call__(self): self.n += 1; return f'(uuid "{self.n:08x}-1111-4111-8111-111111111111")'


def sheet(version, items, symbols=""):
    return f'(kicad_sch (version {version}) (generator "eeschema") (uuid "10000000-1111-4111-8111-111111111111") (paper "A4") (lib_symbols {symbols})\n ' + "\n ".join(items) + '\n (sheet_instances (path "/" (page "1"))))\n'


def stroke(color): return f'(stroke (width 0.2) (type default){f" (color {color})" if color else ""})'


def arcs(r, version):
    uid, out = Ids(), []
    for _ in range(60):
        x, y, w = (r.randint(20, 4000) / 20 for _ in range(3))
        bend = r.choice([0, 0.0001, -0.0001, 0.0003, 0.01, 1.27, -1.27, 20.5, -20.5])
        points = [(x, y), (x + w / 2, y + bend), (x + w, y)]
        if r.random() < .5: points = [(b, a) for a, b in points]
        if r.random() < .5: points.reverse()
        (a, b), (c, d), (e, f) = points
        fill = r.choice(["none", "none", "outline", "background"])
        out.append(f"(arc (start {a:.4f} {b:.4f}) (mid {c:.4f} {d:.4f}) (end {e:.4f} {f:.4f}) {stroke(r.choice(['', '10 20 30 1']))} (fill (type {fill})) {uid()})")
    return sheet(version, out)


def fills(version, late):
    uid, out = Ids(), []
    shapes = ["circle (center 20 20) (radius 3)", "rectangle (start 30 30) (end 40 40)", "polyline (pts (xy 1 1) (xy 5 5) (xy 9 1))", "polyline (pts (xy 1 1) (xy 5 5))",
              "bezier (pts (xy 1 1) (xy 5 5) (xy 9 1) (xy 11 11))", "arc (start 10 10) (mid 12 12) (end 14 10)"]
    if version < 20230121: shapes = [s for s in shapes if not s.startswith("bezier")]
    both = lambda color, fill: " ".join([f"(fill {fill})", stroke(color)][::1 if late else -1])
    for color in ("", "10 20 30 1", "0 0 0 0", "200 100 0 0.25"):
        for fill in ("(type none)", "(type outline)", "(type background)", "(type color) (color 1 2 3 0.5)"):
            look = both(color, fill)
            out += [f"({s} {look} {uid()})" for s in shapes]
            out.append(f'(text_box "x" (at 50 50 0) (size 10 5) {look} {FX} {uid()})')
            if version >= 20231120: out.append(f"(rule_area (polyline (pts (xy 1 1) (xy 5 5) (xy 9 1)) {look} {uid()}))")
            if version >= 20250114:
                cell = f'(table_cell "c" (exclude_from_sim no) (at 60 60 0) (size 10 5) (margins 1 1 1 1) (span 1 1) (fill {fill}) {FX} {uid()})'
                out.append(f"(table (column_count 1) (border (external yes) (header yes) {stroke('')}) (separators (rows yes) (cols yes) {stroke('')}) (column_widths 10) (row_heights 5) (cells {cell}) {uid()})")
    return sheet(version, out)


def pins(r, version):
    numbers = [r.choice(["", "0", "00"]) + str(r.randint(1, 4)) for _ in range(r.choice([4, 9, 20]))]
    each = "".join(f'(pin passive line (at {x} 0 0) (length 2.54) (name "n{x}" {FX}) (number "{n}" {FX}))' for x, n in zip(r.sample(range(100), len(numbers)), numbers))
    field = lambda name, value: f'(property "{name}" "{value}" (at 0 0 0) {FX})'
    return sheet(version, [], f'(symbol "L:A" (in_bom yes) (on_board yes) {field("Reference", "U")} {field("Value", "A")} {field("Footprint", "")} {field("Datasheet", "")} (symbol "A_1_1" {each}))')


CASES = {}
for v in FORMATS:
    CASES |= {f"arcs {v} {n}": arcs(random.Random(f"{v}/{n}"), v) for n in range(5)}
    CASES |= {f"fills {v}": fills(v, False), f"fills before strokes {v}": fills(v, True)}
    CASES |= {f"pins {v} {n}": pins(random.Random(f"{v}/{n}"), v) for n in range(5)}


def run(cli, target, text, place):
    d = Path(tempfile.mkdtemp(dir=place))
    f, out = d / "s.kicad_sch", d / "out"
    f.write_text(text)
    env = {k: v for k, v in os.environ.items() if not k.startswith("BLOOD_KICAD")} | {"BLOOD_KICAD_NO_BRIDGE": "1"}
    words = ["downgrade", "--target", target, "-o", str(out)] if target else ["upgrade", "--force"]
    code = subprocess.run([cli, "sch", *words, str(f)], cwd=d, env=env, capture_output=True, timeout=60).returncode
    result = out / f.name if target else f
    return code, result.read_text() if result.exists() else ""


def one(job):
    target, name, place = job
    a, b = (run(c, target, CASES[name], place) for c in (OURS, KICAD))
    lines = [x.replace("\t", "") for x in difflib.unified_diff(a[1].split("\n"), b[1].split("\n"), lineterm="", n=0) if not x.startswith(("---", "+++", "@@"))]
    return a == b, b[0] == 0 and b[1] != CASES[name], f"{'downgrade ' + target if target else 'upgrade'} {name}: ours {a[0]}, KiCad {b[0]} " + " ~ ".join(lines)[:400]


def main():
    with tempfile.TemporaryDirectory(prefix="shd-", dir=os.environ.get("BP_TMP")) as place:
        with cf.ThreadPoolExecutor(int(os.environ.get("SURVEY_JOBS", 6))) as pool:
            done = list(pool.map(one, [(t, n, place) for t in ("", "10.0", "9.0") for n in CASES]))
    for same, _, line in done:
        if not same or SHOW: print("same   " if same else "DIFFERS", line)
    print(f"{sum(d[0] for d in done)} same of {len(done)}; KiCad rewrote {sum(d[1] for d in done)}")
    sys.exit(not all(d[0] for d in done))


if __name__ == "__main__":
    main()
