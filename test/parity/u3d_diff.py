#!/usr/bin/env python3
"""`pcb export u3d` and `pcb export 3dpdf` against KiCad: the tree of parts, their colours, and the area and box of every mesh.

usage: u3d_diff.py CLI [BOARD ... | --all] [-- OPTION ...]     compares, --all takes the demo and QA boards
       u3d_diff.py --read FILE                                 prints what a .u3d or 3D PDF holds
JOBS is how many boards run at once; KINDS=u3d leaves the PDF out.
"""
import math, os, re, struct, subprocess, sys, tempfile, zlib
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

KICAD = os.environ.get("KICAD_CLI") or str(Path.home() / ".backplane-gpui-fresh/home/kicad/10.99.0-bp.17.4/bin/kicad-cli")
FULL = 0x400


class Bits:
    """ECMA-363's bit stream: every number goes through one arithmetic coder, plain ones with 256 equal symbols."""

    def __init__(self, data):
        self.data = data + bytes(16)
        self.at, self.high, self.low, self.under = 0, 0xFFFF, 0, 0
        self.counts = {}

    def peek(self, at, n):
        """The `n` bits from `at`, the first one highest."""
        word = int.from_bytes(self.data[at >> 3:(at >> 3) + 4], "little") >> (at & 7)
        out = 0
        for _ in range(n):
            out = out << 1 | word & 1
            word >>= 1
        return out

    def symbol(self, context):
        code = self.peek(self.at, 1) << 15 | self.peek(self.at + 1 + self.under, 15)
        span = self.high + 1 - self.low
        if context == 0 or context >= FULL:
            total = 256 if context == 0 else context - FULL
            below = (total * (1 + code - self.low) - 1) // span
            value, wide = below + 1, 1
        else:
            seen = self.counts.setdefault(context, {0: 1})
            total = sum(seen.values())
            want = (total * (1 + code - self.low) - 1) // span
            below = 0
            for value in sorted(seen):
                wide = seen[value]
                if want < below + wide: break
                below += wide
            if total >= 0x1FFF:
                for k in seen: seen[k] >>= 1
                seen[0] += 1
            seen[value] = seen.get(value, 0) + 1
        self.high = self.low - 1 + span * (below + wide) // total
        self.low += span * below // total
        while self.high & 0x8000 == self.low & 0x8000:
            self.high = (self.high & 0x7FFF) << 1 | 1
            self.low = (self.low & 0x7FFF) << 1
            self.at += 1 + self.under
            self.under = 0
        while not self.high & 0x4000 and self.low & 0x4000:
            self.high = (self.high & 0x7FFF) << 1 | 0x8001
            self.low = self.low << 1 & 0x7FFF
            self.under += 1
        return value

    def u8(self): return int(f"{self.symbol(0) - 1:08b}"[::-1], 2)
    def u16(self): return self.u8() | self.u8() << 8
    def u32(self): return self.u16() | self.u16() << 16
    def f32(self): return struct.unpack("<f", struct.pack("<I", self.u32()))[0]
    def text(self): return bytes(self.u8() for _ in range(self.u16())).decode()
    def align(self): self.at = (self.at + 31) & ~31

    def packed(self, context):
        if not 0 < context < FULL + 0x3FFF: return self.u32()
        value = self.symbol(context)
        if value: return value - 1
        value = self.u32()
        self.counts[context][value + 1] = self.counts[context].get(value + 1, 0) + 1
        return value


def blocks(data):
    at = 0
    while at + 12 <= len(data):
        kind, size, meta = struct.unpack_from("<III", data, at)
        yield kind, data[at + 12:at + 12 + size]
        at += 12 + (size + 3 & ~3) + (meta + 3 & ~3)


