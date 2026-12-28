#!/usr/bin/env python3
"""Pads and vias whose stack names the front again, leaves layers out or names them in any order, as the builds between KiCad 8 and 9 wrote and read them:
`pcb upgrade` and `fp upgrade` against kicad-cli (exit code, messages and every pad and via written).

usage: early_stacks.py OURS KICAD [boards per format]
"""
import os, random, re, shutil, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor

FORMATS = ("20240922", "20240929", "20241006", "20241228", "20241229", "20250301", "20260206")
PRIMITIVES = ("(primitives (gr_circle (center 0 0) (end 1 0) (width 0.1) (fill yes)))", "(primitives (gr_line (start 0 0) (end 1 0.5) (width 0.3)))", "(primitives)")


def land(r, whole):
    """The lines of a land, all that its shape needs with `whole`."""
    shape = r.choice(("circle", "rect", "oval", "roundrect", "chamfer", "trapezoid", "custom"))
    x, y = r.choice(("1.5 1.5", "2 1", "0.8 1.7", "3 2")).split() if r.random() < 0.95 else ("0", "1")
    rows = {"shape": f"(shape {'roundrect' if shape == 'chamfer' else shape})", "size": f"(size {x} {x if shape == 'circle' else y})"}
    if shape == "trapezoid" or r.random() < 0.05: rows["rect_delta"] = "(rect_delta 0 0.3)"
    if r.random() < 0.3: rows["offset"] = r.choice(("(offset 0.2 0.1)", "(offset 0 0)", "(offset -0.1 0)"))
    if shape in ("roundrect", "chamfer"): rows["rr"] = r.choice(("(roundrect_rratio 0.1)", "(roundrect_rratio 0.4)"))
    if shape == "chamfer": rows["ch"] = r.choice(("(chamfer_ratio 0.3) (chamfer top_left bottom_right)", "(chamfer_ratio 0.15) (chamfer top_right)"))
    for name, value in (("clearance", "0.3"), ("zone_connect", r.choice("012")), ("thermal_bridge_width", "0.4"), ("thermal_bridge_angle", r.choice(("30", "45", "90"))), ("thermal_gap", "0.6")):
        if r.random() < 0.2: rows[name] = f"({name} {value})"
    if shape == "custom": rows["options"] = f"(options (clearance {r.choice(('outline', 'convexhull'))}) (anchor {r.choice(('rect', 'circle'))})) {r.choice(PRIMITIVES)}"
    if not whole:
        for name in list(rows):
            if r.random() < 0.3: del rows[name]
    return shape, rows


def layers(r):
    mode = r.choice(("front_inner_back", "custom"))
    names = ["F.Cu", "Inner", "B.Cu"] if mode == "front_inner_back" else ["F.Cu", "In1.Cu", "In2.Cu", "B.Cu"]
    if r.random() < 0.4: names = [n for n in names if r.random() < 0.7]
    if r.random() < 0.3: r.shuffle(names)
    return mode, names


def pad(r, i, bare):
    shape, rows = land(r, True)
    kind = "smd" if r.random() < 0.2 else "thru_hole"
    offset = rows.pop("offset", "")
    drill = f"(drill {'' if kind == 'smd' else '0.5'} {offset})" if offset or kind != "smd" else ""
    top = [rows.pop("shape").split()[1].strip(")")]
    mode, names = layers(r)
    stack = []
    for n in names:
        s, own = land(r, r.random() < 0.6)
        # Every other front is the pad's own again, as those builds wrote it.
        if n == "F.Cu" and r.random() < 0.4: own = {"shape": f"(shape {top[0]})", "size": rows["size"]}
        stack.append(f'(layer "{n}" {" ".join(own.values())})')
    delta = rows.pop("rect_delta", "")
    size = rows.pop("size")
    corners = " ".join(rows.pop(k) for k in ("rr", "ch") if k in rows)
    shown = rows.pop("options", "")
    net = "" if bare else '(net 1 "A") (pintype "passive")'
    more = "" if kind == "smd" else "(remove_unused_layers no)"
    return (f'(pad "{i}" {kind} {top[0]} (at {i % 20} {i // 20}) {size} {delta} {drill} (layers "*.Cu" "*.Mask") {more} {corners} {net} {" ".join(rows.values())} {shown} '
            f'(uuid "00000000-0000-4000-8000-0000000{i:05d}") (padstack (mode {mode}) {" ".join(stack)}))')


