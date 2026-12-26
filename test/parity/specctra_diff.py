#!/usr/bin/env python3
"""Semantic Specctra DSN comparator between KiCad 17.4 and blood-kicad-cli.

Usage: specctra_diff.py CLI BOARD.kicad_pcb...

Compares structure (layers, declared vias, keepouts), placement (refdes, x/y, side, rotation),
library (standard padstack names, custom padstack count), network (nets & pins, netclasses),
and wiring (tracks/arcs, vias, and zone outline-minus-window copper areas).
"""
import os
import re
import subprocess
import sys
import tempfile
import time

HOME = os.path.expanduser("~")
KICAD = os.environ.get(
    "KICAD_CLI",
    os.path.join(HOME, ".backplane-gpui-fresh/home/kicad/10.99.0-bp.17.4/bin/kicad-cli"),
)
TMP = os.environ.get("BP_TMP", os.path.join(HOME, ".cache/bp-tmp"))


def parse_sexpr(s):
    s = s.replace('(string_quote ")', "(string_quote QUOTE)")
    tokens = re.findall(r'"[^"]*"|\(|\)|[^\s()"]+', s)
    stack = [[]]
    for tok in tokens:
        if tok == "(":
            node = []
            stack[-1].append(node)
            stack.append(node)
        elif tok == ")":
            stack.pop()
        else:
            stack[-1].append(tok.strip('"'))
    return stack[0][0]


def get_sec(root, name):
    for ch in root[1:]:
        if isinstance(ch, list) and ch and ch[0] == name:
            return ch
    return None


def poly_area(coords):
    pts = [(float(coords[i]), float(coords[i + 1])) for i in range(0, len(coords) - 1, 2)]
    if len(pts) < 3:
        return 0.0
    a = 0.0
    for i in range(len(pts)):
        x1, y1 = pts[i]
        x2, y2 = pts[(i + 1) % len(pts)]
        a += x1 * y2 - x2 * y1
    return abs(a) * 0.5


def summarize(path):
    r = parse_sexpr(open(path).read())
    st = get_sec(r, "structure")
    layers = [c[1] for c in st[1:] if isinstance(c, list) and c[0] == "layer"]
    vias_decl = []
    for c in st[1:]:
        if isinstance(c, list) and c[0] == "via":
            vias_decl.extend(c[1:])
    keepouts = [c[0] for c in st[1:] if isinstance(c, list) and "keepout" in c[0]]
    pl = get_sec(r, "placement")
    places = {}
    for comp in pl[1:]:
        if isinstance(comp, list) and comp[0] == "component":
            for p in comp[2:]:
                if isinstance(p, list) and p[0] == "place":
                    places[p[1]] = (
                        round(float(p[2]), 1),
                        round(float(p[3]), 1),
                        p[4],
                        round(float(p[5]), 1),
                    )
    lib = get_sec(r, "library")
    padstacks = {
        c[1]
        for c in lib[1:]
        if isinstance(c, list) and c[0] == "padstack" and not c[1].startswith("Cust[")
    }
    n_cust = sum(
        1
        for c in lib[1:]
        if isinstance(c, list) and c[0] == "padstack" and c[1].startswith("Cust[")
    )
    net = get_sec(r, "network")
    nets = {}
    classes = {}
    for c in net[1:]:
        if isinstance(c, list) and c[0] == "net":
            pins = []
            for sub in c[2:]:
                if isinstance(sub, list) and sub[0] == "pins":
                    pins.extend(sub[1:])
            nets[c[1]] = sorted(pins)
        elif isinstance(c, list) and c[0] == "class":
            classes[c[1]] = sorted([x for x in c[2:] if isinstance(x, str)])
    wir = get_sec(r, "wiring")
    wires_path = []
    wires_poly = []
    vias_wir = []
    for c in wir[1:]:
        if isinstance(c, list) and c[0] == "wire":
            sh = c[1]
            net_id = next((x[1] for x in c[2:] if isinstance(x, list) and x[0] == "net"), "")
            if sh[0] == "path":
                wires_path.append((sh[1], round(float(sh[2]), 1), net_id))
            elif sh[0] == "polygon":
                area = poly_area(sh[3:])
                win_area = sum(
                    poly_area(w[1][3:]) for w in c[2:] if isinstance(w, list) and w[0] == "window"
                )
                wires_poly.append((sh[1], net_id, round(area - win_area, -2)))
        elif isinstance(c, list) and c[0] == "via":
            vias_wir.append((c[1], round(float(c[2]), 1), round(float(c[3]), 1)))
    return dict(
        layers=layers,
        vias_decl=set(vias_decl),
        keepouts=len(keepouts),
        places=places,
        padstacks=padstacks,
        n_cust=n_cust,
        nets=nets,
        classes=classes,
        wires_path=sorted(wires_path),
        wires_poly=sorted(wires_poly),
        vias_wir=sorted(vias_wir),
    )


