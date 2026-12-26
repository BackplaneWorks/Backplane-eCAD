#!/usr/bin/env python3
"""The board in a VRML file against KiCad 17.4: every material at every height, its area, where that lies, which way it
faces and how it spreads.

  vrml_layers.py CLI BOARD...        [--jobs N] [--options] [--models] [--kicad PATH] [--keep DIR]

Boards are copied without their 3D models. Each is written merged and with links to models; --options adds the units, an
origin and the variants to the merged one. --models takes the boards as they are and compares how much of every material
there is, with the models of the parts (BACKPLANE_STEP2GLB and KICAD10_3DMODEL_DIR as KiCad has them). `--self` compares KiCad with itself.
"""
import argparse, concurrent.futures as cf, os, re, shutil, subprocess, sys, tempfile
import numpy as np

KICAD = os.path.expanduser("~/.backplane-gpui-fresh/home/kicad/10.99.0-bp.17.4/bin/kicad-cli")
TOKEN = re.compile(r'"[^"]*"|\[[\s0-9eE.,+\-]*\]|[{}\[\]]|[^\s,{}\[\]"]+')


def tree(text):
    """The nodes of a file as (kind, {field: value}); DEF and USE resolved."""
    toks = TOKEN.findall(text[text.index("\n"):])
    names, i = {}, 0

    def node():
        nonlocal i
        name = None
        if toks[i] == "USE":
            i += 2
            return names[toks[i - 1]]
        if toks[i] == "DEF":
            name, i = toks[i + 1], i + 2
        kind, i = toks[i], i + 2
        fields = {}
        while toks[i] != "}":
            key, i = toks[i], i + 1
            t = toks[i]
            if t == "[":
                i, many = i + 1, []
                while toks[i] != "]":
                    many.append(node())
                i += 1
                fields[key] = many
            elif t[0] == "[" or t[0] == '"' or t in ("TRUE", "FALSE"):
                fields[key], i = t, i + 1
            elif t[0] in "-+.0123456789":
                nums = []
                while toks[i][0] in "-+.0123456789":
                    nums.append(float(toks[i]))
                    i += 1
                fields[key] = nums
            else:
                fields[key] = node()
        i += 1
        out = (kind, fields)
        if name:
            names[name] = out
        return out

    out = []
    while i < len(toks):
        out.append(node())
    return out


def numbers(s):
    return np.array(s[1:-1].replace(",", " ").split(), float)


def turn(axis):
    x, y, z, a = axis
    n = np.sqrt(x * x + y * y + z * z) or 1.0
    x, y, z, c, s = x / n, y / n, z / n, np.cos(a), np.sin(a)
    k = np.array([[0, -z, y], [z, 0, -x], [-y, x, 0]])
    return np.eye(3) + s * k + (1 - c) * k @ k


def shapes(nodes, m=np.eye(3), t=np.zeros(3)):
    """Every shape as (material, triangles)."""
    for kind, f in nodes:
        if kind in ("Transform", "Group"):
            here = m @ turn(f.get("rotation", [0, 0, 1, 0])) @ np.diag(f.get("scale", [1, 1, 1]))
            yield from shapes(f.get("children", []) or [], here, t + m @ np.array(f.get("translation", [0, 0, 0])))
        elif kind == "Shape":
            look = f["appearance"][1]["material"][1]
            face = f["geometry"][1]
            pts = numbers(face["coord"][1]["point"]).reshape(-1, 3) if isinstance(face["coord"][1]["point"], str) else np.zeros((0, 3))
            idx = numbers(face["coordIndex"]).astype(int) if isinstance(face["coordIndex"], str) else np.zeros(0, int)
            if len(idx) < 3 or len(pts) < 3:
                continue
            if idx[-1] != -1:
                idx = np.append(idx, -1)
            idx = idx.reshape(-1, 4)[:, :3]
            key = tuple(round(v, 3) + 0.0 for k in ("ambientIntensity", "diffuseColor", "emissiveColor", "shininess", "specularColor", "transparency") for v in look[k])
            yield key, (pts @ m.T + t)[idx]


def height(z):
    # KiCad has fewer digits, and many heights lie halfway between two thousandths.
    return np.round(z + np.sign(z) * 2e-4, 3) + 0.0


