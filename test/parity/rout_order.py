#!/usr/bin/env python3
"""rout_order.py CLI [COUNT [SEED]]: the order in which `pcb export odb` cuts islands and holes: made boards of one to three islands with straight
and round holes, of their own and in parts, some ending at the same height, against the rout features of KiCad 17.4."""
import os, random, re, shutil, subprocess, sys, tempfile, zipfile
from concurrent.futures import ThreadPoolExecutor

OURS = os.path.abspath(sys.argv[1])
COUNT, SEED = int((sys.argv[2:] + ["200"])[0]), int((sys.argv[3:] + ["0"])[0])
KICAD = os.environ.get("KICAD_CLI") or os.path.expanduser("~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.17.5/bin/kicad-cli")
WORK = tempfile.mkdtemp(prefix="rout-order.", dir=os.environ.get("BP_TMP"))
ENV = dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1")
STROKE = '(stroke (width 0.1) (type default))'
PEN = STROKE + ' (fill no) (layer "Edge.Cuts")'


def circle(k, x, y, r): return f"({k}_circle (center {x} {y}) (end {x + r} {y}) {PEN})"
def rect(k, a, b, c, d, r=0): return f"({k}_rect (start {a} {b}) (end {c} {d}) {f'(radius {r}) ' if r else ''}{PEN})"
def triangle(k, x, y, up): return f"({k}_poly (pts (xy {x - 1} {y + (1 if up else -1)}) (xy {x + 1} {y + 1}) (xy {x} {y + (-1 if up else 1)})) {PEN})"
def bulged(k, a, b, c, d):  # three straight sides and an arc
    line = lambda *q: f'({k}_line (start {q[0]} {q[1]}) (end {q[2]} {q[3]}) {STROKE} (layer "Edge.Cuts"))'
    return " ".join([line(a, b, c, b), line(a, d, a, b), f'({k}_arc (start {c} {b}) (mid {c + (d - b) / 2} {(b + d) / 2}) (end {c} {d}) {STROKE} (layer "Edge.Cuts"))', line(c, d, a, d)])


def made(seed):
    r = random.Random(seed)
    straight = r.random() < 0.3  # no arc at all
    def hole(k, x, y):
        kind = r.choice(("rect", "up", "down") if straight else ("circle", "circle", "rect", "up", "down", "round", "bulged"))
        if kind == "circle": return circle(k, x, y, r.choice((1, 2)))
        if kind == "bulged": return bulged(k, x - 1, y - 1, x + 1, y + 1)
        if kind in ("rect", "round"): return rect(k, x - 1, y - 1, x + 1, y + 1, 0 if kind == "rect" else 0.3)
        return triangle(k, x, y, kind == "up")
    own, parts, isles = [], [], [(80, 80, 120, 120), (130, 85, 170, 110), (60, 130, 90, 160)]
    r.shuffle(isles)
    for a, b, c, d in isles[:r.choice((1, 1, 2, 3))]:
        kind = "rect" if straight else r.choice(("rect", "rect", "circle", "round", "bulged"))
        own.append(circle("gr", (a + c) / 2, (b + d) / 2, 14) if kind == "circle" else bulged("gr", a, b, c - 15, d) if kind == "bulged" else rect("gr", a, b, c, d, 2 if kind == "round" else 0))
        spots = [((a + c) / 2 + x - 3, (b + d) / 2 + y) for x in (-5, 0, 5) for y in (-6, 0, 6)]
        r.shuffle(spots)
        for x, y in spots[:r.randint(0, 3)]: own.append(hole("gr", x, y))
        for x, y in spots[3:3 + r.randint(0, 2)]: parts.append(f'(footprint "T:F" (layer "F.Cu") (at {x} {y}) {hole("fp", 0, 0)} (pad "1" smd rect (at 9 0) (size 1 1) (layers "F.Cu")))')
    r.shuffle(own); r.shuffle(parts)
    return " ".join(parts + own)


def one(seed):
    path = f"{WORK}/{seed}.kicad_pcb"
    with open(path, "w") as f:
        f.write('(kicad_pcb (version 20261031) (generator "pcbnew") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) ' + made(seed) + ")\n")
    got = []
    for who, exe in (("K", KICAD), ("O", OURS)):
        out = f"{WORK}/{seed}{who}.zip"
        p = subprocess.run([exe, "pcb", "export", "odb", "-o", out, path], capture_output=True, env=ENV, timeout=300)
        with zipfile.ZipFile(out) as z: got.append((p.returncode, *(z.read(n).decode() for n in sorted(z.namelist()) if n.endswith("/profile") or "/rout" in n and n.endswith("/features"))))
    return seed, got


def order(text): return re.findall(r"(?m)^[LA] .*", text)


bad = 0
with ThreadPoolExecutor(int(os.environ.get("J", "6"))) as pool:
    for seed, (k, o) in pool.map(one, range(SEED, SEED + COUNT)):
        if k == o: continue
        bad += 1
        for a, b in zip(k[1:], o[1:]):
            for x, y in zip(a.splitlines(), b.splitlines()):
                if x != y: print("DIFF", seed, "| KiCad", x, "| ours", y); break
print(f"{COUNT - bad} of {COUNT} the same")
shutil.rmtree(WORK, True)
sys.exit(bad > 0)
