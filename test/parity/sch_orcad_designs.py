#!/usr/bin/env python3
"""`sch import` of OrCAD Capture designs, ours against KiCad's, on designs put together from the one in KiCad's tests.

    sch_orcad_designs.py path/to/kicad_cli CLAYR6.DSN

Where sch_orcad_cases.py changes bytes where they lie, this adds what that design does not have: off-page connectors,
ports, buses, more pages, folders that nothing links to, and blocks with pages below them. SEED, N, ONLY, KEEP and
SHOW as there. An exit of 254 counts as left to KiCad.
"""
import concurrent.futures, os, random, re, struct, sys, tempfile
from collections import Counter
from pathlib import Path

from orcad_design import MARK, Page, body_at, compound, record, streams, word
from sch_orcad_cases import KICAD, compare, run

ROOT = ("Views", "SCHEMATIC1")


class Strings:
    """The library's table of words, which can grow."""
    def __init__(self, b):
        u16 = lambda at: struct.unpack_from("<H", b, at)[0]
        q = 52 - 4
        n = u16(q)
        q += 2 + 60 * max(n - 1, 0)
        q += 2 + 2 * u16(q) + 8
        for _ in range(8):
            q += u16(q) + 3
        q += 156
        n, self.at = struct.unpack_from("<I", b, q)[0], q
        q += 4
        self.words = []
        for _ in range(n):
            self.words.append(b[q + 2:q + 2 + u16(q)])
            q += u16(q) + 3
        self.head, self.tail = b[:self.at], b[q:]

    def of(self, w):
        if w not in self.words:
            self.words.append(w)
        return self.words.index(w)

    def data(self): return self.head + struct.pack("<I", len(self.words)) + b"".join(word(w) for w in self.words) + self.tail


def wire(r):
    """(object, net, colour, x1, y1, x2, y2) and where they lie."""
    a = body_at(r, 0)[0]
    return struct.unpack_from("<7i", r, a), a


def connector(kind, strings, name, look, x, y, number, shown, colour=48):
    """An off-page connector (38) or a port (23) with its corner at x, y."""
    body = struct.pack("<2I", strings.of(name), 0) + word(look) + struct.pack("<I6h2B2x", number, y, x, y + 10, x + 40, x, y, colour, 0)
    if shown:
        body += struct.pack("<H", 1) + record(39, struct.pack("<I2hHBHB", strings.of(b"Name"), 5, -8, shown[0] << 14 | shown[1], 48, 0x100, 0))
    else:
        body += struct.pack("<H", 0)
    return record(kind, body + b"\0") + (bytes([kind + 0]) + struct.pack("<I", number + 1) if kind == 38 else b"")


def names(page):
    out = {}
    for n, i in page.nets:
        out.setdefault(i, []).append(n)
    return out


def join(page, strings, rng, kind, done):
    """Connectors at ends of wires, mostly with the name of their net."""
    known, ends = names(page), []
    for r in page.wires:
        q, _ = wire(r)
        if q[1] in known:
            ends += [(q[3], q[4], known[q[1]]), (q[5], q[6], known[q[1]])]
    for k in range(rng.randint(1, 4)):
        x, y, called = rng.choice(ends)
        name = rng.choice(called) if rng.random() < .75 else rng.choice([b"FAR_1", b"far_1", b"VCC", b"SDA"])
        if rng.random() < .5:
            page.nets = [(name if n in called and i in known and known[i] == called else n, i) for n, i in page.nets]
        look = rng.choice([b"OFFPAGELEFT-L", b"OFFPAGERIGHT-R"] if kind == 38 else [b"PORTLEFT-L", b"PORTRIGHT-R", b"PORTBOTH-L", b"PORTNO"])
        shown = rng.choice([None, (0, 0), (1, 0)])
        off = rng.choice([0, 0, 0, 5])
        (page.offpage if kind == 38 else page.ports).append(connector(kind, strings, name, look, x + off, y, 900000 + 10 * k + rng.randint(1, 3), shown))
        done.append(f"{look.decode()} {name.decode('cp1252')} {x + off},{y}")


def without(page, rng, part):
    """The page with only some of its things."""
    for name in ("wires", "parts", "globals", "graphics"):
        setattr(page, name, [r for r in getattr(page, name) if rng.random() < part])


