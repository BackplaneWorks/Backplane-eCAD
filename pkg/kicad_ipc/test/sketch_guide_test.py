"""SketchRoute along a guide against KiCad's own api-server: bundles of nets between two parts lose their tracks, and
both servers route each bundle again along the way one of its nets had.

  sketch_guide_test.py SERVER BOARD.kicad_pcb ...   boards are copied, never written

Compared are how many were closed, that no design rule error is new, and how much of the track keeps to the guide."""
import collections, itertools, math, os, re, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import shutil, struct
from kipc import ld, one, varint
from plan_route_test import tree
from sketch_route_test import judged
from zone_test import ORACLE, session

BUNDLES = 2
MOST = 8
LAYER = {"F.Cu": 3, "B.Cu": 34}


def value(n, key):
    return next(([x.strip('"') if isinstance(x, str) else x for x in q[1:]] for q in n if isinstance(q, list) and q[0] == key), None)


def tracks_of(board):
    out = collections.defaultdict(list)
    for n in board:
        if n[0] == "segment":
            a, z = (tuple(float(v) for v in value(n, k)[:2]) for k in ("start", "end"))
            out[value(n, "net")[-1]].append((a, z, value(n, "layer")[0]))
    return out


def way(segments, a, z):
    """The corners of the net's copper from the pad at a to the one at z."""
    near = lambda p, q: math.dist(p, q) < 0.6
    ends = collections.defaultdict(list)
    for p, q, _ in segments:
        ends[p].append(q)
        ends[q].append(p)
    first = [p for p in ends if near(p, a)]
    seen, todo = {p: None for p in first}, list(first)
    while todo:
        p = todo.pop(0)
        if near(p, z):
            line = []
            while p:
                line.append(p)
                p = seen[p]
            return line[::-1]
        for q in ends[p]:
            if q not in seen:
                seen[q] = p
                todo.append(q)
    return None


def bundles(text):
    """[(nets, pad ids, guide, layer)]: nets with two pads each, between the same two parts."""
    board = tree(text)
    pads, tracks = collections.defaultdict(list), tracks_of(board)
    for f in (n for n in board if n[0] == "footprint" and value(n, "at")):
        x, y, *turn = (float(v) for v in value(f, "at"))
        t = math.radians(-(turn[0] if turn else 0))
        for p in (p for p in f if isinstance(p, list) and p[0] == "pad" and value(p, "net")):
            u, v = (float(v) for v in value(p, "at")[:2])
            at = (x + u * math.cos(t) - v * math.sin(t), y + u * math.sin(t) + v * math.cos(t))
            pads[value(p, "net")[-1]].append((value(f, "uuid")[0], value(p, "uuid")[0], at))
    by = collections.defaultdict(list)
    for net, two in pads.items():
        if len(two) == 2 and two[0][0] != two[1][0] and tracks.get(net) and math.dist(two[0][2], two[1][2]) > 5:
            by[tuple(sorted(p[0] for p in two))].append(net)
    for nets in sorted(by.values(), key=len, reverse=True)[:BUNDLES]:
        nets = nets[:MOST]
        for net in nets[len(nets) // 2:] + nets[:len(nets) // 2]:
            line = way(tracks[net], pads[net][0][2], pads[net][1][2])
            if line and len(line) > 2:
                layer = collections.Counter()
                for a, z, l in tracks[net]:
                    layer[l] += math.dist(a, z)
                yield nets, [p[1] for n in nets for p in pads[n]], line, layer.most_common(1)[0][0]
                break


def beside(guide, p):
    def off(a, z):
        d = (z[0] - a[0], z[1] - a[1])
        n = d[0] ** 2 + d[1] ** 2
        t = max(0, min(1, ((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / n)) if n else 0
        return math.dist(p, (a[0] + t * d[0], a[1] + t * d[1]))
    return min(off(a, z) for a, z in itertools.pairwise(guide))


def route(argv, copy, nets, pads, guide, layer):
    line = b"".join(ld(1, ld(1, varint(8) + varint(round(x * 1e6)) + varint(16) + varint(round(y * 1e6)))) for x, y in guide)
    with session(argv, copy) as (c, doc, path):
        body = ld(1, doc) + b"".join(ld(2, ld(1, i)) for i in pads) + ld(3, line)
        if layer in LAYER:
            body += varint(32) + varint(LAYER[layer])
        st, why, _, b = c.send("kiapi.backplane.SketchRoute", body)
        assert st == "AS_OK", (argv[0], st, why)
        assert c.send("kiapi.common.commands.SaveDocument", ld(1, doc))[0] == "AS_OK"
        band = 1 + len(nets) * 0.4
        near = total = 0
        for net, segments in tracks_of(tree(Path(path).read_text())).items():
            for a, z, _ in segments if net in nets else ():
                n = max(1, round(math.dist(a, z) / 0.2))
                for i in range(n):
                    p = tuple(u + (v - u) * (i + 0.5) / n for u, v in zip(a, z))
                    total += math.dist(a, z) / n
                    near += math.dist(a, z) / n * (beside(guide, p) <= band)
        return dict(found=one(b, 1, 0), closed=one(b, 2, 0), vias=one(b, 4, 0), mm=total, ms=struct.unpack("<d", one(b, 7, bytes(8)))[0], near=near / total if total else 0), judged(path)[0]


def compare(server, board):
    text, rows = Path(board).read_text(), []
    for k, (nets, pads, guide, layer) in enumerate(bundles(text)):
        with tempfile.TemporaryDirectory(prefix="guide-") as root:
            drop = lambda m: "" if any(f'(net "{n}")' in m[0] for n in nets) else m[0]
            copy = Path(root) / Path(board).name
            copy.write_text(re.sub(r"\n\t\((?:segment|arc|via)(?: \w+)?\n(?:\t\t.*\n)*?\t\)", drop, text))
            for ext in (".kicad_pro", ".kicad_dru"):
                if Path(board).with_suffix(ext).exists():
                    shutil.copy(Path(board).with_suffix(ext), root)
            with ThreadPoolExecutor(3) as pool:
                mine, ref, before = (pool.submit(route, argv, copy, nets, pads, guide, layer) for argv in ([server], ORACLE)), None, pool.submit(judged, copy)
                (mine, errors), (ref, kerrors) = (f.result() for f in list(mine))
                before = before.result()[0]
        new = (errors - before) - (kerrors - before)
        say = lambda r: f"{r['closed']}/{r['found']}, {r['vias']} vias, {r['mm']:.0f} mm, {r['ms']:.0f} ms, {r['near']:.0%} by the guide"
        print(f"{Path(board).stem} {k + 1}: {len(nets)} nets on {layer}; here {say(mine)}; KiCad {say(ref)}" + (f"\n   new errors {dict(new)}" if new else ""), flush=True)
        rows.append((bool(new), mine["closed"], ref["closed"], mine["near"], ref["near"]))
    return rows


if __name__ == "__main__":
    with ThreadPoolExecutor(int(os.environ.get("KICAD_SKETCH_JOBS", "2"))) as pool:
        rows = sum(pool.map(lambda b: compare(sys.argv[1], b), sys.argv[2:]), [])
    assert rows, "no bundle on these boards"
    here, there = (sum(r[i] for r in rows) for i in (1, 2))
    keep, kept = (sum(r[i] for r in rows) / len(rows) for i in (3, 4))
    print(f"closed {here} here, {there} in KiCad; {keep:.0%} and {kept:.0%} by the guide")
    sys.exit(1 if any(r[0] for r in rows) or here < 0.95 * there or keep < kept - 0.1 else 0)
