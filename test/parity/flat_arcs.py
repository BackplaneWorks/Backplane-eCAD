#!/usr/bin/env python3
"""Arcs that are nearly or wholly straight, and lengths of tuning patterns, against kicad-cli: `pcb upgrade`,
`pcb downgrade` to 10.0 and 9.0 and `fp upgrade`; exit code and the whole file, but for ids that are made up.

usage: flat_arcs.py OURS KICAD [SEED]
"""
import difflib, os, random, re, subprocess, sys, tempfile

NET = '(net "A")'


def mm(v):
    s = f"{'-' if v < 0 else ''}{abs(v) // 10**6}.{abs(v) % 10**6:06d}".rstrip("0").rstrip(".")
    return "0" if s == "-0" else s


def arcs(rng, count):
    """Three points each: in a row, on each other, closed, off the line by a few nanometres, or a plain arc."""
    for i in range(count):
        ax, ay = (rng.randrange(-90_000_000, 90_000_000) for _ in "xy")
        size = rng.choice((3, 40, 1000, 300_000, 2_000_000, 40_000_000))
        dx, dy = (2 * rng.randrange(-size, size + 1) for _ in "xy")
        if rng.random() < 0.3: dy = 0
        mx, my, kind = dx // 2, dy // 2, i % 6
        if kind == 1: mx, my = 0, 0
        if kind == 2: mx, my = dx, dy
        if kind == 3: dx, dy = 0, 0
        if kind == 4: my += rng.choice((-1, 1)) * rng.choice((1, 2, 5, 20, 100, 1000))
        if kind == 5: mx, my = mx - dy // 3, my + dx // 3
        if (dx, dy) == (0, 0) == (mx, my): continue
        yield " ".join(f"({n} {mm(x)} {mm(y)})" for n, x, y in (("start", ax, ay), ("mid", ax + mx, ay + my), ("end", ax + dx, ay + dy)))


def uid(n): return f'(uuid "00000000-0000-4000-8000-{n:012d}")'


def board(rng, version):
    net = NET if version >= "20260101" else "(net 1)"
    rows, n = [], 1
    for a in arcs(rng, 60):
        # The first ones are members of the patterns below, which go by their layers.
        rows.append(f'(arc {a} (width 0.2) (layer "{rng.choice(("F.Cu", "B.Cu")) if n > 10 else "F.Cu"}") {net} {uid(n)})'); n += 1
    for a in arcs(rng, 40):
        rows.append(f'(gr_arc {a} (stroke (width 0.2) (type solid)) (layer "F.Fab") {uid(n)})'); n += 1
    inside = []
    for a in arcs(rng, 30):
        inside.append(f'(fp_arc {a} (stroke (width 0.2) (type solid)) (layer "F.Fab") {uid(n)})'); n += 1
    if version >= "20260101":
        for k, length in enumerate(("1.1e-05", "4e-06", "-4.8e-05", "0.00015", "-0.069129", "4.9e-05", "5e-05", "49.636534", "0", "0.01235")):
            rows.append(f'(generated {uid(n)} (type tuning_pattern) (name "T") (layer "F.Cu") (base_line (pts (xy 0 0) (xy 9 0))) (corner_radius_percent 80) (end (xy 9 0)) (initial_side "right") (is_time_domain no) (last_diff_pair_gap 0.18) (last_netname "A") (last_status "tuned") (last_track_width 0.2) (last_tuning_length {length}) (max_amplitude 1) (min_amplitude 0.2) (min_spacing 0.6) (origin (xy 0 0)) (override_custom_rules no) (rounded yes) (single_sided no) {"" if k % 2 else "(target_delay 9) (target_delay_max 9.5) (target_delay_min 8)"} (target_length 50) (target_length_max 50.1) (target_length_min 49.9) (target_skew 0) (target_skew_max 0.1) (target_skew_min -0.1) (tuning_mode "single") (members "{uid(k + 1)[7:-2]}"))')
            n += 1
    nets = "" if version >= "20260101" else '(net 0 "") (net 1 "A")'
    body = "\n".join(inside)
    head = f'(version {version}) (generator "pcbnew") (generator_version "9.0")'
    return (f'(kicad_pcb {head} (general (thickness 1.6) (legacy_teardrops no)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (35 "F.Fab" user)) (setup (pad_to_mask_clearance 0)) {nets}\n'
            + f'(footprint "L:P" (layer "F.Cu") {uid(900)} (at 50 50 90)\n{body}\n(embedded_fonts no))\n' + "\n".join(rows) + "\n(embedded_fonts no))",
            f'(footprint "P" {head} (layer "F.Cu")\n{body}\n(embedded_fonts no))')


def main():
    tools, seed = [os.path.abspath(x) for x in sys.argv[1:3]], int((sys.argv + ["1"])[3])
    env = dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1", LC_ALL="C")
    same = total = 0
    with tempfile.TemporaryDirectory(dir=os.environ.get("BP_TMP")) as top:
        for i in range(8):
            version = ("20260206", "20241229")[i % 2]
            texts = board(random.Random(seed * 100 + i), version)
            for what in ("up", "10.0", "9.0", "fp"):
                seen = []
                for k, tool in enumerate(tools):
                    d = os.path.join(top, f"{i}-{what}-{k}", "L.pretty")
                    os.makedirs(d)
                    name = os.path.join(d, "P.kicad_mod") if what == "fp" else os.path.join(d, "b.kicad_pcb")
                    with open(name, "w") as f: f.write(texts[what == "fp"])
                    out = name
                    if what == "up": args = ["pcb", "upgrade", "--force", name]
                    elif what == "fp": args = ["fp", "upgrade", "--force", d]
                    else: out = os.path.join(d, "o.kicad_pcb"); args = ["pcb", "downgrade", "--force", "--target", what, "-o", out, name]
                    r = subprocess.run([tool, *args], capture_output=True, text=True, env=env, timeout=60)
                    text = open(out).read() if os.path.exists(out) else r.stderr
                    seen.append((r.returncode, re.sub(r'\(uuid "(?!00000000-0000-4000)[^"]*"\)', '(uuid "NEW")', text)))
                total += 1
                if seen[0] == seen[1]: same += 1; continue
                print(f"DIFFERENT board {i} ({version}) {what}: codes {seen[0][0]} {seen[1][0]}")
                print("\n".join(list(difflib.unified_diff(*(s[1].splitlines() for s in seen), "ours", "KiCad", lineterm="", n=3))[:int(os.environ.get("SHOWN", 24))]))
    print(f"{same} of {total} the same")
    return same != total


if __name__ == "__main__":
    sys.exit(main())