def read(data):
    """The groups with their parents, and for each mesh its parent, colour, opacity, points and triangles."""
    groups, models, stuff, shaders, meshes, declared, head = {}, {}, {}, {}, {}, {}, None
    for kind, body in blocks(data):
        if kind == 0x00443355:
            head = struct.unpack_from("<hhIIQId", body), len(data)
        elif kind == 0xFFFFFF14:
            b = Bits(body)
            name, sort, attributes = b.text(), b.u32(), b.u32()
            b.align()
            count = b.u32()
            for inner, part in blocks(body[b.at >> 3:]):
                p = Bits(part)
                if inner == 0xFFFFFF21:
                    group = p.text()
                    parent = p.text() if p.u32() else None
                    groups[group] = parent
                elif inner == 0xFFFFFF22:
                    model = p.text()
                    parent = None
                    if p.u32(): parent, place = p.text(), [p.f32() for _ in range(16)]
                    models[model] = {"parent": parent, "place": place, "mesh": p.text(), "seen": p.u32()}
                elif inner == 0xFFFFFF45:
                    shade = p.text(), p.u32(), p.u32(), p.u32(), p.u32(), p.text()
                    models[model]["shader"] = shade[-1]
                elif inner == 0xFFFFFF31:
                    mesh = p.text()
                    declared[mesh] = [p.u32() for _ in range(10)]
                else: raise SystemExit(f"unknown block {inner:x} in {name}")
                count -= 1
                if not count: break
        elif kind == 0xFFFFFF53:
            p = Bits(body)
            name = p.text()
            shaders[name] = [p.u32(), p.f32(), p.u32(), p.u32(), p.u32(), p.u32(), p.u32(), p.text()]
        elif kind == 0xFFFFFF54:
            p = Bits(body)
            name = p.text()
            stuff[name] = [p.u32()] + [p.f32() for _ in range(14)]
        elif kind == 0xFFFFFF3B:
            p = Bits(body)
            name, _ = p.text(), p.u32()
            faces, points, normals, diffuse, specular, textures = (p.u32() for _ in range(6))
            at = p.at >> 3
            if p.at & 7 or p.under or p.high != 0xFFFF: raise SystemExit("points are not on a byte")
            coords = [struct.unpack_from("<3f", body, at + 12 * i) for i in range(points)]
            p.at += 96 * points
            tris = []
            for _ in range(faces):
                p.packed(1)
                tris.append(tuple(p.packed(FULL + points) for _ in range(3)))
            meshes[name] = coords, tris, (normals, diffuse, specular, textures)
        else: raise SystemExit(f"unknown block {kind:x}")
    out = {}
    for name, m in models.items():
        coords, tris, rest = meshes[m["mesh"]]
        look = stuff[shaders[m["shader"]][-1]]
        out[name] = {"parent": m["parent"], "place": m["place"], "look": look, "coords": coords, "tris": tris, "declared": declared[m["mesh"]], "rest": rest, "shader": shaders[m["shader"]][:-1]}
    return head, groups, out


def model_of(path):
    """The U3D in `path`, and of a PDF the words around it."""
    data = Path(path).read_bytes()
    if not data.startswith(b"%PDF"): return data, None
    at = data.index(b"/Subtype /U3D")
    start = data.index(b"stream\n", at) + 7
    size = int(re.search(rb"\n%s 0 obj\n(\d+)" % re.search(rb"/Length (\d+) 0 R", data[at:start])[1], data)[1])
    words = data[:start] + data[start + size:]
    words = re.sub(rb"/CreationDate \([^)]*\)|/Title \([^)]*\)|(?s:xref\n.*?trailer)|startxref\n\d+", b"", words)
    return zlib.decompress(data[start:start + size]), re.sub(rb"(\n12 0 obj\n)\d+", rb"\1N", words).decode("latin-1")


def measured(mesh):
    """Area, twice the signed volume six times over, and the box."""
    area = volume = 0.0
    c = mesh["coords"]
    lo, hi = [math.inf] * 3, [-math.inf] * 3
    for t in mesh["tris"]:
        a, b, d = (c[i] for i in t)
        u, v = [b[i] - a[i] for i in range(3)], [d[i] - a[i] for i in range(3)]
        n = u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]
        area += math.sqrt(n[0] ** 2 + n[1] ** 2 + n[2] ** 2) / 2
        volume += sum(a[i] * n[i] for i in range(3)) / 6
        for p in (a, b, d):
            for i in range(3): lo[i], hi[i] = min(lo[i], p[i]), max(hi[i], p[i])
    return area, volume, lo + hi