def compare_files(k_path, b_path):
    ks = summarize(k_path)
    bs = summarize(b_path)
    diffs = []
    for key in [
        "layers",
        "vias_decl",
        "keepouts",
        "places",
        "padstacks",
        "n_cust",
        "nets",
        "classes",
        "wires_path",
        "vias_wir",
    ]:
        if ks[key] != bs[key]:
            if isinstance(ks[key], dict):
                kd, bd = ks[key], bs[key]
                konly = set(kd) - set(bd)
                bonly = set(bd) - set(kd)
                valdiff = [k for k in set(kd) & set(bd) if kd[k] != bd[k]]
                diffs.append(f"{key}(konly={len(konly)},bonly={len(bonly)},valdiff={len(valdiff)})")
            elif isinstance(ks[key], set):
                diffs.append(
                    f"{key}(konly={sorted(ks[key] - bs[key])[:2]},bonly={sorted(bs[key] - ks[key])[:2]})"
                )
            else:
                kv = len(ks[key]) if hasattr(ks[key], "__len__") else ks[key]
                bv = len(bs[key]) if hasattr(bs[key], "__len__") else bs[key]
                diffs.append(f"{key}(k={kv},b={bv})")
    if len(ks["wires_poly"]) != len(bs["wires_poly"]):
        diffs.append(f"zones(k={len(ks['wires_poly'])},b={len(bs['wires_poly'])})")
    else:
        for (l1, n1, a1), (l2, n2, a2) in zip(ks["wires_poly"], bs["wires_poly"]):
            if l1 != l2 or n1 != n2 or abs(a1 - a2) > max(1000.0, 0.01 * abs(a1)):
                diffs.append(f"zone_area({l1}/{n1}: k={a1} b={a2})")
    return diffs


def run_options(cli):
    from pathlib import Path
    ref = Path(__file__).resolve().parents[2] / ".ref/Backplane_KiCad"
    if not ref.exists():
        ref = Path(__file__).resolve().parents[4] / ".ref/Backplane_KiCad"
    pcb = str((ref / "demos/complex_hierarchy/complex_hierarchy.kicad_pcb").resolve())
    open_pcb = str((ref / "qa/data/pcbnew/edgecuts-circles-only.kicad_pcb").resolve())
    env = {k: v for k, v in os.environ.items() if k != "BLOOD_KICAD_BRIDGE"}
    env["BLOOD_KICAD_NO_BRIDGE"] = "1"
    cases = [
        ("default_name", [pcb], "complex_hierarchy.dsn"),
        ("rel_out", ["-o", "out.dsn", pcb], "out.dsn"),
        ("eq_out", ["--output=eq.dsn", pcb], "eq.dsn"),
        ("proj_var", ["-o", "${PROJECTNAME}.dsn", pcb], "complex_hierarchy.dsn"),
        ("define_var", ["-D", "FOO=bar", "-o", "${FOO}.dsn", pcb], "bar.dsn"),
        ("dir_out", ["-o", ".", pcb], None),
        ("blocked_dir", ["-o", "blocked/a.dsn", pcb], None),
        ("unknown_flag", ["--bogus", pcb], None),
        ("missing_input", [], None),
        ("missing_file", ["/nonexistent/a.kicad_pcb"], None),
    ]
    if os.path.exists(open_pcb):
        cases.append(("malformed_outline", ["-o", "open.dsn", open_pcb], "open.dsn"))
    passed = 0
    failed = []
    with tempfile.TemporaryDirectory(dir=TMP) as td:
        for name, args, expected in cases:
            rd = os.path.join(td, f"r_{name}")
            gd = os.path.join(td, f"g_{name}")
            os.makedirs(rd); os.makedirs(gd)
            if name == "blocked_dir":
                open(os.path.join(rd, "blocked"), "w").write("x")
                open(os.path.join(gd, "blocked"), "w").write("x")
            r = subprocess.run([KICAD, "pcb", "export", "specctra", *args], cwd=rd, capture_output=True, text=True, env=env)
            g = subprocess.run([cli, "pcb", "export", "specctra", *args], cwd=gd, capture_output=True, text=True, env=env)
            ok = r.returncode == g.returncode
            detail = f"rc {r.returncode}/{g.returncode}"
            if ok and expected is not None:
                rf = os.path.join(rd, expected)
                gf = os.path.join(gd, expected)
                if not os.path.exists(rf) or not os.path.exists(gf):
                    ok = False; detail = f"missing {expected}"
                elif r.stdout.strip() != g.stdout.strip():
                    ok = False; detail = f"stdout ref={r.stdout!r} got={g.stdout!r}"
                else:
                    diffs = compare_files(rf, gf)
                    if diffs:
                        ok = False; detail = "; ".join(diffs[:3])
            if ok:
                passed += 1
            else:
                failed.append((name, detail))
    print(f"options: {passed}/{passed + len(failed)} passed")
    for name, detail in failed:
        print(f"OPT FAIL {name}: {detail}")
    return len(failed)


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    cli = os.path.abspath(sys.argv[1])
    rest = sys.argv[2:]
    if rest == ["--options"]:
        sys.exit(1 if run_options(cli) else 0)
    if len(rest) < 1:
        sys.exit(__doc__)
    boards = rest
    env = {**os.environ, "BLOOD_KICAD_NO_BRIDGE": "1"}
    failed = 0
    with tempfile.TemporaryDirectory(dir=TMP) as td:
        for brd in boards:
            name = os.path.basename(brd)
            ko = os.path.join(td, f"k_{name}.dsn")
            bo = os.path.join(td, f"b_{name}.dsn")
            t0 = time.monotonic()
            rk = subprocess.run([KICAD, "pcb", "export", "specctra", "-o", ko, brd], capture_output=True)
            tk = (time.monotonic() - t0) * 1000.0
            t0 = time.monotonic()
            rb = subprocess.run([cli, "pcb", "export", "specctra", "-o", bo, brd], capture_output=True, env=env)
            tb = (time.monotonic() - t0) * 1000.0
            if rk.returncode != rb.returncode or rk.returncode != 0:
                print(f"FAIL {name}: exit {rk.returncode}/{rb.returncode}")
                failed += 1
                continue
            diffs = compare_files(ko, bo)
            if diffs:
                print(f"FAIL {name:30s} ({tb:5.1f}ms vs {tk:6.1f}ms): {'; '.join(diffs[:6])}")
                failed += 1
            else:
                ratio = tk / tb if tb > 0 else 0.0
                print(f"PASS {name:30s} ({tb:5.1f}ms vs {tk:6.1f}ms, {ratio:5.1f}x)")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
