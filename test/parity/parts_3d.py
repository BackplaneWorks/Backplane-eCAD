#!/usr/bin/env python3
"""GLB, STL and PLY of whole boards with their parts against KiCad: area, volume and box, in GLB of each colour of each part.

usage: parts_3d.py CLI [BOARD ... | --all | --list FILE] [-- OPTION ...]    --all takes the demo and QA boards that name a model
KINDS=glb,stl,ply picks formats and JOBS is how many exports run at once. Needs numpy, KICAD_CLI and, for the models,
BACKPLANE_STEP2GLB and KICAD10_3DMODEL_DIR. Areas and volumes are held to half a percent, boxes to 0.02 mm.
"""
import json, os, re, struct, subprocess, sys, tempfile
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

import numpy as np

KICAD = os.environ.get("KICAD_CLI") or str(Path.home() / ".backplane-gpui-fresh/home/kicad/10.99.0-bp.17.4/bin/kicad-cli")


def measured(t):
    """Area, signed volume and box of triangles, in mm. The volume is taken about the middle of the box."""
    low, high = t.reshape(-1, 3).min(axis=0), t.reshape(-1, 3).max(axis=0)
    t = t - (low + high) / 2
    n = np.cross(t[:, 1] - t[:, 0], t[:, 2] - t[:, 0])
    return float(np.linalg.norm(n, axis=1).sum() / 2), float((t[:, 0] * n).sum() / 6), np.concatenate([low, high])


def matrix(node):
    if "matrix" in node: return np.array(node["matrix"], float).reshape(4, 4).T
    x, y, z, w = node.get("rotation", [0, 0, 0, 1])
    m = np.eye(4)
    m[:3, :3] = np.array([[1 - 2 * (y * y + z * z), 2 * (x * y - z * w), 2 * (x * z + y * w)], [2 * (x * y + z * w), 1 - 2 * (x * x + z * z), 2 * (y * z - x * w)],
                          [2 * (x * z - y * w), 2 * (y * z + x * w), 1 - 2 * (x * x + y * y)]]) * node.get("scale", [1, 1, 1])
    m[:3, 3] = node.get("translation", [0, 0, 0])
    return m


def glb(path):
    """Triangles in mm by part and colour. A part is a node below the root. KiCad has no names for what belongs to the board, ours start with its name."""
    data = path.read_bytes()
    n, = struct.unpack_from("<I", data, 12)
    doc, buf = json.loads(data[20:20 + n]), data[28 + n:]

    def read(i):
        a = doc["accessors"][i]
        v, kind, cols = doc["bufferViews"][a["bufferView"]], np.dtype({5121: "u1", 5123: "<u2", 5125: "<u4", 5126: "<f4"}[a["componentType"]]), {"VEC3": 3, "SCALAR": 1}[a["type"]]
        return np.ndarray((a["count"], cols), kind, buf, v.get("byteOffset", 0) + a.get("byteOffset", 0), (v.get("byteStride", cols * kind.itemsize), kind.itemsize))

    out = {}

    def visit(i, above, name):
        node = doc["nodes"][i]
        at = above @ matrix(node)
        for p in doc["meshes"][node["mesh"]]["primitives"] if "mesh" in node else []:
            if p.get("mode", 4) != 4: continue
            xyz = read(p["attributes"]["POSITION"]).astype(float)
            ids = read(p["indices"]).ravel() if "indices" in p else np.arange(len(xyz))
            m = doc["materials"][p["material"]] if "material" in p else None
            color = tuple(round(v, 2) for v in m.get("pbrMetallicRoughness", {}).get("baseColorFactor", [1, 1, 1, 1])) if m else None
            out.setdefault((name, color), []).append(((xyz @ at[:3, :3].T + at[:3, 3]) * 1000)[ids].reshape(-1, 3, 3))
        for k in node.get("children", []): visit(k, at, name)

    for root in doc["scenes"][doc.get("scene", 0)]["nodes"]:
        top = doc["nodes"][root]
        for k in top.get("children", []):
            name = doc["nodes"][k].get("name", "")
            visit(k, matrix(top), "the board" if name.startswith(("=>[", "PCB", STEM + "_")) else name)
    return {k: np.concatenate(v) for k, v in out.items()}


def stl(path):
    d = path.read_bytes()
    if d[:5] == b"solid" and b"facet" in d[:400]:
        return {"all": np.array(re.findall(rb"vertex\s+(\S+)\s+(\S+)\s+(\S+)", d), float).reshape(-1, 3, 3)}
    n, = struct.unpack_from("<I", d, 80)
    return {"all": np.frombuffer(d, np.dtype([("n", "<f4", 3), ("t", "<f4", (3, 3)), ("a", "<u2")]), n, 84)["t"].astype(float)}