def compare(cli, board, options, kind):
    """What differs, in words; None when neither makes a file, "crash" when only KiCad falls over."""
    with tempfile.TemporaryDirectory(dir=os.environ.get("BP_TMP")) as t:
        got = []
        for who, exe in (("k", KICAD), ("b", cli)):
            out = f"{t}/{who}/board.{'pdf' if kind == '3dpdf' else 'u3d'}"
            os.mkdir(f"{t}/{who}")
            env = {**os.environ, "BLOOD_KICAD_NO_BRIDGE": "1"}
            try: r = subprocess.run([exe, "pcb", "export", kind, *options, "-o", out, board], capture_output=True, text=True, timeout=600, env=env)
            except subprocess.TimeoutExpired: return ["took over ten minutes"]
            got.append((r.returncode, out if os.path.exists(out) else None, (r.stderr.strip().split("\n") or [""])[-1]))
        (kc, kf, kw), (bc, bf, bw) = got
        why = []
        if kc < 0: return "crash" if bf and not bc else [f"KiCad crashes, ours exits {bc} ({bw[:90]})"]
        if kc != bc: why.append(f"exit {kc} and {bc} ({kw[:90]} | {bw[:90]})")
        if not kf and not bf: return why or None
        if not kf or not bf: return why + [f"only {'KiCad' if kf else 'ours'} makes a file"]
        (ka, kp), (ba, bp) = model_of(kf), model_of(bf)
        if kp != bp:
            k, b = kp.split("\n"), bp.split("\n")
            for x, y in zip(k, b):
                nums = [[float(v) for v in re.findall(r"-?\d+\.\d+", s)] for s in (x, y)]
                if x != y and (len(nums[0]) != len(nums[1]) or re.sub(r"-?\d+\.\d+", "", x) != re.sub(r"-?\d+\.\d+", "", y) or any(abs(p - q) > 0.05 for p, q in zip(*nums))):
                    why.append(f"PDF: {x} | {y}")
            if len(k) != len(b): why.append(f"PDF: {len(k)} and {len(b)} lines")
        (kh, kg, km), (bh, bg, bm) = read(ka), read(ba)
        for (h, size), who in ((kh, "KiCad"), (bh, "ours")):
            # KiCad leaves the two words around the header's data out of its count.
            if h[4] != size - 8: why.append(f"{who}: the header says {h[4]} bytes of {size}")
        if kh[0][:3] + kh[0][5:] != bh[0][:3] + bh[0][5:]: why.append(f"header {kh[0]} and {bh[0]}")
        if list(kg.items()) != list(bg.items()):
            if sorted(kg) != sorted(bg): why.append(f"groups: only KiCad {sorted(set(kg) - set(bg))[:5]}, only ours {sorted(set(bg) - set(kg))[:5]}")
            else: why.append("groups in another order or under others")

        def by_colour(meshes):
            out = {}
            for m in meshes.values():
                key = m["parent"], tuple(round(v, 2) for v in m["look"][4:7]), round(m["look"][14], 2)
                area, volume, box = measured(m)
                if key in out: out[key] = out[key][0] + area, out[key][1] + volume, [min(a, b) for a, b in zip(out[key][2][:3], box[:3])] + [max(a, b) for a, b in zip(out[key][2][3:], box[3:])]
                else: out[key] = area, volume, box
            return out

        k, b = by_colour(km), by_colour(bm)
        for key in sorted(set(k) | set(b), key=str):
            if key not in b: why.append(f"only KiCad: {key} {k[key][0]:.3f} mm²")
            elif key not in k: why.append(f"only ours: {key} {b[key][0]:.3f} mm²")
            else:
                (ka1, _, kb), (ba1, _, bb) = k[key], b[key]
                if abs(ka1 - ba1) > max(0.02, ka1 * 0.005): why.append(f"{key}: area {ka1:.3f} and {ba1:.3f} mm²")
                far = max(abs(p - q) for p, q in zip(kb, bb))
                if far > 0.02: why.append(f"{key}: box {far:.3f} mm off")
        for what, pick in (("shader", lambda m: m["shader"]), ("material", lambda m: m["look"][:4] + m["look"][7:14]), ("counts", lambda m: m["rest"]), ("place", lambda m: m["place"])):
            seen = [{str(pick(m)) for m in ms.values()} for ms in (km, bm)]
            if seen[0] != seen[1]: why.append(f"{what}: {sorted(seen[0])[:2]} and {sorted(seen[1])[:2]}")
        for name, m in bm.items():
            d = m["declared"]
            if d[1] != 1 or d[2:4] != [len(m["tris"]), len(m["coords"])]: why.append(f"{name} declares {d}")
        return why


def main():
    words, options = sys.argv[1:], []
    if "--" in words: words, options = words[:words.index("--")], words[words.index("--") + 1:]
    if words[:1] == ["--read"]:
        head, groups, meshes = read(model_of(words[1])[0])
        print(head)
        for g, p in groups.items(): print(f"group {g!r} under {p!r}")
        for n, m in meshes.items():
            area, volume, box = measured(m)
            print(f"{n!r} under {m['parent']!r}: {[round(v, 4) for v in m['look'][4:7]]} opacity {m['look'][14]:.3f}, {len(m['coords'])} points, {len(m['tris'])} triangles, {area:.3f} mm², {volume:.3f} mm³, {[round(v, 3) for v in box]}")
        return 0
    cli = os.path.abspath(words.pop(0))
    if words == ["--all"]:
        ref = next(p / ".ref/Backplane_KiCad" for p in Path(__file__).resolve().parents if (p / ".ref/Backplane_KiCad").is_dir())
        words = sorted(str(p) for d in ("demos", "qa/data") for p in (ref / d).rglob("*.kicad_pcb"))
    if not words or any(not os.path.isfile(w) for w in words): raise SystemExit("no such board: " + ", ".join(w for w in words if not os.path.isfile(w)))
    jobs = [(w, k) for w in words for k in os.environ.get("KINDS", "u3d,3dpdf").split(",")]
    same = neither = crashed = 0
    with ProcessPoolExecutor(int(os.environ.get("JOBS", "4"))) as pool:
        for (board, kind), why in zip(jobs, pool.map(compare, [cli] * len(jobs), [w for w, _ in jobs], [options] * len(jobs), [k for _, k in jobs])):
            if why is None: neither += 1
            elif why == "crash":
                crashed += 1
                print(f"KiCad crashes, ours makes it: {kind} {board}")
            elif not why: same += 1
            else: print(f"DIFF {kind} {board}\n   " + "\n   ".join(why[:8]))
    print(f"{same} of {len(jobs) - neither - crashed} the same, {neither} made by neither, {crashed} where KiCad crashes and ours makes the file")
    return same + neither + crashed != len(jobs)


if __name__ == "__main__": sys.exit(main())
