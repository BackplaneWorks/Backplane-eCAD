#!/usr/bin/env python3
"""The order of groups and tuning patterns, which go by the layers of what they hold, against kicad-cli: `pcb upgrade`
and `pcb downgrade` to 10.0 and 9.0; exit code and the rows of both kinds.

usage: group_order.py OURS KICAD [SEED]
"""
import os, random, re, subprocess, sys, tempfile

ROW = re.compile(r"^\t\((group|generated)\b.*?^\t\)", re.M | re.S)


def uid(n): return f"00000000-0000-4000-8000-{n:012d}"


def board(rng):
    rows, ids = [], []
    order = list(range(1, 90)); rng.shuffle(order)
    own = lambda: ids.append(uid(order.pop())) or f'(uuid "{ids[-1]}")'
    copper, others = ("F.Cu", "In1.Cu", "In2.Cu", "B.Cu"), ("F.SilkS", "B.SilkS", "Dwgs.User", "Edge.Cuts", "User.1", "F.Mask")
    mask = lambda layer: f'(layers "{layer}" "{layer[0]}.Mask")' if layer in ("F.Cu", "B.Cu") and rng.random() < 0.3 else f'(layer "{layer}")'
    tracks = []
    # Two and two on one layer, for the patterns: KiCad takes the layer of either member where they differ.
    pairs = [rng.choice(copper) for _ in range(4)]
    for i in range(14):
        rows.append(f'(segment (start {i} 0) (end {i} 5) (width 0.2) {mask(pairs[i // 2] if i < 8 else rng.choice(copper))} (net "A") {own()})'); tracks.append(ids[-1])
    for i in range(8):
        kind, ends = rng.choice((("", '"F.Cu" "B.Cu"'), ("", '"F.Cu" "B.Cu"'), ("blind", '"F.Cu" "In1.Cu"'), ("blind", '"In2.Cu" "B.Cu"'), ("buried", '"In1.Cu" "In2.Cu"'), ("micro", '"F.Cu" "In1.Cu"')))
        tent = rng.choice(("", "", "(tenting (front no) (back no))", "(tenting (front yes) (back no))", "(tenting (front none) (back yes))"))
        rows.append(f'(via {kind} (at {i} 9) (size 0.6) (drill 0.3) (layers {ends}) {tent} (net "A") {own()})')
    for i in range(10):
        rows.append(f'(gr_line (start {i} 20) (end {i} 25) (stroke (width 0.2) (type solid)) {mask(rng.choice(copper + others))} {own()})')
    for i, side in enumerate("FBF"):
        rows.append(f'(footprint "L:P" (layer "{side}.Cu") {own()} (at {i * 9} 40) (fp_line (start 0 0) (end 1 0) (stroke (width 0.1) (type solid)) (layer "{side}.SilkS") (uuid "{uid(200 + i)}")) (embedded_fonts no))')
    for i, layers in enumerate(('(layer "F.Cu")', '(layers "F.Cu" "In1.Cu")', '(layers "B.Cu" "F.Cu")')):
        rows.append(f'(zone (net "A") {layers} {own()} (hatch edge 0.5) (connect_pads (clearance 0.5)) (min_thickness 0.25) (fill (thermal_gap 0.5) (thermal_bridge_width 0.5)) (polygon (pts (xy {i} 60) (xy {i + 5} 60) (xy {i} 65))))')
    free = [x for x in ids if x not in tracks[:9]]; rng.shuffle(free)
    groups = []
    for i in range(12):
        held = [free.pop() for _ in range(min(len(free), rng.randrange(1, 4)))]
        if groups and rng.random() < 0.3: held.append(groups.pop())
        if len(held) < 1: break
        rows.append(f'(group "g{i}" {own()} (members {" ".join(chr(34) + h + chr(34) for h in held)}))'); groups.append(ids[-1])
    for i in range(4):
        held = [tracks[2 * i], tracks[2 * i + 1]]
        rows.append(f'(generated {own()} (type tuning_pattern) (name "T") (layer "{rng.choice(copper)}") (base_line (pts (xy 0 0) (xy 9 0))) (corner_radius_percent 80) (end (xy 9 0)) (initial_side "right") (is_time_domain no) (last_diff_pair_gap 0.18) (last_netname "A") (last_status "tuned") (last_track_width 0.2) (last_tuning_length 7) (max_amplitude 1) (min_amplitude 0.2) (min_spacing 0.6) (origin (xy 0 0)) (override_custom_rules no) (rounded yes) (single_sided no) (target_length 50) (target_length_max 50.1) (target_length_min 49.9) (target_skew 0) (target_skew_max 0.1) (target_skew_min -0.1) (tuning_mode "single") (members "{held[0]}" "{held[1]}"))')
    tent = rng.choice(("(tenting (front yes) (back yes))", "(tenting (front no) (back yes))", ""))
    names = "".join(f'({n} "{name}" {"signal" if name.endswith(".Cu") else "user"}) ' for n, name in ((0, "F.Cu"), (4, "In1.Cu"), (6, "In2.Cu"), (2, "B.Cu"), (1, "F.Mask"), (3, "B.Mask"), (5, "F.SilkS"), (7, "B.SilkS"), (17, "Dwgs.User"), (25, "Edge.Cuts"), (39, "User.1")))
    return f'(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6) (legacy_teardrops no)) (paper "A4") (layers {names}) (setup (pad_to_mask_clearance 0) {tent})\n' + "\n".join(rows) + "\n(embedded_fonts no))"


def main():
    tools, seed = [os.path.abspath(x) for x in sys.argv[1:3]], int((sys.argv + ["1"])[3])
    env = dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1", LC_ALL="C")
    same = total = 0
    with tempfile.TemporaryDirectory(dir=os.environ.get("BP_TMP")) as top:
        for i in range(20):
            text = board(random.Random(seed * 100 + i))
            for what in ("up", "10.0", "9.0"):
                seen = []
                for k, tool in enumerate(tools):
                    d = os.path.join(top, f"{i}-{what}-{k}")
                    os.makedirs(d)
                    name = os.path.join(d, "b.kicad_pcb")
                    out = name if what == "up" else os.path.join(d, "o.kicad_pcb")
                    with open(name, "w") as f: f.write(text)
                    args = ["upgrade", "--force", name] if what == "up" else ["downgrade", "--force", "--target", what, "-o", out, name]
                    r = subprocess.run([tool, "pcb", *args], capture_output=True, text=True, env=env, timeout=60)
                    rows = [m[0] for m in ROW.finditer(open(out).read())] if os.path.exists(out) else [r.stderr]
                    seen.append((r.returncode, rows))
                total += 1
                if seen[0] == seen[1]: same += 1; continue
                if len(seen[0][1]) == len(seen[1][1]) and sorted(seen[0][1]) == sorted(seen[1][1]): why = "order"
                else: why = f"rows, {len(seen[0][1])} and {len(seen[1][1])}"
                j = next((j for j, (x, y) in enumerate(zip(seen[0][1], seen[1][1])) if x != y), 0)
                print(f"DIFFERENT board {i} {what}: codes {seen[0][0]} {seen[1][0]}, {why}, from {j}\n  ours  {' '.join(seen[0][1][j].split())[:300]}\n  KiCad {' '.join(seen[1][1][j].split())[:300]}")
    print(f"{same} of {total} the same")
    return same != total


if __name__ == "__main__":
    sys.exit(main())
