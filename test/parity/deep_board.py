#!/usr/bin/env python3
"""`pcb drc` and zone fills of boards with 4, 32, 34, 48 and 64 copper layers, against KiCad, and what every other board command does with them.

usage: deep_board.py CLI [--keep DIR]    KICAD_CLI as in the other tests

Each board has a short, a gap that is too small, a missing connection and a zone on an inner layer near the top, in the middle
and on the last one. Up to 32 layers, the most KiCad has, ours must report what KiCad reports and fill what it fills.
A board with more it must refuse: with exit code 2, a reason that names the layer, and no file written. Exits 1 on any difference.
"""
import json, os, re, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

KICAD = os.environ.get("KICAD_CLI", "kicad-cli")
DEPTHS = (4, 32, 34, 48, 64)
REST = ["export gerbers -o out/", "export drill -o out/", "export svg --mode-multi -l F.Cu -o out/", "export pdf -l F.Cu -o out.pdf", "export dxf -l F.Cu -o out/", "export step -o out.step",
        "export stats -o out.rpt", "export gencad -o out.cad", "export odb -o out.zip", "export ipc2581 -o out.xml", "export ipcd356 -o out.d356", "export hyperlynx -o out.hyp",
        "export specctra -o out.dsn", "export idf -o out.emn", "export pos -o out.pos", "export vrml -o out.wrl", "render -o out.png", "upgrade --force"]