def build(data, seed, only):
    rng, tree, done = random.Random(seed), streams(data), []
    strings = Strings(tree[("Library",)])
    source = tree[ROOT + ("Pages", "PAGE1")]
    page = Page(source)
    kinds = [only] if only else rng.sample(["offpage", "port", "pages", "spare"], rng.choice([1, 1, 2]))
    pages = [(b"PAGE1", page)]
    if "pages" in kinds:
        for k in range(rng.randint(1, 3)):
            p = Page(source)
            p.name = rng.choice([b"PAGE", b"2 - Power", b"10 - uC", b"PAGE1 (2)", b"Sch 3_a", b"B/C"[:1] + b" %d" % k])
            if p.name == b"PAGE" or p.name in [n for n, _ in pages]:
                p.name = b"PAGE%d" % (k + 2)
            without(p, rng, rng.choice([.1, .3, .6]))
            pages.append((p.name, p))
            done.append(f"page {p.name.decode()}")
        if rng.random() < .5:
            without(page, rng, .7)
    for n, p in pages:
        if "offpage" in kinds: join(p, strings, rng, 38, done)
        if "port" in kinds: join(p, strings, rng, 23, done)
    order = [n for n, _ in pages]
    rng.shuffle(order)
    if len(pages) > 1:
        tree[ROOT + ("Schematic",)] = folder(tree[ROOT + ("Schematic",)], order)
    for n, p in pages:
        tree[ROOT + ("Pages", n.decode())] = p.data()
    if "spare" in kinds:
        for f in rng.sample(["Old", "A spare", "spare"], rng.randint(1, 2)):
            p = Page(source)
            p.name = rng.choice([b"PAGE1", b"Extra"])
            without(p, rng, .2)
            tree[("Views", f, "Pages", p.name.decode())] = p.data()
            tree[("Views", f, "Schematic")] = folder(tree[ROOT + ("Schematic",)], [p.name], f.encode())
            done.append(f"spare {f} {p.name.decode()}")
        tree[("Views Directory",)] = directory(tree[("Views Directory",)], [f[1] for f in tree if len(f) == 3 and f[0] == "Views" and f[2] == "Schematic"])
    tree[("Library",)] = strings.data()
    return compound(tree), done


def folder(b, order, name=b"SCHEMATIC1"):
    """The stream that says which pages a folder has, the last one first."""
    a = body_at(b, 0)[0]
    q = a + 3 + struct.unpack_from("<H", b, a)[0]
    stamp, n, q = b[q:q + 4], struct.unpack_from("<H", b, q + 4)[0], q + 6
    for _ in range(n):
        q += 3 + struct.unpack_from("<H", b, q)[0]
    return b[:a] + word(name) + stamp + struct.pack("<H", n if not order else len(order)) + b"".join(word(n) for n in reversed(order)) + b[q:]


def directory(b, folders):
    """The stream with the folders of the design."""
    n = struct.unpack_from("<H", b, 6)[0]
    row = b[6 + n + 3:]
    return b[:4] + struct.pack("<H", len(folders)) + b"".join(word(f.encode()) + row for f in folders)


def one(cli, data, seed, only, keep):
    new, done = build(data, seed, only)
    with tempfile.TemporaryDirectory(prefix="orcad-") as t:
        at = Path(keep, str(seed)) if keep else Path(t)
        at.mkdir(parents=True, exist_ok=True)
        (at / "in").mkdir()
        source = at / "in" / "case.DSN"
        source.write_bytes(new)
        ours = run(cli, source, at / "ours")
        if ours[0] == 2 and not ours[3]:
            return seed, "left", done, "\n".join(ours[2])
        return (seed, *compare(run(KICAD, source, at / "kicad"), ours, done))


def main():
    cli, data = os.path.abspath(sys.argv[1]), Path(sys.argv[2]).read_bytes()
    first, n = int(os.environ.get("SEED", "1")), int(os.environ.get("N", "40"))
    counts = Counter()
    with concurrent.futures.ThreadPoolExecutor(6) as pool:
        for seed, how, done, bad in pool.map(lambda s: one(cli, data, s, os.environ.get("ONLY"), os.environ.get("KEEP")), range(first, first + n)):
            counts[how] += 1
            if not how.startswith("same"):
                print(how, seed, done, "\n   " + bad[:int(os.environ.get("SHOW", "700"))].replace("\n", "\n   ") if bad else "")
    print(", ".join(f"{v} {k}" for k, v in sorted(counts.items())), f"of {n}")
    return 1 if counts["differ"] else 0


if __name__ == "__main__":
    sys.exit(main())