def measure(path, unit):
    """By material, direction and height: area, middle, spread. Lengths in millimetres."""
    out = {}
    for key, tri in shapes(tree(open(path).read())):
        tri = tri * unit
        n = np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0]) / 2
        area = np.linalg.norm(n, axis=1)
        flat = np.ptp(tri[:, :, 2], axis=1) < 1e-4
        for up in (1, -1):
            pick = flat & (n[:, 2] * up > 0)
            heights = height(tri[pick][:, 0, 2])
            for z in np.unique(heights):
                gather(out, (key, "up" if up > 0 else "down", float(z)), tri[pick][heights == z], area[pick][heights == z], None)
        side = ~flat
        if side.any():
            low, high = tri[side][:, :, 2].min(), tri[side][:, :, 2].max()
            gather(out, (key, "wall", (float(height(low)), float(height(high)))), tri[side], area[side], n[side])
    return out


def gather(out, key, tri, area, n):
    mid = tri[:, :, :2].mean(axis=1)
    rows = [area, area * mid[:, 0], area * mid[:, 1]]
    for a, b in ((0, 0), (1, 1), (0, 1)):
        spread = sum(tri[:, k, a] * tri[:, k, b] for k in range(3)) + 9 * mid[:, a] * mid[:, b]
        rows.append(area * spread / 12)
    if n is not None:
        # How much of the walls looks away from the middle of the board.
        rows += [n[:, 0] * mid[:, 0] + n[:, 1] * mid[:, 1]]
    now = np.array([r.sum() for r in rows])
    out[key] = out.get(key, 0) + now


def nearly(a, b):
    """Whether two keys are the same but for the digit they were rounded to."""
    flat = lambda k: [*k[0], *(k[2] if isinstance(k[2], tuple) else (k[2],))]
    return a[1] == b[1] and max(abs(x - y) for x, y in zip(flat(a), flat(b))) < 1.6e-3


def differ(ours, theirs):
    bad = []
    for key in [k for k in ours if k not in theirs]:
        for other in theirs:
            if other not in ours and nearly(key, other):
                ours[other] = ours.pop(key)
                break
    for key in sorted(set(ours) | set(theirs), key=str):
        a, b = ours.get(key), theirs.get(key)
        if a is None or b is None:
            left = a if b is None else b
            if left[0] > 1e-3:
                bad.append(f"only {'ours' if b is None else 'KiCad'}: {key} area {left[0]:.4f}")
            continue
        reach = max(1.0, np.sqrt(max(b[3], b[4]) / max(b[0], 1e-9)))
        size = np.array([1, reach, reach, reach**2, reach**2, reach**2] + ([reach] if len(b) > 6 else []))
        off = np.abs(a - b) / size
        room = 1e-3 + 4e-5 * b[0]
        if off.max() > room:
            bad.append(f"{key}: area {a[0]:.5f} / {b[0]:.5f}, off by {off.max():.5f} of {room:.5f} ({int(off.argmax())})")
    return bad


def materials(ours, theirs):
    """The area in every material. Meshes of round parts differ a little."""
    bad = []
    near = lambda a, b: max(abs(x - y) for x, y in zip(a, b)) < 2.1e-3
    left = dict(ours)
    for key, area in sorted(theirs.items()):
        mine = [k for k in left if near(k, key)]
        got = sum(left.pop(k) for k in mine)
        if abs(got - area) > 0.02 + 0.02 * area:
            bad.append(f"{key}: area {got:.3f} / {area:.3f}")
    return bad + [f"only ours: {k} area {v:.3f}" for k, v in left.items() if v > 0.02]


def areas(path):
    """The surface of each material. A triangle drawn again in the same place, either way round, counts once."""
    parts = {}
    for key, tri in shapes(tree(open(path).read())):
        parts.setdefault(key, []).append(tri.reshape(-1, 3, 3))
    out = {}
    for key, tris in parts.items():
        tri = np.concatenate(tris)
        size = np.linalg.norm(np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0]), axis=1) / 2
        # Of triangles in one place: the same middle, size and reach.
        place = np.column_stack([tri.mean(axis=1), size, tri.max(axis=1) - tri.min(axis=1)])
        _, first = np.unique(np.round(place, 3), axis=0, return_index=True)
        out[key] = float(size[first].sum())
    # Colours a rounding apart are one material.
    for key in sorted(out):
        for other in out:
            if other != key and max(abs(x - y) for x, y in zip(key, other)) < 2.1e-3:
                out[other] += out.pop(key)
                break
    return out


def bare(text):
    """The board without the models of its parts."""
    out, at = [], 0
    for m in re.finditer(r"\(model\s", text):
        if m.start() < at:
            continue
        i, depth, quoted = m.start(), 0, False
        while True:
            c = text[i]
            if quoted:
                if c == "\\":
                    i += 1
                elif c == '"':
                    quoted = False
            elif c == '"':
                quoted = True
            elif c == "(":
                depth += 1
            elif c == ")":
                depth -= 1
                if depth == 0:
                    break
            i += 1
        out.append(text[at:m.start()])
        at = i + 1
    return "".join(out) + text[at:]


