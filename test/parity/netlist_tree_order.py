#!/usr/bin/env python3
"""Netlist parts whose order KiCad takes from the tree it keeps a sheet's items in, ours against KiCad's.

    netlist_tree_order.py path/to/kicad_cli [SCHEMATIC.kicad_sch ...]

Makes N (40) sheets from SEED (1) on, each with symbols, texts, up to 40 groups and wires that carry several hierarchical
labels: `spicemodel` names a port after the first label of its net, and `kicadsexpr` and `kicadxml` list the groups.
Files named on the command line are compared in the same formats. KEEP a folder to keep the sheets in.
"""
import concurrent.futures, os, random, re, subprocess, sys, tempfile, uuid
from pathlib import Path

KICAD = os.environ.get("KICAD_ORACLE_CLI", str(Path.home() / ".backplane-gpui-fresh/home/kicad/10.99.0-bp.17.4/bin/kicad-cli"))
FORMATS = ["spicemodel", "kicadsexpr", "kicadxml"]


def sheet(seed):
    r = random.Random(f"tree order {seed}")
    new = lambda: str(uuid.UUID(int=r.getrandbits(128), version=4))
    at = lambda: (r.randrange(10, 200) * 1.27, r.randrange(10, 140) * 1.27)
    font = "(effects (font (size 1.27 1.27)) (justify left))"
    out, held = [], []
    for i in range(r.randrange(0, 25)):
        (x, y), u = at(), new()
        out.append(f'(text "note {i}{" long" * r.randrange(4)}" (exclude_from_sim no) (at {x:.2f} {y:.2f} 0) {font} (uuid "{u}"))')
        held.append(u)
    for n in range(r.randrange(1, 14)):
        x, y = r.randrange(10, 150) * 1.27, (12 + n * 9) * 1.27
        long = r.randrange(6, 30)
        u = new()
        out.append(f'(wire (pts (xy {x:.2f} {y:.2f}) (xy {x + long * 1.27:.2f} {y:.2f})) (stroke (width 0) (type default)) (uuid "{u}"))')
        held.append(u)
        for k in range(r.randrange(1, 5)):
            u, turn = new(), r.choice([0, 90, 180, 270])
            shape = r.choice(["input", "output", "bidirectional", "tri_state", "passive"])
            out.append(f'(hierarchical_label "{r.choice("ABCDEFG")}{n}_{k}" (shape {shape}) (at {x + r.randrange(long + 1) * 1.27:.2f} {y:.2f} {turn}) {font} (uuid "{u}"))')
            held.append(u)
    r.shuffle(out)
    for g in range(r.randrange(0, 41) if held else 0):
        of = r.sample(held, min(len(held), r.randrange(1, 4)))
        held = [h for h in held if h not in of]
        if not held:
            break
        out.append(f'(group "{r.choice(["", "g", "power"])}{g}" (uuid "{new()}") (members {" ".join(chr(34) + m + chr(34) for m in of)}))')
    return (f'(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{new()}") (paper "A3") (lib_symbols)\n'
            + "\n".join(out) + '\n(sheet_instances (path "/" (page "1"))) (embedded_fonts no))\n')


def said(cli, path, form, out):
    env = dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1", KICAD_RUNTIME=str(Path(KICAD).parent.parent))
    p = subprocess.run([cli, "sch", "export", "netlist", "--format", form, "-o", str(out), str(path)], capture_output=True, text=True, env=env, timeout=300)
    text = out.read_text(errors="replace") if out.exists() else ""
    return p.returncode, re.sub(r'\(date "[^"]*"\)|<date>[^<]*</date>|\(tool "[^"]*"\)|<tool>[^<]*</tool>', "", text)


def one(ours, path):
    bad = []
    with tempfile.TemporaryDirectory() as t:
        for form in FORMATS:
            a, b = said(KICAD, path, form, Path(t) / "k"), said(ours, path, form, Path(t) / "o")
            (Path(t) / "k").unlink(missing_ok=True); (Path(t) / "o").unlink(missing_ok=True)
            if a != b:
                rows = [(x, y) for x, y in zip(a[1].split("\n"), b[1].split("\n")) if x != y][:2]
                bad.append(f"{form}: exit {a[0]} and {b[0]}; {rows}"[:400])
    return path, bad


def main():
    ours, given = str(Path(sys.argv[1]).resolve()), [Path(p).resolve() for p in sys.argv[2:]]
    first, n = int(os.environ.get("SEED", 1)), int(os.environ.get("N", 40))
    with tempfile.TemporaryDirectory() as t, concurrent.futures.ThreadPoolExecutor(int(os.environ.get("JOBS", 6))) as pool:
        home = Path(os.environ.get("KEEP", t))
        home.mkdir(exist_ok=True)
        files = list(given)
        for s in range(first, first + n):
            p = home / f"s{s}.kicad_sch"
            p.write_text(sheet(s))
            p.with_suffix(".kicad_pro").write_text("{}")
            files.append(p)
        same = 0
        for path, bad in pool.map(lambda p: one(ours, p), files):
            same += not bad
            if bad:
                print("DIFFERS", path.name, *bad, sep="\n    ")
        print(f"{same} same of {len(files)}")


main()