def board(copper):
    """A board whose inner layers number `copper` less two, with the same faults on up to three of them."""
    count = iter(range(1, 1000))
    uid = lambda: f'(uuid "00000000-0000-4000-8000-{next(count):012d}")'
    layers = '(0 "F.Cu" signal) ' + " ".join(f'({2 * i + 2} "In{i}.Cu" signal)' for i in range(1, copper - 1)) + ' (2 "B.Cu" signal) (1 "F.Mask" user) (3 "B.Mask" user) (5 "F.SilkS" user) (25 "Edge.Cuts" user)'
    out = [f'(kicad_pcb (version 20241229) (generator "pcbnew") (generator_version "9.0") (general (thickness 1.6)) (paper "A4") (layers {layers}) (setup (pad_to_mask_clearance 0)) (net 0 "") (net 1 "A") (net 2 "B")',
           f'(gr_rect (start 0 0) (end 90 90) (stroke (width 0.1) (type solid)) (fill no) (layer "Edge.Cuts") {uid()})']
    track = lambda a, b, layer, net: f'(segment (start {a[0]} {a[1]}) (end {b[0]} {b[1]}) (width 0.2) (layer "{layer}") (net {1 + "AB".index(net)}) {uid()})'
    via = lambda at, net: f'(via (at {at[0]} {at[1]}) (size 0.8) (drill 0.4) (layers "F.Cu" "B.Cu") (net {1 + "AB".index(net)}) {uid()})'
    for k, n in enumerate(sorted({1, copper // 2, copper - 2})):
        layer, y = f"In{n}.Cu", 5 + 25 * k
        out += [track((10, y), (20, y), layer, "A"), track((15, y), (15, y + 3), layer, "B"),                     # a short
                track((30, y), (40, y), layer, "A"), track((30, y + 0.25), (40, y + 0.25), layer, "B"),           # 0.05 mm apart
                via((50, y), "A"), via((60, y), "A"), track((50, y), (58, y), layer, "A"),                        # not connected
                f'(zone (net 1) (net_name "A") (layer "{layer}") {uid()} (hatch edge 0.5) (connect_pads (clearance 0.3)) (min_thickness 0.25) (fill yes (thermal_gap 0.5) (thermal_bridge_width 0.5)) (polygon (pts (xy 5 {y + 5}) (xy 85 {y + 5}) (xy 85 {y + 15}) (xy 5 {y + 15}))))',
                via((70, y + 10), "B"), via((75, y + 10), "A")]
    return "\n".join(out) + "\n)\n"


def run(cli, args, place):
    env = {**os.environ, "BLOOD_KICAD_NO_BRIDGE": "1"}
    if cli != KICAD: env.pop("LD_LIBRARY_PATH", None)
    r = subprocess.run([cli, "pcb", *args], capture_output=True, text=True, errors="backslashreplace", cwd=place, env=env, timeout=110)
    return r.returncode, r.stdout + r.stderr


def told(path):
    """The findings of a report, each with its items and where they are, and how many connections are missing."""
    report = json.loads(path.read_text())
    plain = lambda v: (v["type"], v["severity"], re.sub(r"\s+", " ", v["description"]), tuple(sorted((i["description"], round(i["pos"]["x"], 3), round(i["pos"]["y"], 3)) for i in v["items"])))
    return sorted(plain(v) for v in report["violations"]), sorted(plain(v) for v in report["unconnected_items"])


def fills(path):
    """The layer, point count and area in mm² of every filled outline."""
    out = []
    for layer, body in re.findall(r'\(filled_polygon\s*\(layer "([^"]+)"\)(.*?)\n\t\t\)', path.read_text(), re.S):
        p = [(float(x), float(y)) for x, y in re.findall(r"\(xy (\S+) ([^)\s]+)\)", body)]
        out.append((layer, round(abs(sum(a[0] * b[1] - b[0] * a[1] for a, b in zip(p, p[1:] + p[:1]))) / 2, 2)))
    return sorted(out)


def drc(cli, copper, refill, top):
    place = top / f"{'k' if cli == KICAD else 'o'}{copper}{'r' if refill else ''}"
    place.mkdir()
    (place / "b.kicad_pcb").write_text(board(copper))
    code, said = run(cli, ["drc", "--severity-all", "--format", "json", *(["--refill-zones", "--save-board"] if refill else []), "-o", "r.json", "b.kicad_pcb"], place)
    done = (place / "r.json").exists()
    return code, said, told(place / "r.json") if done else None, fills(place / "b.kicad_pcb") if done else None, (place / "b.kicad_pcb").read_text() == board(copper)


def rest(cli, copper, command, top):
    """What is wrong with a command on a board KiCad can have, or with the refusal of a deeper one; "" when nothing is."""
    place = Path(tempfile.mkdtemp(dir=top))
    (place / "b.kicad_pcb").write_text(board(copper))
    code, said = run(cli, command.split() + ["b.kicad_pcb"], place)
    if copper <= 32: return "" if code == 0 else f"exit {code}: {said.strip()[-200:]}"
    if not refused(code, said): return f"not refused, exit {code}: {said.strip()[-200:]}"
    left = [p.name for p in place.rglob("*") if p.is_file() and p.name != "b.kicad_pcb"]  # an empty output folder is made before the board is read
    return f"refused, but wrote {left}" if left else "" if (place / "b.kicad_pcb").read_text() == board(copper) else "refused, but changed the board"


def refused(code, said): return code == 2 and "copper layer In31.Cu" in said


def main():
    args = sys.argv[1:]
    keep = Path(args.pop(args.index("--keep") + 1)) if "--keep" in args else None
    if keep: args.remove("--keep")
    cli = str(Path(args[0]).resolve())
    bad = same = held = 0
    with tempfile.TemporaryDirectory() as tmp, ThreadPoolExecutor(4) as pool:
        top = keep or Path(tmp)
        top.mkdir(parents=True, exist_ok=True)
        jobs = [(n, r, pool.submit(drc, KICAD, n, r, top), pool.submit(drc, cli, n, r, top)) for n in DEPTHS for r in (False, True)]
        for n, r, k, o in jobs:
            k, o, name = k.result(), o.result(), f"{n} layers{', refilled' if r else ''}"
            if k[2] is None or len(k[2][0]) < 6 or not k[2][1] or (r and len(k[3]) < min(3, n - 2)): sys.exit(f"{name}: KiCad found too little: {k}")
            if n > 32:
                if refused(o[0], o[1]) and o[2] is None and o[4]: held += 1
                else: bad += 1; print(f"{name}: not refused, exit {o[0]} {o[1].strip()[-200:]}")
            elif (o[0], o[2], o[3]) == (k[0], k[2], k[3]): same += 1
            else:
                bad += 1
                print(f"{name}: exit {o[0]} for {k[0]} {o[1].strip()[-200:]}")
                if o[2]:
                    for what, a, b in (("finding", k[2][0], o[2][0]), ("missing connection", k[2][1], o[2][1]), ("fill", k[3], o[3])):
                        for x in a:
                            if x not in b: print(f"  only KiCad: {what} {x}")
                        for x in b:
                            if x not in a: print(f"  only ours: {what} {x}")
        for (n, c), j in [((n, c), pool.submit(rest, cli, n, c, top)) for n in (32, 34) for c in REST]:
            if j.result(): bad += 1; print(f"{n} layers, pcb {c}: {j.result()}")
    print(f"{same} of {len(jobs)} checks as in KiCad, {held} refused, {2 * len(REST)} other commands tried, {bad} wrong")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
