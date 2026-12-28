#!/usr/bin/env python3
"""`sch downgrade` to 9.0 draws rounded rectangles as polygons: 300 on a sheet and 300 in a symbol, against kicad-cli.

Their radii are odd numbers of units, so that many points fall on half a unit and the last bit of a sine decides.
usage: round_rects.py OURS KICAD [SHEETS] [SEED]
"""
import os, random, re, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

OURS, KICAD = map(os.path.abspath, sys.argv[1:3])
SHEETS = int(sys.argv[3]) if len(sys.argv) > 3 else 6
SEED = int(sys.argv[4]) if len(sys.argv) > 4 else 1
ENV = dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1")
ENV.setdefault("KICAD_STOCK_DATA_HOME", str(Path(KICAD).parent.parent / "share/kicad"))


def rectangle(rnd, i, on_sheet):
    away = 100 if on_sheet else 0
    x0, y0 = (rnd.randint(-99999, 99999) / 1e4 + away for _ in "xy")
    r = rnd.randint(300, 9000) * 2 + 1
    x1, y1 = x0 + (2 * r + rnd.choice([1, 2, 777, 20000])) / 1e4, y0 + (2 * r + rnd.choice([0, 1, 2, 777, 20000])) / 1e4
    if rnd.random() < 0.5: x0, x1 = x1, x0
    if rnd.random() < 0.5: y0, y1 = y1, y0
    own = f' (uuid "00000000-0000-4000-8000-{i:012d}")' if on_sheet else ""
    return f"(rectangle (start {x0:.4f} {y0:.4f}) (end {x1:.4f} {y1:.4f}) (radius {r / 1e4:.4f}) (stroke (width 0) (type default)) (fill (type none)){own})"


def outlines(cli, sheet, folder):
    r = subprocess.run([cli, "sch", "downgrade", "--force", "--target", "9.0", "-o", folder, sheet], env=ENV, capture_output=True, text=True, timeout=120)
    made = Path(folder) / "a.kicad_sch"
    if not made.exists(): sys.exit(f"{cli}: no file: {r.stdout}{r.stderr}")
    return [" ".join(p.split()) for p in re.findall(r"\(pts\s(.*?)\n\t+\)\n", made.read_text(), re.S)]


def one(seed):
    rnd = random.Random(seed)
    inside, outside = ("\n".join(rectangle(rnd, i, on) for i in range(300)) for on in (False, True))
    with tempfile.TemporaryDirectory() as t:
        sheet = Path(t) / "a.kicad_sch"
        sheet.write_text(f"""(kicad_sch (version 20261130) (generator "eeschema") (generator_version "10.99") (uuid "10000000-0000-4000-8000-000000000000") (paper "A3")
 (lib_symbols (symbol "L:A" (exclude_from_sim no) (in_bom yes) (on_board yes) (property "Reference" "U" (at 0 0 0)) (property "Value" "A" (at 0 0 0)) (symbol "A_0_1" {inside})))
 {outside})""")
        k, o = (outlines(c, sheet, f"{t}/{n}") for n, c in (("k", KICAD), ("o", OURS)))
    return len(k), len(o), sum(a != b for a, b in zip(k, o))


with ThreadPoolExecutor(4) as pool: rows = list(pool.map(one, range(SEED, SEED + SHEETS)))
total, bad = sum(r[0] for r in rows), sum(r[2] + abs(r[0] - r[1]) for r in rows)
print(f"{total - bad} of {total} outlines the same")
sys.exit(bad > 0 or total != 600 * SHEETS)