def run(cli, board, dest, extra):
    env = dict(os.environ, BLOOD_KICAD_NO_BRIDGE="1")
    try:
        r = subprocess.run([cli, "pcb", "export", "vrml", "-o", dest, *extra, board], capture_output=True, text=True, env=env, timeout=600)
        return r.returncode, (r.stdout + r.stderr).strip()[-300:]
    except subprocess.TimeoutExpired:
        return "timeout", ""


UNITS = {"mm": 1.0, "m": 1000.0, "in": 25.4, "tenths": 2.54}


def one(a, board, name, extra, unit, tmp):
    where = tempfile.mkdtemp(dir=tmp)
    try:
        copy = board if name == "models" else os.path.join(where, os.path.basename(board))
        if name != "models":
            with open(copy, "w", encoding="utf-8", newline="") as f:
                f.write(bare(open(board, encoding="utf-8", newline="").read()))
        pro = board[:-len(".kicad_pcb")] + ".kicad_pro"
        if os.path.exists(pro):
            shutil.copy(pro, where)
        got = []
        for tag, cli in (("ours", a.kicad if a.self else a.cli), ("kicad", a.kicad)):
            dest = os.path.join(where, tag, "x.wrl")
            os.mkdir(os.path.dirname(dest))
            more = extra + (["--models-dir", os.path.join(where, tag, "m")] if name == "linked" else [])
            got.append((run(cli, copy, dest, more), dest))
        (ours, od), (theirs, td) = got
        if theirs[0] != 0:
            return "same" if ours[0] == theirs[0] else "bad", f"KiCad ends with {theirs[0]}, ours with {ours[0]}: {ours[1]}"
        if ours[0] != 0:
            return "bad", f"ours ends with {ours[0]}: {ours[1]}"
        bad = materials(areas(od), areas(td)) if name == "models" else differ(measure(od, unit), measure(td, unit))
        if bad and a.keep:
            shutil.copytree(where, os.path.join(a.keep, os.path.basename(board) + "." + name), dirs_exist_ok=True)
        return ("bad", "\n    ".join(bad[:8])) if bad else ("ok", "")
    except (ValueError, KeyError, IndexError, UnicodeDecodeError) as e:
        return "bad", f"{type(e).__name__}: {e}"
    finally:
        shutil.rmtree(where, ignore_errors=True)


def main():
    p = argparse.ArgumentParser()
    p.add_argument("cli")
    p.add_argument("boards", nargs="+")
    p.add_argument("--jobs", type=int, default=4)
    p.add_argument("--options", action="store_true")
    p.add_argument("--models", action="store_true")
    p.add_argument("--self", action="store_true")
    p.add_argument("--kicad", default=KICAD)
    p.add_argument("--keep")
    a = p.parse_args()
    a.cli = os.path.abspath(a.cli)
    todo = []
    for b in map(os.path.abspath, a.boards):
        if a.models:
            todo.append((b, "models", ["-f", "--units", "mm"], "mm"))
            continue
        todo += [(b, "merged", ["--units", "mm"], "mm"), (b, "linked", ["--units", "mm"], "mm")]
        if a.options:
            todo += [(b, u, ["--units", u], u) for u in ("m", "in", "tenths")]
            todo.append((b, "origin", ["--units", "mm", "--user-origin", "12.5x30mm"], "mm"))
            told = set(re.findall(r'\(variant\s+\(name "([^"]+)"\)', open(b, encoding="utf-8", errors="replace").read()))
            todo += [(b, "variant " + v, ["--units", "mm", "--variant", v], "mm") for v in sorted(told)]
    tally = {}
    with tempfile.TemporaryDirectory(prefix="vrml-layers-", dir=os.environ.get("BP_TMP")) as tmp:
        with cf.ThreadPoolExecutor(a.jobs) as pool:
            jobs = [(b, n, pool.submit(one, a, b, n, x, UNITS[u], tmp)) for b, n, x, u in todo]
            for b, n, j in jobs:
                state, said = j.result()
                tally[state] = tally.get(state, 0) + 1
                if state == "bad" or said:
                    print(f"{state} {b} [{n}]\n    {said}", flush=True)
    print(f"{tally.get('ok', 0)} the same, {tally.get('same', 0)} that KiCad refuses too, {tally.get('bad', 0)} different")
    sys.exit(1 if tally.get("bad") or not tally.get("ok") else 0)


if __name__ == "__main__":
    main()
