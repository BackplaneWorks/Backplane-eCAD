#!/usr/bin/env python3
"""Tables and text boxes turned by any angle, on a board and in turned footprints on both sides, their cells given as boxes or by four points, with and without joined cells:
`pcb upgrade` and `pcb downgrade` against kicad-cli (exit code, messages and every table and box written).

usage: turned_tables.py OURS KICAD [boards per format]
"""
import math, os, random, re, shutil, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor

FORMATS = ("20241229", "20250901", "20260206", "20260616", "20260901")
ANGLES = (0, 30, 45, 90, 120, 180, 270, -30, -45, -90, -135, -180, 0.5, 359.5, 17.123)


def table(r, uid, layer):
    cols, rows = r.randint(1, 3), r.randint(1, 3)
    wide, high = [r.choice((5, 7.5, 10.123457)) for _ in range(cols)], [r.choice((2, 3.5, 4.000001)) for _ in range(rows)]
    x0, y0, angle, form = r.uniform(20, 200), r.uniform(20, 150), r.choice(ANGLES), r.choice(("box", "box", "points"))
    c, s = math.cos(math.radians(angle)), math.sin(math.radians(angle))
    cells, joined = [], r.random() < 0.3 and cols > 1
    for j in range(rows):
        for i in range(cols):
            x, y = x0 + sum(wide[:i]), y0 + sum(high[:j])
            span = "2 1" if joined and i == 0 else "0 0" if joined and i == 1 else "1 1"
            w, h = wide[i] + (wide[1] if span == "2 1" else 0), high[j]
            if form == "box": place = f"(start {x:.6f} {y:.6f}) (end {x + w:.6f} {y + h:.6f})"
            else: place = "(pts " + " ".join(f"(xy {x0 + (a - x0) * c + (b - y0) * s:.6f} {y0 - (a - x0) * s + (b - y0) * c:.6f})" for a, b in ((x, y), (x + w, y), (x + w, y + h), (x, y + h))) + ")"
            turn = f"(angle {angle})" if angle or r.random() < 0.1 else ""
            margins = "(margins 0.5 0.6 0.7 0.8)" if r.random() < 0.9 else ""
            justify = r.choice(("", "(justify left)", "(justify right top)", "(justify left bottom)"))
            cells.append(f'(table_cell "{r.choice(("A", "Two words", "", "x"))}" {place} {margins} (span {span}) {turn} (layer "{layer}") (uuid "{uid()}") (effects (font (size 1 1) (thickness 0.15)) {justify}))')
    return (f'(table (column_count {cols}) (uuid "{uid()}") (layer "{layer}") (border (external yes) (header {r.choice(("yes", "no"))}) (stroke (width 0.05) (type solid))) '
            f'(separators (rows yes) (cols {r.choice(("yes", "no"))}) (stroke (width 0.05) (type solid))) (column_widths {" ".join(map(str, wide))}) (row_heights {" ".join(map(str, high))}) (cells {" ".join(cells)}))')


def box(r, uid, layer, kind):
    x, y, w, h, angle = r.uniform(20, 200), r.uniform(20, 150), r.choice((5, 7.123457)), r.choice((3, 4.000001)), r.choice(ANGLES)
    c, s = math.cos(math.radians(angle)), math.sin(math.radians(angle))
    if r.random() < 0.6: place = f"(start {x:.6f} {y:.6f}) (end {x + w:.6f} {y + h:.6f})"
    else: place = "(pts " + " ".join(f"(xy {x + a * c + b * s:.6f} {y - a * s + b * c:.6f})" for a, b in ((0, 0), (w, 0), (w, h), (0, h))) + ")"
    margins = "(margins 0.5 0.6 0.7 0.8)" if r.random() < 0.6 else ""
    size = r.choice(("1 1", "1.27 1.27", "0.8 1.1"))
    return (f'({kind} "Box" {place} {margins} (angle {angle}) (layer "{layer}") (uuid "{uid()}") (effects (font (size {size}) (thickness 0.15))) '
            f'(border {r.choice(("yes", "no"))}) (stroke (width {r.choice(("0.1", "0", "0.123457", "-0.000001"))}) (type solid)))')