def via(r, i):
    mode, names = layers(r)
    size = lambda: r.choice(("0.6", "0.8", "1", "1.25"))
    stack = " ".join(f'(layer "{n}" {f"(size {size()})" if r.random() < 0.9 else ""})' for n in names)
    more = r.choice(("", "(remove_unused_layers yes) (keep_end_layers yes)", "(locked yes)", "(free yes)"))
    tent = r.choice(("", "(tenting front back)", "(tenting front)", "(tenting none)"))
    drop = r.choice(("", "(teardrops (best_length_ratio 0.5) (max_length 1) (best_width_ratio 1) (max_width 2) (curved_edges no) (filter_ratio 0.9) (enabled yes) (allow_two_segments yes) (prefer_zone_connections yes))"))
    return (f'(via {r.choice(("", "", "blind"))} (at {10 + 2 * (i % 40)} {100 + i // 40}) (size {size()}) (drill 0.3) (layers "F.Cu" "B.Cu") {more} {tent} '
            f'(padstack (mode {mode}) {stack}) {drop} (net 1) (uuid "00000000-0000-4000-8000-0000001{i:05d}"))')


def main():
    tools = [os.path.abspath(x) for x in sys.argv[1:3]]
    count = int(sys.argv[3]) if len(sys.argv) > 3 else 12
    top = tempfile.mkdtemp(prefix="stacks-", dir=os.environ.get("BP_TMP"))

    def one(job):
        version, seed, kind = job
        r = random.Random(f"{version}-{seed}")
        head = f'(version {version}) (generator "pcbnew") (generator_version "8.99")'
        pads = "\n".join(pad(r, i, kind == "fp") for i in range(40))
        if kind == "fp": name, text = "L.pretty/P.kicad_mod", f'(footprint "P" {head} (layer "F.Cu")\n{pads}\n)'
        else:
            vias = "\n".join(via(r, i) for i in range(40))
            name, text = "p.kicad_pcb", (f'(kicad_pcb {head} (general (thickness 1.6) (legacy_teardrops no)) (paper "A4") (layers (0 "F.Cu" signal) (4 "In1.Cu" signal) (6 "In2.Cu" signal) '
                '(2 "B.Cu" signal) (1 "F.Mask" user) (3 "B.Mask" user) (35 "F.Fab" user)) (setup (pad_to_mask_clearance 0)) (net 0 "") (net 1 "A")\n'
                f'(footprint "L:P" (layer "F.Cu") (uuid "00000000-0000-4000-8000-000000000001") (at 50 50)\n{pads})\n{vias}\n)')
        seen = []
        for k, tool in enumerate(tools):
            d = os.path.join(top, f"{version}-{seed}-{kind}-{k}")
            os.makedirs(os.path.dirname(os.path.join(d, name)))
            open(os.path.join(d, name), "w").write(text)
            p = subprocess.run([tool, *(["fp", "upgrade", "--force", "L.pretty"] if kind == "fp" else ["pcb", "upgrade", "--force", name])], cwd=d, capture_output=True, text=True, env=dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1", LC_ALL="C"))
            made = open(os.path.join(d, name)).read()
            seen.append((p.returncode, re.sub(r"\d\d:\d\d:\d\d:", "", p.stdout + "\n" + p.stderr), [" ".join(x.split()) for x in re.split(r"\n\t+(?=\((?:pad|via|embedded_fonts)\b)", made)[1:]]))
        shutil.rmtree(d); shutil.rmtree(d[:-1] + "0")
        return job, seen

    jobs = [(v, s, k) for v in FORMATS for s in range(count) for k in ("pcb", "fp")]
    bad = 0
    with ThreadPoolExecutor(8) as pool:
        for job, (mine, theirs) in pool.map(one, jobs):
            if mine == theirs: continue
            bad += 1
            rows = [z for z in zip(mine[2], theirs[2]) if z[0] != z[1]]
            print("DIFFERENT", *job, "codes", mine[0], theirs[0], "words", mine[1] == theirs[1], "rows", len(rows), "of", len(mine[2]), len(theirs[2]))
            for x, y in rows[:2]: print("  ours ", x, "\n  KiCad", y)
            if mine[1] != theirs[1]: print("  ours ", repr(mine[1][:200]), "\n  KiCad", repr(theirs[1][:200]))
    shutil.rmtree(top)
    print(f"{len(jobs) - bad} of {len(jobs)} the same")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
