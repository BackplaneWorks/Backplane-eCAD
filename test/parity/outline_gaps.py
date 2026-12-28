#!/usr/bin/env python3
"""outline_gaps.py CLI [BOARD.kicad_pcb ...]: outlines whose pieces do not quite meet, in ODB++ (profile and rout layer)
and IPC-2581 (profile), against KiCad 17.4: gaps of 1 nm to 20 um in the middle and where the outline closes, between
lines, arcs and both, pieces drawn either way round, a second piece within reach, and two gaps at once."""
import itertools, math, os, re, shutil, subprocess, sys, tempfile, zipfile
from concurrent.futures import ThreadPoolExecutor

OURS = os.path.abspath(sys.argv[1])
KICAD = os.environ.get("KICAD_CLI") or os.path.expanduser("~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.17.4/bin/kicad-cli")
WORK = tempfile.mkdtemp(prefix="outline-gaps.", dir=os.environ.get("BP_TMP"))
ENV = dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1")
STROKE = '(stroke (width 0.05) (type default)) (layer "Edge.Cuts")'


def mm(p): return f"{p[0] / 1e6:.6f} {p[1] / 1e6:.6f}"
def line(a, b): return f"(gr_line (start {mm(a)}) (end {mm(b)}) {STROKE})"
def arc(a, m, b): return f"(gr_arc (start {mm(a)}) (mid {mm(m)}) (end {mm(b)}) {STROKE})"


def board(pieces):
    return ('(kicad_pcb (version 20241229) (generator "x") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) '
            '(2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) (net 0 "") ' + " ".join(pieces) + ")\n")


def cases():
    m = 1000000
    a, b, c, d = (100 * m, 100 * m), (120 * m, 100 * m), (120 * m, 110 * m), (100 * m, 110 * m)
    for gap, where, bent, turned in itertools.product((1, 900, 2500, 9999, 10000, 10001, 20000), ("middle", "close", "both"), (False, True), (False, True)):
        b2 = (b[0], b[1] + gap) if where != "close" else b
        a2 = (a[0] + gap, a[1]) if where != "middle" else a
        side = [b2, (122 * m, 105 * m), c]
        if turned: side.reverse()
        right = arc(*side) if bent else line(side[0], side[2])
        yield f"{where} {gap} {'arc' if bent else 'line'}{' turned' if turned else ''}", [line(a, b), right, line(c, d), line(d, a2)]
    # Two ends in reach: the nearer one goes on.
    for near, far in ((2000, 6000), (6000, 2000)):
        yield f"two in reach {near} {far}", [line(a, b), line((b[0] + far, b[1]), (130 * m, 105 * m)), line((b[0] + near, b[1]), c), line(c, d), line(d, a)]
    # An arc that rises a little above the edge it runs into: the contour begins inside it.
    for deg, flip, other in itertools.product((0.05, 1.1, 2, 3, 6), (False, True), (False, True)):
        r, up = 6350000, math.radians(deg)
        top = (110 * m, 100 * m)
        o = (top[0] - r * math.sin(up), top[1] + r * math.cos(up))
        s, q = (o[0] - r, o[1]), (o[0] - r * math.sqrt(0.5), o[1] - r * math.sqrt(0.5))
        way = lambda p: tuple(round(v) for v in (220 * m - p[0] if flip else p[0], 210 * m - p[1] if other else p[1]))
        ends = [top, (130 * m, 100 * m), (130 * m, 120 * m), (s[0], 120 * m), s]
        yield f"arc above {deg} {flip} {other}", [arc(way(s), way(q), way(top))] + [line(way(x), way(y)) for x, y in zip(ends, ends[1:])]
    # The outline closes on an arc that stops short.
    for gap, turned in itertools.product((1, 2500, 9999, 10000, 10001), (False, True)):
        side = [b, (122 * m, 105 * m), (c[0] - gap, c[1])]
        yield f"last arc {gap}{' turned' if turned else ''}", [line(c, d), line(d, a), line(a, b), arc(*(side[::-1] if turned else side))]
    yield "diagonal", [line(a, b), line((b[0] + 8000, b[1] + 8000), c), line(c, d), line(d, a)]
    yield "tiny piece", [line(a, b), line(b, (b[0] + 5000, b[1])), line((b[0] + 5000, b[1]), c), line(c, d), line(d, a)]


def said(p, out):
    """What a run said, without the time and our own notes on a machine that has no 3D models."""
    text = re.sub(r"(?m)^\d\d:\d\d:\d\d: ", "", (p.stdout + p.stderr).replace(out, ""))
    return p.returncode, sorted(x for x in text.splitlines() if "3D models were not read" not in x)


def exports(exe, path, out):
    os.makedirs(out)
    got = {}
    p = subprocess.run([exe, "pcb", "export", "odb", "-o", f"{out}/o.zip", path], env=ENV, capture_output=True, text=True, timeout=300)
    got["odb says"] = said(p, out)
    if os.path.exists(f"{out}/o.zip"):
        with zipfile.ZipFile(f"{out}/o.zip") as z:
            for n in z.namelist():
                if n.endswith(("steps/pcb/profile", "layers/rout/features")): got[n.rsplit("pcb/", 1)[1]] = z.read(n).decode()
    p = subprocess.run([exe, "pcb", "export", "ipc2581", "-o", f"{out}/i.xml", path], env=ENV, capture_output=True, text=True, timeout=300)
    got["ipc says"] = said(p, out)
    if os.path.exists(f"{out}/i.xml"):
        text = open(f"{out}/i.xml", errors="replace").read()
        got["ipc profile"] = "".join(re.findall(r"<Profile>.*?</Profile>|sectionKey=\"\w*\"", text, re.S))
    shutil.rmtree(out)
    return got


def one(job):
    i, (name, path) = job
    k, o = (exports(exe, path, f"{WORK}/{who}{i}") for who, exe in (("K", KICAD), ("O", OURS)))
    odd = []
    for what in sorted(k.keys() | o.keys()):
        if k.get(what) != o.get(what):
            rows = [str(x.get(what, "")).splitlines() for x in (k, o)]
            odd.append((what, next(((a, b) for a, b in zip(*rows) if a != b), f"{len(rows[0])} and {len(rows[1])} lines")))
    return name, odd


jobs = []
if sys.argv[2:]:
    jobs = [(os.path.basename(p), os.path.abspath(p)) for p in sys.argv[2:]]
else:
    for i, (name, pieces) in enumerate(cases()):
        path = f"{WORK}/case{i}.kicad_pcb"
        with open(path, "w") as f: f.write(board(pieces))
        jobs.append((name, path))
bad = 0
with ThreadPoolExecutor(int(os.environ.get("J", "6"))) as pool:
    for name, odd in pool.map(one, enumerate(jobs)):
        bad += bool(odd)
        for what, first in odd: print("DIFF", name, "|", what, "|", str(first)[:300])
print(f"{len(jobs) - bad} of {len(jobs)} the same")
shutil.rmtree(WORK, True)
sys.exit(bad > 0)