def ply(path):
    d = path.read_bytes()
    i = d.index(b"end_header\n") + 11
    head = d[:i].decode().split("\n")
    sizes = {"char": "i1", "uchar": "u1", "uint8": "u1", "short": "<i2", "ushort": "<u2", "int": "<i4", "uint": "<u4", "int32": "<i4", "float": "<f4", "float32": "<f4", "double": "<f8"}
    elements = []
    for line in head:
        w = line.split()
        if w[:1] == ["element"]: elements.append((w[1], int(w[2]), []))
        elif w[:1] == ["property"]: elements[-1][2].append(w[1:])
    if "ascii" in head[1]:
        words = iter(d[i:].split(b"\n"))
        rows = {name: [next(words).split() for _ in range(n)] for name, n, _ in elements}
        spots = np.array([r[:3] for r in rows["vertex"]], float)
        faces = [[int(v) for v in r[1:4]] for r in rows["face"]]
        assert all(int(r[0]) == 3 for r in rows["face"])
        return {"all": spots[np.array(faces, int)]}
    for name, n, props in elements:
        kind = np.dtype([(f"{k}{p[-1]}", sizes[p[0]]) if p[0] != "list" else (f"{k}{p[-1]}", np.dtype([("n", sizes[p[1]]), ("v", sizes[p[2]], 3)])) for k, p in enumerate(props)])
        rows = np.frombuffer(d, kind, n, i)
        i += n * kind.itemsize
        if name == "vertex": spots = np.stack([rows[kind.names[k]] for k in range(3)], axis=1).astype(float)
        elif name == "face":
            assert (rows[kind.names[0]]["n"] == 3).all()
            faces = rows[kind.names[0]]["v"]
    return {"all": spots[faces]}


STEM = "\0"
READ = {"glb": glb, "stl": stl, "ply": ply}


def compare(cli, board, options, kind):
    """What differs, in words, and whether it was compared at all."""
    global STEM
    STEM = Path(board).stem
    with tempfile.TemporaryDirectory(dir=os.environ.get("BP_TMP")) as t:
        got = []
        for who, exe in (("k", KICAD), ("b", cli)):
            os.mkdir(f"{t}/{who}")
            out = Path(f"{t}/{who}/board.{kind}")
            try: r = subprocess.run([exe, "pcb", "export", kind, *options, "-o", str(out), board], capture_output=True, text=True, timeout=1500, env={**os.environ, "BLOOD_KICAD_NO_BRIDGE": "1"})
            except subprocess.TimeoutExpired: return "slow", ["took over 25 minutes"]
            got.append((r.returncode, out, (r.stderr.strip().split("\n") or [""])[-1][:120]))
        (kc, kf, kw), (bc, bf, bw) = got
        if kc < 0 or kc > 128: return "crash", [f"KiCad ends with {kc}, ours with {bc} {bw}"]
        if kc != bc or kf.exists() != bf.exists(): return "differs", [f"exit {kc} and {bc}, files {kf.exists()} and {bf.exists()} ({kw} | {bw})"]
        if not kf.exists(): return "neither", []
        (k, b), why = (READ[kind](f) for f in (kf, bf)), []
        for key in sorted(set(k) | set(b), key=str):
            if key not in b: why.append(f"only KiCad: {key} {measured(k[key])[0]:.3f} mm²")
            elif key not in k: why.append(f"only ours: {key} {measured(b[key])[0]:.3f} mm²")
            else:
                (ka, kv, kb), (ba, bv, bb) = measured(k[key]), measured(b[key])
                if abs(ka - ba) > max(0.02, ka * 0.005): why.append(f"{key}: area {ka:.3f} and {ba:.3f} mm²")
                # An open mesh has no volume of its own, so a wrong one only counts for what is the size of the part.
                if abs(kv - bv) > max(0.02, abs(kv) * 0.005, ka * 0.002): why.append(f"{key}: volume {kv:.3f} and {bv:.3f} mm³")
                if np.abs(kb - bb).max() > 0.02: why.append(f"{key}: box {np.abs(kb - bb).max():.3f} mm off")
        return "differs" if why else "same", why


def main():
    words, options = sys.argv[1:], []
    if "--" in words: words, options = words[:words.index("--")], words[words.index("--") + 1:]
    if len(words) < 2: raise SystemExit(__doc__)
    cli = os.path.abspath(words.pop(0))
    if words[0] == "--list": words = Path(words[1]).read_text().splitlines()
    elif words[0] == "--all":
        ref = next(p / ".ref/Backplane_KiCad" for p in Path(__file__).resolve().parents if (p / ".ref/Backplane_KiCad").is_dir())
        words = sorted((str(p) for d in ("demos", "qa/data") for p in (ref / d).rglob("*.kicad_pcb") if b"(model " in p.read_bytes()), key=os.path.getsize)
    missing = [w for w in words if not os.path.isfile(w)]
    if missing: raise SystemExit("no such board: " + ", ".join(missing))
    jobs, count = [(w, k) for w in words for k in os.environ.get("KINDS", "glb,stl,ply").split(",")], {}
    with ProcessPoolExecutor(int(os.environ.get("JOBS", "4"))) as pool:
        for (board, kind), (what, why) in zip(jobs, pool.map(compare, [cli] * len(jobs), [w for w, _ in jobs], [options] * len(jobs), [k for _, k in jobs])):
            count[kind, what] = count.get((kind, what), 0) + 1
            if why: print(f"{what.upper()} {kind} {board}\n   " + "\n   ".join(why[:8]) + (f"\n   and {len(why) - 8} more" if len(why) > 8 else ""))
    for (kind, what), n in sorted(count.items()): print(f"{kind}: {n} {what}")
    return any(what not in ("same", "neither", "crash") for _, what in count)


if __name__ == "__main__": sys.exit(main())