def main():
    tools = [os.path.abspath(x) for x in sys.argv[1:3]]
    count = int(sys.argv[3]) if len(sys.argv) > 3 else 6
    top = tempfile.mkdtemp(prefix="tables-", dir=os.environ.get("BP_TMP"))
    ways = {"up": ["upgrade", "--force", "p.kicad_pcb"], "down10": ["downgrade", "--force", "--target", "10.0", "-o", "o.kicad_pcb", "p.kicad_pcb"], "down9": ["downgrade", "--force", "--target", "9.0", "-o", "o.kicad_pcb", "p.kicad_pcb"]}

    def one(job):
        version, seed, way = job
        r, n = random.Random(f"{version}-{seed}"), [0]
        def uid(): n[0] += 1; return f"00000000-0000-4000-8000-{n[0]:012d}"
        rows = [table(r, uid, r.choice(("F.SilkS", "B.SilkS", "Cmts.User"))) for _ in range(6)] + [box(r, uid, "F.SilkS", "gr_text_box") for _ in range(6)]
        for i in range(4):
            side = r.choice("FB")
            rows.append(f'(footprint "L:P" (layer "{side}.Cu") (uuid "{uid()}") (at {30 + 40 * i} 60 {r.choice(ANGLES)})\n{table(r, uid, side + ".SilkS")}\n{box(r, uid, side + ".SilkS", "fp_text_box")})')
        text = (f'(kicad_pcb (version {version}) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6) (legacy_teardrops no)) (paper "A3") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) '
                '(5 "F.SilkS" user) (7 "B.SilkS" user) (19 "Cmts.User" user)) (setup (pad_to_mask_clearance 0)) (net 0 "")\n' + "\n".join(rows) + "\n)")
        seen = []
        for k, tool in enumerate(tools):
            d = os.path.join(top, f"{version}-{seed}-{way}-{k}")
            os.makedirs(d)
            open(d + "/p.kicad_pcb", "w").write(text)
            p = subprocess.run([tool, "pcb", *ways[way]], cwd=d, capture_output=True, text=True, env=dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1", LC_ALL="C"))
            out = d + ("/p.kicad_pcb" if way == "up" else "/o.kicad_pcb")
            made = open(out).read() if os.path.exists(out) else ""
            seen.append((p.returncode, re.sub(r"\d\d:\d\d:\d\d:", "", p.stdout + "\n" + p.stderr).replace(d, "DIR"), [re.sub(r'"(?!0{8})[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}"', "ID", " ".join(x.split())) for x in re.split(r"\n\t+(?=\((?:table|table_cell|gr_text_box|fp_text_box|footprint|embedded_fonts)\b)", made)[1:]]))
            shutil.rmtree(d)
        return job, seen

    jobs = [(v, s, w) for v in FORMATS for s in range(count) for w in ways]
    bad = 0
    with ThreadPoolExecutor(8) as pool:
        for job, (mine, theirs) in pool.map(one, jobs):
            if mine == theirs: continue
            bad += 1
            rows = [z for z in zip(mine[2], theirs[2]) if z[0] != z[1]]
            print("DIFFERENT", *job, "codes", mine[0], theirs[0], "words", mine[1] == theirs[1], "rows", len(rows), "of", len(mine[2]), len(theirs[2]))
            for x, y in rows[:int(os.environ.get("SHOWN", 2))]: print("  ours ", x, "\n  KiCad", y)
            if mine[1] != theirs[1]: print("  ours ", repr(mine[1][:300]), "\n  KiCad", repr(theirs[1][:300]))
    shutil.rmtree(top)
    print(f"{len(jobs) - bad} of {len(jobs)} the same")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
