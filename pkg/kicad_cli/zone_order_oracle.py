#!/usr/bin/env python3
"""Compare the order of zones in a saved board with KiCad 11's.

    zone_order_oracle.py OUR_CLI KICAD_CLI [BOARDS]

Every board has zones that differ in as little as one setting, on the board and in turned footprints. Both programs save it
with `pcb upgrade --force`, and the ids of the zones have to come in the same order.
"""
import os, random, re, subprocess, sys, tempfile, uuid

LAYERS = ["F.Cu", "B.Cu", "In1.Cu", "In2.Cu", "F.Mask", "F.SilkS", "User.1", "User.12"]
NETS = ["", "GND", "gnd", "N10", "N9", "/a b", "/a", "\u00b5V"]
NAMES = ["", "", "z2", "z10", "z02", "Z2", "a b", "a", "\u00e9"]


def zone(r, inside):
    pick = r.choice
    layers = sorted(r.sample(LAYERS[:4] if r.random() < .7 else LAYERS, pick([1, 1, 1, 2, 3])), key=LAYERS.index)
    x, y, n = pick([0, 1, 1.5]), pick([0, 2]), pick([5, 5, 7])
    corners = [(x, y), (x + n, y), (x + n, y + 4), (x, y + 4)] + ([(x - 1, y + 2)] if r.random() < .3 else [])
    kind = "copper" if inside else pick(["copper"] * 4 + ["rules"] * 2 + ["tear"])
    if inside and r.random() < .3:
        kind = "rules"
    if kind == "tear":
        layers = layers[:1] if layers[0].endswith(".Cu") else ["F.Cu"]
    copper = any(l.endswith(".Cu") for l in layers)
    out = ["(zone"]
    if copper and kind != "rules" and not inside:
        out.append(f'(net "{pick(NETS)}")')
    out.append("(layers " + " ".join(f'"{l}"' for l in layers) + ")" if len(layers) > 1 else f'(layer "{layers[0]}")')
    out.append(f'(uuid "{uuid.UUID(int=r.getrandbits(128), version=4)}")')
    name = pick(NAMES)
    if name:
        out.append(f'(name "{name}")')
    out.append(f'(hatch {pick(["none", "edge", "edge", "full"])} 0.5)')
    if kind != "rules" and r.random() < .3:
        out.append(f"(priority {pick([1, 2, 10])})")
    if kind == "tear":
        out.append(f'(attr (teardrop (type {pick(["padvia", "track_end"])})))')
    if kind == "rules":
        out.append("(connect_pads (clearance 0)) (min_thickness 0.25)")
        out.append("(keepout " + " ".join(f'({k} {pick(["allowed", "not_allowed"])})' for k in ["tracks", "vias", "pads", "copperpour", "footprints"]) + ")")
        out.append(f'(placement (enabled {pick(["yes", "no"])}) ({pick(["sheetname", "component_class", "group"])} "{pick(NAMES)}"))')
        out.append("(fill (thermal_gap 0.5) (thermal_bridge_width 0.5))")
    else:
        out.append(f'(connect_pads {pick(["", "yes", "no", "thru_hole_only"])} (clearance {pick([0.2, 0.3])})) (min_thickness 0.25)')
        fill = [f"(thermal_gap {pick([0.5, 0.6])}) (thermal_bridge_width {pick([0.5, 0.4])})"] if kind != "tear" else []
        if r.random() < .4:
            fill.append(f'(smoothing {pick(["chamfer", "fillet"])}) (radius {pick([1, 2])})')
        mode = pick([0, 1, 2])
        fill.append(f"(island_removal_mode {mode})" + (f" (island_area_min {pick([5, 10])})" if mode == 2 else ""))
        if r.random() < .3 and kind != "tear":
            fill.insert(0, "(mode hatch)")
            fill.append(f"(hatch_thickness 1) (hatch_gap {pick([1.5, 1.2])}) (hatch_orientation 0) (hatch_border_algorithm hatch_thickness) (hatch_min_hole_area 0.3)")
        out.append("(fill " + " ".join(fill) + ")")
    out.append("(polygon (pts " + " ".join(f"(xy {a} {b})" for a, b in corners) + ")))")
    return " ".join(out)


def board(r):
    stack = ['(0 "F.Cu" signal)', '(4 "In1.Cu" signal)', '(6 "In2.Cu" signal)', '(2 "B.Cu" signal)', '(1 "F.Mask" user)', '(3 "B.Mask" user)',
             '(5 "F.SilkS" user)', '(7 "B.SilkS" user)', '(25 "Edge.Cuts" user)', '(39 "User.1" user)', '(61 "User.12" user)']
    parts = []
    for i in range(3):
        rows = "\n".join(zone(r, True) for _ in range(12))
        parts.append(f'(footprint "a:b{i}" (layer "F.Cu") (uuid "{uuid.UUID(int=r.getrandbits(128), version=4)}") (at {20 * i} 60 {r.choice([0, 90, 30])})\n{rows})')
    return ('(kicad_pcb (version 20241229) (generator "pcbnew") (generator_version "9.0") (general (thickness 1.6)) (paper "A4")\n(layers '
            + " ".join(stack) + ")\n(setup (pad_to_mask_clearance 0))\n" + "\n".join(parts) + "\n" + "\n".join(zone(r, False) for _ in range(150)) + ")\n")


def order(cli, text, where):
    f = os.path.join(where, "b.kicad_pcb")
    open(f, "w", encoding="utf-8").write(text)
    r = subprocess.run([cli, "pcb", "upgrade", "--force", f], capture_output=True, text=True)
    if r.returncode:
        sys.exit(f"{cli}: {r.stdout}{r.stderr}")
    # A teardrop is saved without its id: its text stands for it.
    zones = re.split(r"\(zone\s", open(f, encoding="utf-8").read())[1:]
    return [m[1] if (m := re.search(r'\(uuid "([^"]+)"', z[:z.index("(polygon")])) else " ".join(z[:z.index("(filled_polygon") if "(filled_polygon" in z else None].split()).rstrip(" )") for z in zones]


def main():
    ours, kicad = sys.argv[1:3]
    count = int(sys.argv[3]) if len(sys.argv) > 3 else 20
    bad = 0
    for seed in range(count):
        text = board(random.Random(seed))
        with tempfile.TemporaryDirectory() as d:
            a, b = order(ours, text, d), order(kicad, text, d)
        if a != b or len(a) != 186:
            bad += 1
            at = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), None)
            print(f"board {seed}: {len(a)} and {len(b)} zones, the first difference is at {at}")
            if at is not None:
                for i in (a[at], b[at]):
                    print("  ", next((l for l in text.splitlines() if i in l), i))
    print(f"{count} boards, {bad} differ")
    sys.exit(bad > 0)


main()
